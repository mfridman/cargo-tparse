//! Parse libtest JSON events, mixed with cargo's stderr lines, into a report.
//!
//! The input is the output of:
//!
//!   cargo test -- -Z unstable-options --format json 2>&1
//!
//! The JSON events do not say which test binary they come from. Cargo prints
//! a "Running" or "Doc-tests" line to stderr before each binary, so when
//! stderr is in the stream we use those lines to name each target.
//!
//! With --nocapture, test output is in the same stream. While a test binary
//! runs, lines that look like cargo lines or suite events are test output.
//! When test output and real events disagree, the last event wins.
//!
//! Test binaries from libtest2 harnesses write another format, from RFC 3558.
//! The libtest_json module reads it. Each target has one format: while it
//! runs, events of the other format are test output.
//!
//! Targets and names:
//!
//! - Cargo says "unittests" for lib and bin targets. The source path is
//!   relative to the package. Newer cargo puts binaries in
//!   ".../build/<package>/<hash>/out/<crate>-<hash>", so the path gives the
//!   package. Older cargo puts them in ".../deps/<crate>-<hash>", with no
//!   package. Then the package module guesses it.
//! - A crate name has `_` where the target name can have `-`, and cargo does
//!   not accept the crate name for such a target. So a target name from a
//!   crate name gives a selector (for example "--test api") only when it has
//!   no `_`. Cargo.toml can give a target a name that is not its file name,
//!   so the file name stays when it matches the crate name.
//! - The bin from src/main.rs has the package name, unless Cargo.toml sets
//!   another. A lib or bin can be at a custom path, for example ripgrep's
//!   bin at "crates/core/main.rs": it is a lib or bin when cargo says
//!   "unittests".
//! - The label of a target in the tables is its kind, for example "lib" or
//!   "test api". A kind from a cargo selector shows the selector without
//!   "--".
//! - With cargo -q there are no header lines. Targets are numbered from 1,
//!   and doc test names ("src/lib.rs - add (line 1)") show the doc target.
//!   Doc suites from more than one package can then share a target, and a
//!   rerun hint's package is right only for the last.
//! - Cargo's rerun hint gives the real package ("-p") and target name, and
//!   they replace the names from the header. Only names from cargo go in
//!   "-p", never a guess.
//!
//! Events and state:
//!
//! - Events are found before escape sequences are removed: an escape
//!   sequence with no end can take the first character of an event. Test
//!   output with no final newline can put text before an event or a rerun
//!   hint on the same line.
//! - Event fields are required, so a test's own JSON with the same "type"
//!   is not an event.
//! - A suite starts only when no test binary runs. Cargo prints its lines
//!   (headers, rerun hints, status lines, "Finished") only after a test
//!   binary exits, so while one runs they are test output.
//! - libtest starts each test before its result, so a result with no start
//!   is test output. The last result for a test wins. A copy of a test's own
//!   start event changes nothing. Other test events, for example "timeout",
//!   are not results.
//! - libtest ends a suite after all tests finish. If a test has no result,
//!   the suite end is test output, unless its counts match the tests with a
//!   result: then the tests with no result were printed start events.
//! - Rustdoc can run more than one suite after one "Doc-tests" line. Its
//!   report, with the time of all doc tests, comes after the last suite.
//! - A target that finished its suite is done at the next cargo line or at
//!   the end of the input. Until then, cargo can still say that the binary
//!   failed, and more doc suites can follow.
//! - Cargo prints the rerun hint after a test binary exits with a failure.
//!   If the suite is still open, the binary crashed: the target is done at
//!   the next cargo line, unless more events reopen it. A binary that failed
//!   before its first event gets a target from the hint.
//! - A test can print the rerun hint, or a header line, with --nocapture.
//!   When more events come for the same target, they reopen it: the earlier
//!   suite end, the cargo lines and the hint were test output, and the names
//!   from before the hint come back.
//! - A header with no events at the end of the input is a binary that was
//!   still running (ABORT). A header followed by another header is a binary
//!   that wrote no test events.
//! - For --progress, a cargo status line is read before the parser takes
//!   the line. "Running" and "Doc-tests" are not status lines here, because
//!   the progress line of each target shows them.
//! - The build time comes from "Finished ... in 1m 14s". Cargo writes
//!   "29.84s" for less than a minute, and "1m 14s" after. The exit reason
//!   comes from "process didn't exit successfully: `...` (signal: 6, ...)".

mod libtest_json;

use std::collections::HashMap;
use std::fmt;

use serde::Deserialize;

use crate::ansi;

const EVENT_START: &str = "{ \"type\": \"";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pass,
    Skip,
    Fail,
    Abort,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Lib,
    Bin(Option<String>),
    Test(String),
    Bench(String),
    Example(String),
    Doc,
    Anonymous(usize),
    Other(String),
}

impl Kind {
    fn from_selector(selector: &str) -> Self {
        let text = selector.trim_start_matches("--");
        let named = |make: fn(String) -> Self| {
            let (_, name) = text.split_once(' ')?;
            Some(make(name.to_string()))
        };
        let kind = match text.split(' ').next() {
            Some("lib") if text == "lib" => Some(Self::Lib),
            Some("doc") if text == "doc" => Some(Self::Doc),
            Some("bin") if text == "bin" => Some(Self::Bin(None)),
            Some("bin") => named(|name| Self::Bin(Some(name))),
            Some("test") => named(Self::Test),
            Some("bench") => named(Self::Bench),
            Some("example") => named(Self::Example),
            _ => None,
        };
        kind.unwrap_or_else(|| Self::Other(text.to_string()))
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lib => f.write_str("lib"),
            Self::Bin(None) => f.write_str("bin"),
            Self::Bin(Some(name)) => write!(f, "bin {name}"),
            Self::Test(name) => write!(f, "test {name}"),
            Self::Bench(name) => write!(f, "bench {name}"),
            Self::Example(name) => write!(f, "example {name}"),
            Self::Doc => f.write_str("doc"),
            Self::Anonymous(number) => write!(f, "#{number}"),
            Self::Other(text) => f.write_str(text),
        }
    }
}

#[derive(Debug)]
pub struct Test {
    pub name: String,
    pub status: Status,
    pub elapsed: Option<f64>,
    pub output: String,
    start: Option<f64>,
    outcome: Option<Status>,
}

impl Test {
    fn new(name: String, status: Status, elapsed: Option<f64>, output: String) -> Self {
        Self {
            name,
            status,
            elapsed,
            output,
            start: None,
            outcome: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventFormat {
    Libtest,
    LibtestJson,
}

#[derive(Debug)]
struct Suite {
    failed: bool,
    filtered_out: u64,
    elapsed: Option<f64>,
}

#[derive(Debug)]
pub struct Target {
    pub package: Option<String>,
    pub package_known: bool,
    pub krate: Option<String>,
    pub main_bin: bool,
    pub kind: Kind,
    pub selector: Option<String>,
    pub rerun: Option<String>,
    pub exit_reason: Option<String>,
    pub output: Vec<String>,
    pub test_count: u64,
    pub finished: bool,
    pub cargo_failed: bool,
    pub tests: Vec<Test>,
    pub format: EventFormat,
    suites: Vec<Suite>,
    discovered: bool,
    run_started: bool,
    unselected: u64,
    has_header: bool,
    saw_started: bool,
    suite_start: usize,
    before_hint: Option<Names>,
}

#[derive(Debug)]
struct Names {
    package: Option<String>,
    package_known: bool,
    kind: Kind,
    selector: Option<String>,
}

impl Target {
    pub fn status(&self) -> Status {
        if !self.finished {
            Status::Abort
        } else if self.cargo_failed
            || self.suites.iter().any(|s| s.failed)
            || self.tests.iter().any(|t| t.status == Status::Fail)
        {
            Status::Fail
        } else {
            Status::Pass
        }
    }

    pub fn is_empty(&self) -> bool {
        self.test_count == 0 && self.tests.is_empty() && self.status() == Status::Pass
    }

    pub fn count(&self, status: Status) -> usize {
        self.tests.iter().filter(|t| t.status == status).count()
    }

    pub fn elapsed(&self) -> Option<f64> {
        let times = self.suites.iter().filter_map(|s| s.elapsed);
        times.reduce(|total, time| total + time)
    }

    pub fn filtered_out(&self) -> u64 {
        self.suites.iter().map(|s| s.filtered_out).sum()
    }

    pub fn not_run(&self) -> Option<u64> {
        let known = match self.format {
            EventFormat::Libtest => true,
            EventFormat::LibtestJson => self.discovered,
        };
        let started = self.tests.len() as u64;
        known.then(|| self.test_count.saturating_sub(started))
    }

    pub fn is_doc(&self) -> bool {
        self.kind == Kind::Doc
    }

    pub fn has_header(&self) -> bool {
        self.has_header
    }

    pub fn is_anonymous(&self) -> bool {
        matches!(self.kind, Kind::Anonymous(_))
    }

    pub fn rerun_args(&self) -> Option<String> {
        if let Some(rerun) = &self.rerun {
            return Some(rerun.clone());
        }
        let selector = self.selector.as_ref()?;
        Some(match (&self.package, self.package_known) {
            (Some(package), true) => format!("-p {package} {selector}"),
            _ => selector.clone(),
        })
    }

    fn new(header: Header, test_count: u64, output: Vec<String>) -> Self {
        let has_header = !matches!(header.kind, Kind::Anonymous(_));
        Self {
            package: header.package,
            package_known: header.package_known,
            krate: header.krate,
            main_bin: header.main_bin,
            kind: header.kind,
            selector: header.selector,
            rerun: None,
            exit_reason: None,
            output,
            test_count,
            finished: false,
            cargo_failed: false,
            tests: Vec::new(),
            format: EventFormat::Libtest,
            suites: Vec::new(),
            discovered: false,
            run_started: false,
            unselected: 0,
            has_header,
            saw_started: false,
            suite_start: 0,
            before_hint: None,
        }
    }

    fn name_from_hint(&mut self, args: &str) {
        self.before_hint = Some(Names {
            package: self.package.clone(),
            package_known: self.package_known,
            kind: self.kind.clone(),
            selector: self.selector.clone(),
        });
        let (package, selector) = split_package(args);
        let one_package = self.has_header || self.suites.len() <= 1;
        if one_package && let Some(package) = package {
            self.package = Some(package.to_string());
            self.package_known = true;
        }
        if !selector.is_empty() {
            self.kind = Kind::from_selector(&selector);
            self.selector = Some(selector);
        }
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub targets: Vec<Target>,
    pub other_lines: Vec<String>,
    pub stopped_early: bool,
    pub build_time: Option<f64>,
    pub unknown_events: usize,
    pub silent_targets: usize,
}

impl Report {
    pub fn tests(&self) -> impl Iterator<Item = (&Target, &Test)> {
        self.targets
            .iter()
            .flat_map(|target| target.tests.iter().map(move |test| (target, test)))
    }

    pub fn failed(&self) -> bool {
        self.targets.iter().any(|t| t.status() != Status::Pass)
    }
}

#[derive(Debug, Default)]
pub struct Parser {
    report: Report,
    pending: Option<Header>,
    pending_output: Vec<String>,
    open: Option<usize>,
    current: Option<usize>,
    last: Option<usize>,
    doc_continues: bool,
    done_later: Option<usize>,
    packages: HashMap<String, String>,
    saw_failed_summary: bool,
    crashed: Option<usize>,
    other_mark: usize,
    pending_line: String,
}

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn report(&self) -> &Report {
        &self.report
    }

    pub fn name_packages(&mut self) {
        crate::package::name_unknown(&mut self.report.targets);
    }

    pub fn cargo_status(&self, line: &str) -> Option<String> {
        const VERBS: [&str; 10] = [
            "Adding",
            "Blocking",
            "Checking",
            "Compiling",
            "Downloaded",
            "Downloading",
            "Finished",
            "Fresh",
            "Locking",
            "Updating",
        ];
        if self.open.is_some() {
            return None;
        }
        let clean = ansi::strip(line);
        let (verb, rest) = clean.trim().split_once(' ')?;
        (VERBS.contains(&verb) && !rest.trim().is_empty()).then(|| clean.trim_end().to_string())
    }

    pub fn flush(&mut self) -> Option<usize> {
        self.done_later.take()
    }

    pub fn finish(mut self) -> Report {
        self.close_listed();
        if let Some(header) = self.pending.take() {
            self.push_target(header, 0);
        }
        crate::package::name_unknown(&mut self.report.targets);
        let failed = self.report.targets.iter().any(|t| t.cargo_failed);
        self.report.stopped_early = failed && !self.saw_failed_summary;
        self.report
    }

    pub fn line(&mut self, line: &str) -> Option<usize> {
        let raw = line.trim();
        if let Some((start, event, text)) = find_event(raw) {
            if start > 0 {
                self.other_line(&ansi::strip(&raw[..start]));
            }
            return match event {
                AnyEvent::Libtest(event) => self.event(event, text),
                AnyEvent::LibtestJson(event) => self.json_event(event, text),
            };
        }
        let clean = ansi::strip(line);
        let trimmed = clean.trim();
        let idle = self.open.is_none();
        if idle && let Some(rest) = trimmed.strip_prefix("Running ") {
            let header = Header::running(rest);
            if header.kind == Kind::Lib
                && let (Some(krate), Some(package)) = (&header.krate, &header.package)
            {
                self.packages.insert(krate.clone(), package.clone());
            }
            self.pending_line = trimmed.to_string();
            return self.start_header(header);
        }
        if idle && let Some(name) = trimmed.strip_prefix("Doc-tests ") {
            let header = Header::doc(name, self.packages.get(name));
            self.pending_line = trimmed.to_string();
            return self.start_header(header);
        }
        if let Some((before, args)) = rerun_hint(trimmed) {
            if !before.is_empty() {
                self.other_line(before);
            }
            return self.rerun_hint(args);
        }
        if idle
            && trimmed.starts_with("error: ")
            && (trimmed.ends_with(" target failed:") || trimmed.ends_with(" targets failed:"))
        {
            self.saw_failed_summary = true;
            self.current = None;
            return self.done_later.take();
        }
        if idle && let Some(seconds) = build_time(trimmed) {
            *self.report.build_time.get_or_insert(0.0) += seconds;
        }
        if idle && let Some(reason) = exit_reason(trimmed) {
            if let Some(target) = self.current.map(|i| &mut self.report.targets[i]) {
                target.exit_reason = Some(reason);
                target.cargo_failed = true;
            }
        } else if !(idle && trimmed == "Caused by:") {
            self.other_line(clean.trim_end());
        }
        None
    }

    fn start_header(&mut self, header: Header) -> Option<usize> {
        self.close_listed();
        if let Some(silent) = self.pending.take() {
            let index = self.push_target(silent, 0);
            self.report.targets[index].finished = true;
            self.report.silent_targets += 1;
        }
        self.pending = Some(header);
        self.pending_output.clear();
        self.current = None;
        self.last = None;
        self.doc_continues = false;
        self.done_later.take()
    }

    fn rerun_hint(&mut self, args: &str) -> Option<usize> {
        if let Some(header) = self.pending.take() {
            self.push_target(header, 0);
        }
        if let Some(open) = self.open.take() {
            self.crashed = Some(open);
            self.other_mark = self.report.other_lines.len();
        }
        self.doc_continues = false;
        let index = self.current.or(self.report.targets.len().checked_sub(1));
        if let Some(target) = index.map(|i| &mut self.report.targets[i]) {
            target.rerun = Some(args.to_string());
            target.cargo_failed = true;
            target.name_from_hint(args);
        }
        let finished = self.done_later.take();
        if finished.is_some() && finished == index {
            return finished;
        }
        self.done_later = index;
        finished
    }

    fn other_line(&mut self, line: &str) {
        if let Some(index) = self.current {
            self.report.targets[index].output.push(line.to_string());
        } else if self.pending.is_some() {
            self.pending_output.push(line.to_string());
        } else {
            self.report.other_lines.push(line.to_string());
        }
    }

    fn push_target(&mut self, header: Header, test_count: u64) -> usize {
        self.doc_continues = header.kind == Kind::Doc;
        let output = std::mem::take(&mut self.pending_output);
        self.report
            .targets
            .push(Target::new(header, test_count, output));
        let index = self.report.targets.len() - 1;
        self.current = Some(index);
        self.last = Some(index);
        index
    }

    fn open_with(&self, format: EventFormat) -> Option<usize> {
        self.open
            .filter(|&index| self.report.targets[index].format == format)
    }

    fn event(&mut self, event: Event, text: &str) -> Option<usize> {
        let json_runs = self.open.is_some() && self.open_with(EventFormat::Libtest).is_none();
        if json_runs || self.discovering().is_some() {
            self.other_line(text);
            return None;
        }
        match event {
            Event::Suite(suite) if suite.event == SuiteKind::Started => {
                if self.open.is_some() {
                    self.other_line(text);
                    return None;
                }
                let count = suite.test_count.unwrap_or(0);
                let finished = self.done_later.take();
                self.crashed = None;
                let index = if let Some(header) = self.pending.take() {
                    self.push_target(header, count)
                } else if self.doc_continues
                    && let Some(index) = self.current
                {
                    let target = &mut self.report.targets[index];
                    target.finished = false;
                    target.test_count += count;
                    target.suite_start = target.tests.len();
                    self.open = Some(index);
                    return None;
                } else {
                    let number = self.report.targets.len() + 1;
                    self.push_target(Header::anonymous(number), count)
                };
                self.open = Some(index);
                finished
            }
            Event::Suite(suite) => {
                let Some(index) = self.open else {
                    self.other_line(text);
                    return None;
                };
                let target = &mut self.report.targets[index];
                let tests = &target.tests[target.suite_start.min(target.tests.len())..];
                let running = tests.iter().filter(|t| t.status == Status::Abort).count();
                if running > 0 {
                    let counts = [suite.passed, suite.failed, suite.ignored, suite.measured];
                    let reported = counts
                        .into_iter()
                        .map(Option::unwrap_or_default)
                        .sum::<u64>();
                    if reported != (tests.len() - running) as u64 {
                        self.other_line(text);
                        return None;
                    }
                    let start = target.suite_start;
                    let mut i = 0;
                    target.tests.retain(|t| {
                        i += 1;
                        i <= start || t.status != Status::Abort
                    });
                }
                self.open = None;
                target.finished = true;
                target.suites.push(Suite {
                    failed: suite.event == SuiteKind::Failed,
                    filtered_out: suite.filtered_out.unwrap_or(0),
                    elapsed: suite.exec_time,
                });
                let doc_names = !target.tests.is_empty() && target.tests.iter().all(is_doc_test);
                if !target.has_header && doc_names {
                    target.kind = Kind::Doc;
                    target.selector.get_or_insert_with(|| "--doc".to_string());
                }
                self.doc_continues = target.is_doc();
                self.done_later = Some(index);
                None
            }
            Event::Test(event) => {
                if self.open.is_none() {
                    let index = match (self.crashed, self.pending.is_some()) {
                        (Some(index), _) => index,
                        (None, false) => self.last?,
                        (None, true) => return None,
                    };
                    if self.report.targets[index].format != EventFormat::Libtest {
                        self.other_line(text);
                        return None;
                    }
                    self.reopen(index);
                }
                let target = &mut self.report.targets[self.open?];
                let status = match event.event {
                    TestKind::Started => {
                        let running = |t: &Test| t.name == event.name && t.status == Status::Abort;
                        if target.tests.iter().any(running) {
                            return None;
                        }
                        target.saw_started = true;
                        let test = Test::new(event.name, Status::Abort, None, String::new());
                        target.tests.push(test);
                        return None;
                    }
                    TestKind::Ok => Status::Pass,
                    TestKind::Failed => Status::Fail,
                    TestKind::Ignored => Status::Skip,
                    TestKind::Other => return None,
                };
                let output = [event.stdout, event.message, event.reason]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join("\n");
                let known = target.tests.iter().any(|t| t.name == event.name);
                if target.saw_started && !known {
                    self.other_line(text);
                    return None;
                }
                match target.tests.iter_mut().rev().find(|t| t.name == event.name) {
                    Some(test) => {
                        test.status = status;
                        test.elapsed = event.exec_time;
                        test.output = output;
                    }
                    None => {
                        let test = Test::new(event.name, status, event.exec_time, output);
                        target.tests.push(test);
                    }
                }
                None
            }
            Event::Report(_) if self.open.is_none() => {
                self.doc_continues = false;
                None
            }
            Event::Bench(_) => None,
            Event::Report(_) | Event::Other => {
                self.other_line(text);
                None
            }
        }
    }

    fn reopen(&mut self, index: usize) {
        if self.crashed.take() == Some(index) {
            let mut lines: Vec<String> = self.report.other_lines.drain(self.other_mark..).collect();
            if self.pending.take().is_some() {
                lines.push(std::mem::take(&mut self.pending_line));
                lines.append(&mut self.pending_output);
            }
            self.report.targets[index].output.extend(lines);
        }
        let target = &mut self.report.targets[index];
        if target.finished {
            target.suites.pop();
        }
        target.finished = false;
        target.cargo_failed = false;
        target.rerun = None;
        target.exit_reason = None;
        if let Some(names) = target.before_hint.take() {
            target.package = names.package;
            target.package_known = names.package_known;
            target.kind = names.kind;
            target.selector = names.selector;
        }
        self.doc_continues = target.is_doc();
        self.saw_failed_summary = false;
        self.current = Some(index);
        self.last = Some(index);
        self.open = Some(index);
        self.done_later = None;
    }
}

fn is_doc_test(test: &Test) -> bool {
    test.name.contains(" - ") && test.name.contains(" (line ") && test.name.ends_with(')')
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Event {
    Suite(SuiteEvent),
    Test(TestEvent),
    Report(#[expect(dead_code)] ReportEvent),
    Bench(#[expect(dead_code)] BenchEvent),
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
#[expect(dead_code)]
struct ReportEvent {
    total_time: f64,
    compilation_time: f64,
}

#[derive(Debug, Deserialize)]
#[expect(dead_code)]
struct BenchEvent {
    name: String,
    median: f64,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum SuiteKind {
    Started,
    Ok,
    Failed,
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
struct SuiteEvent {
    event: SuiteKind,
    test_count: Option<u64>,
    passed: Option<u64>,
    failed: Option<u64>,
    ignored: Option<u64>,
    measured: Option<u64>,
    filtered_out: Option<u64>,
    exec_time: Option<f64>,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum TestKind {
    Started,
    Ok,
    Failed,
    Ignored,
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
struct TestEvent {
    event: TestKind,
    name: String,
    exec_time: Option<f64>,
    stdout: Option<String>,
    message: Option<String>,
    reason: Option<String>,
}

enum AnyEvent {
    Libtest(Event),
    LibtestJson(libtest_json::Event),
}

fn find_event(line: &str) -> Option<(usize, AnyEvent, &str)> {
    let first = line.starts_with('{').then_some(0);
    let mut starts: Vec<usize> = first
        .into_iter()
        .chain(line.match_indices(EVENT_START).map(|(i, _)| i))
        .chain(
            line.match_indices(libtest_json::EVENT_START)
                .map(|(i, _)| i),
        )
        .collect();
    starts.sort_unstable();
    starts.dedup();
    starts.into_iter().find_map(|start| {
        let text = &line[start..];
        let event = match serde_json::from_str::<Event>(text) {
            Ok(event) => AnyEvent::Libtest(event),
            Err(_) => AnyEvent::LibtestJson(serde_json::from_str(text).ok()?),
        };
        Some((start, event, text))
    })
}

#[derive(Debug)]
struct Header {
    package: Option<String>,
    package_known: bool,
    krate: Option<String>,
    main_bin: bool,
    kind: Kind,
    selector: Option<String>,
}

impl Header {
    fn running(rest: &str) -> Self {
        let unittests = rest.starts_with("unittests ");
        let rest = rest.strip_prefix("unittests ").unwrap_or(rest);
        let (source, binary) = match rest.rsplit_once(" (") {
            Some((source, binary)) => (source, Some(binary.trim_end_matches(')'))),
            None => (rest, None),
        };
        let (package, krate) = binary.map(binary_names).unwrap_or_default();
        let source = source.replace('\\', "/");
        let (kind, selector) =
            target_from_source(&source, package.as_deref(), krate.as_deref(), unittests);
        Self {
            package_known: package.is_some(),
            package,
            krate,
            main_bin: is_file(&source, "src/main.rs"),
            kind,
            selector,
        }
    }

    fn doc(krate: &str, package: Option<&String>) -> Self {
        Self {
            package: Some(package.map_or(krate, String::as_str).to_string()),
            package_known: package.is_some(),
            krate: Some(krate.to_string()),
            main_bin: false,
            kind: Kind::Doc,
            selector: Some("--doc".to_string()),
        }
    }

    fn anonymous(number: usize) -> Self {
        Self {
            package: None,
            package_known: false,
            krate: None,
            main_bin: false,
            kind: Kind::Anonymous(number),
            selector: None,
        }
    }
}

fn binary_names(path: &str) -> (Option<String>, Option<String>) {
    let parts: Vec<&str> = path.split(['/', '\\']).collect();
    let file = parts.last().map(|f| f.trim_end_matches(".exe"));
    let krate = file
        .and_then(|f| f.rsplit_once('-'))
        .map(|(name, _hash)| name.to_string());
    let n = parts.len();
    let package = (n >= 5 && parts[n - 2] == "out" && parts[n - 5] == "build")
        .then(|| parts[n - 4].to_string());
    (package, krate)
}

fn is_file(source: &str, path: &str) -> bool {
    source
        .strip_suffix(path)
        .is_some_and(|dir| dir.is_empty() || dir.ends_with('/'))
}

fn target_from_source(
    source: &str,
    package: Option<&str>,
    krate: Option<&str>,
    unittests: bool,
) -> (Kind, Option<String>) {
    let normalize = |name: &str| name.replace('-', "_");
    let from_crate = |flag: &str, krate: &str| {
        let selector = format!("{flag} {krate}");
        let known = !krate.contains('_');
        (Kind::from_selector(&selector), known.then_some(selector))
    };
    let bin = |package: Option<&str>| match (package, krate) {
        (Some(package), Some(krate)) if normalize(package) != normalize(krate) => {
            from_crate("--bin", krate)
        }
        (Some(package), _) => (Kind::Bin(None), Some(format!("--bin {package}"))),
        (None, Some(krate)) => (Kind::Bin(Some(krate.to_string())), None),
        (None, None) => (Kind::Bin(None), None),
    };
    if is_file(source, "src/lib.rs") {
        return (Kind::Lib, Some("--lib".to_string()));
    }
    if is_file(source, "src/main.rs") {
        return bin(package);
    }
    let kinds = [
        ("src/bin/", "--bin"),
        ("tests/", "--test"),
        ("benches/", "--bench"),
        ("examples/", "--example"),
    ];
    for (dir, flag) in kinds {
        let rest = source
            .strip_prefix(dir)
            .or_else(|| source.split_once(&format!("/{dir}")).map(|(_, rest)| rest));
        let Some(rest) = rest else { continue };
        let from_source = rest
            .split('/')
            .next()
            .unwrap_or(rest)
            .trim_end_matches(".rs");
        if let Some(krate) = krate
            && normalize(krate) != normalize(from_source)
        {
            return from_crate(flag, krate);
        }
        let selector = format!("{flag} {from_source}");
        return (Kind::from_selector(&selector), Some(selector));
    }
    let file = source.rsplit('/').next().unwrap_or(source);
    match (unittests, file) {
        (true, "lib.rs") => (Kind::Lib, Some("--lib".to_string())),
        (true, "main.rs") => bin(package),
        _ => (Kind::Other(source.to_string()), None),
    }
}

fn rerun_hint(line: &str) -> Option<(&str, &str)> {
    let starts = [
        "error: test failed, to rerun pass `",
        "error: doctest failed, to rerun pass `",
    ];
    starts.iter().find_map(|start| {
        let index = line.find(start)?;
        let args = line[index + start.len()..].strip_suffix('`')?;
        Some((&line[..index], args))
    })
}

fn split_package(args: &str) -> (Option<&str>, String) {
    let mut package = None;
    let mut rest = Vec::new();
    let mut words = args.split_whitespace();
    while let Some(word) = words.next() {
        if word == "-p" || word == "--package" {
            package = words.next();
        } else {
            rest.push(word);
        }
    }
    (package, rest.join(" "))
}

fn build_time(line: &str) -> Option<f64> {
    let rest = line.strip_prefix("Finished ")?;
    let (_, time) = rest.rsplit_once(" target(s) in ")?;
    match time.split_once("m ") {
        Some((minutes, seconds)) => {
            let minutes: f64 = minutes.parse().ok()?;
            let seconds: f64 = seconds.strip_suffix('s')?.parse().ok()?;
            Some(minutes * 60.0 + seconds)
        }
        None => time.strip_suffix('s')?.parse().ok(),
    }
}

fn exit_reason(line: &str) -> Option<String> {
    let index = line.find("process didn't exit successfully: `")?;
    let (_, reason) = line[index..].rsplit_once("` (")?;
    Some(reason.trim_end_matches(')').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(input: &str) -> Report {
        let mut parser = Parser::new();
        for line in input.lines() {
            parser.line(line);
        }
        parser.finish()
    }

    fn fixture(name: &str) -> Report {
        let path = format!("{}/tests/testdata/{name}", env!("CARGO_MANIFEST_DIR"));
        parse(&std::fs::read_to_string(path).unwrap())
    }

    fn labels(report: &Report) -> Vec<(Option<&str>, String, Status)> {
        let targets = report.targets.iter();
        targets
            .map(|t| (t.package.as_deref(), t.kind.to_string(), t.status()))
            .collect()
    }

    fn assert_labels(report: &Report, want: &[(Option<&str>, &str, Status)]) {
        let got = labels(report);
        let got: Vec<_> = got.iter().map(|(p, l, s)| (*p, l.as_str(), *s)).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn single_crate() {
        let report = fixture("single.txt");
        assert_labels(
            &report,
            &[
                (Some("demo"), "lib", Status::Fail),
                (Some("demo"), "test api", Status::Pass),
                (Some("demo"), "doc", Status::Pass),
            ],
        );
        let lib = &report.targets[0];
        assert_eq!(lib.count(Status::Pass), 1);
        assert_eq!(lib.count(Status::Fail), 1);
        assert_eq!(lib.count(Status::Skip), 1);
        assert_eq!(lib.rerun_args().as_deref(), Some("--lib"));
        let bad = lib.tests.iter().find(|t| t.name == "tests::bad").unwrap();
        assert!(bad.output.contains("some output"));
        assert!(bad.elapsed.is_some());
        assert!(!report.stopped_early);
        assert!(report.failed());
    }

    #[test]
    fn workspace() {
        let report = fixture("workspace.txt");
        assert_labels(
            &report,
            &[
                (Some("alpha-core"), "lib", Status::Fail),
                (Some("beta"), "bin", Status::Pass),
                (Some("alpha-core"), "doc", Status::Pass),
            ],
        );
        let rerun = report.targets[0].rerun_args();
        assert_eq!(rerun.as_deref(), Some("-p alpha-core --lib"));
        assert_eq!(
            report.targets[1].rerun_args().as_deref(),
            Some("-p beta --bin beta")
        );
    }

    #[test]
    fn old_layout_package_names() {
        let report = fixture("workspace-deps.txt");
        assert_labels(
            &report,
            &[
                (Some("alpha-core"), "lib", Status::Pass),
                (Some("alpha-core"), "test api", Status::Pass),
                (Some("alpha-core"), "test cli", Status::Fail),
                (Some("beta"), "bin beta", Status::Pass),
                (Some("beta"), "test cli", Status::Pass),
                (Some("gamma"), "lib", Status::Pass),
                (Some("delta"), "bin delta", Status::Pass),
                (Some("alpha-core"), "doc", Status::Pass),
                (Some("gamma"), "doc", Status::Pass),
            ],
        );
        let reruns: Vec<_> = report.targets.iter().map(|t| t.rerun_args()).collect();
        let reruns: Vec<_> = reruns.iter().map(|r| r.as_deref()).collect();
        assert_eq!(
            reruns,
            [
                Some("--lib"),
                Some("--test api"),
                Some("-p alpha-core --test cli"),
                None,
                Some("--test cli"),
                Some("--lib"),
                None,
                Some("--doc"),
                Some("--doc"),
            ]
        );
    }

    #[test]
    fn hint_with_another_package_keeps_the_guess() {
        let input = r#"Running unittests src/lib.rs (target/debug/deps/alpha-1)
{ "type": "suite", "event": "started", "test_count": 0 }
{ "type": "suite", "event": "ok", "passed": 0, "failed": 0 }
Running tests/api.rs (target/debug/deps/api-2)
{ "type": "suite", "event": "started", "test_count": 1 }
{ "type": "test", "event": "failed", "name": "bad" }
{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }
error: test failed, to rerun pass `-p beta --test api`
"#;
        let report = parse(input);
        assert_labels(
            &report,
            &[
                (Some("alpha"), "lib", Status::Pass),
                (Some("beta"), "test api", Status::Fail),
            ],
        );
    }

    #[test]
    fn build_time_from_finished_line() {
        let cases = [
            (
                "Finished `test` profile [unoptimized + debuginfo] target(s) in 0.00s",
                Some(0.0),
            ),
            (
                "Finished `test` profile [unoptimized] target(s) in 29.84s",
                Some(29.84),
            ),
            (
                "Finished `release` profile [optimized] target(s) in 1m 14s",
                Some(74.0),
            ),
            (
                "Finished `test` profile [unoptimized] target(s) in 74m 05s",
                Some(4445.0),
            ),
            ("Finished something else", None),
        ];
        for (line, seconds) in cases {
            assert_eq!(build_time(line), seconds, "{line}");
        }
        let input = r#"    Finished `test` profile [unoptimized] target(s) in 2.50s
{ "type": "suite", "event": "started", "test_count": 1 }
    Finished `test` profile [unoptimized] target(s) in 9.00s
{ "type": "test", "name": "works", "event": "ok" }
{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }
"#;
        assert_eq!(parse(input).build_time, Some(2.5));
    }

    #[test]
    fn stdout_only() {
        let report = fixture("stdout-only.txt");
        assert_labels(
            &report,
            &[
                (None, "#1", Status::Fail),
                (None, "#2", Status::Pass),
                (None, "doc", Status::Pass),
            ],
        );
        assert_eq!(report.targets[0].rerun_args(), None);
    }

    #[test]
    fn fail_fast() {
        let report = fixture("fail-fast.txt");
        assert_eq!(report.targets.len(), 1);
        assert!(report.stopped_early);
    }

    #[test]
    fn abort() {
        let report = fixture("abort.txt");
        let crash = &report.targets[1];
        assert_eq!(crash.kind.to_string(), "test crash");
        assert_eq!(crash.status(), Status::Abort);
        assert_eq!(crash.count(Status::Abort), 1);
        assert_eq!(crash.count(Status::Pass), 1);
        let reason = crash.exit_reason.as_deref().unwrap();
        assert!(reason.starts_with("signal: 6"), "{reason}");
        assert_eq!(report.targets[2].status(), Status::Pass);
        assert!(!report.stopped_early);
    }

    #[test]
    fn build_error() {
        let report = fixture("build-error.txt");
        assert!(report.targets.is_empty());
        assert!(
            report
                .other_lines
                .iter()
                .any(|l| l.contains("error[E0308]"))
        );
    }

    #[test]
    fn kinds_from_selectors() {
        let cases = [
            ("--lib", Kind::Lib),
            ("--doc", Kind::Doc),
            ("--bin", Kind::Bin(None)),
            ("--bin rg", Kind::Bin(Some("rg".to_string()))),
            ("--test api", Kind::Test("api".to_string())),
            ("--bench speed", Kind::Bench("speed".to_string())),
            ("--example demo", Kind::Example("demo".to_string())),
            (
                "--lib --features x",
                Kind::Other("lib --features x".to_string()),
            ),
            ("--test", Kind::Other("test".to_string())),
            ("--bins", Kind::Other("bins".to_string())),
        ];
        for (selector, want) in cases {
            let kind = Kind::from_selector(selector);
            assert_eq!(kind, want, "{selector}");
            assert_eq!(kind.to_string(), selector.trim_start_matches("--"));
        }
    }

    #[test]
    fn package_files() {
        assert!(is_file("src/lib.rs", "src/lib.rs"));
        assert!(is_file("crates/alpha/src/lib.rs", "src/lib.rs"));
        assert!(!is_file("crates/notsrc/lib.rs", "src/lib.rs"));
        assert!(!is_file("xsrc/lib.rs", "src/lib.rs"));
        let header =
            Header::running(r"unittests crates\alpha\src\main.rs (target\debug\deps\alpha-1)");
        assert!(header.main_bin);
        assert_eq!(header.kind.to_string(), "bin alpha");
    }

    #[test]
    fn custom_paths_and_crate_names() {
        let header = Header::running(
            "unittests crates/core/main.rs (target/debug/build/ripgrep/1/out/rg-1)",
        );
        assert_eq!(header.kind, Kind::Bin(Some("rg".to_string())));
        assert_eq!(header.selector.as_deref(), Some("--bin rg"));
        assert!(!header.main_bin);
        let header =
            Header::running("unittests lib/core.rs (target/debug/build/demo/1/out/demo-1)");
        assert_eq!(header.kind, Kind::Other("lib/core.rs".to_string()));
        let header =
            Header::running("unittests crates/x/lib.rs (target/debug/build/demo/1/out/demo-1)");
        assert_eq!(header.kind, Kind::Lib);
        let header = Header::running("it/main.rs (target/debug/build/demo/1/out/it-1)");
        assert_eq!(header.kind, Kind::Other("it/main.rs".to_string()));
        let header =
            Header::running("unittests src/main.rs (target/debug/build/demo/1/out/foo_cli-1)");
        assert_eq!(header.kind, Kind::Bin(Some("foo_cli".to_string())));
        assert_eq!(header.selector, None);
        let header = Header::running("tests/api.rs (target/debug/build/demo/1/out/my_api-1)");
        assert_eq!(header.kind, Kind::Test("my_api".to_string()));
        assert_eq!(header.selector, None);
        let header = Header::running("tests/api.rs (target/debug/build/demo/1/out/contract-1)");
        assert_eq!(header.selector.as_deref(), Some("--test contract"));
    }

    #[test]
    fn target_names() {
        let cases = [
            ("src/bin/tool.rs", "bin tool", Some("--bin tool")),
            ("src/bin/tool/main.rs", "bin tool", Some("--bin tool")),
            ("tests/api/main.rs", "test api", Some("--test api")),
            ("benches/speed.rs", "bench speed", Some("--bench speed")),
            ("lib/custom.rs", "lib/custom.rs", None),
        ];
        for (source, label, selector) in cases {
            let (got_kind, got_selector) = target_from_source(source, Some("pkg"), None, false);
            assert_eq!(got_kind.to_string(), label);
            assert_eq!(got_selector.as_deref(), selector);
        }
    }

    #[test]
    fn binary_names_from_paths() {
        let cases = [
            (
                "target/debug/build/alpha-core/df0a/out/alpha_core-df0a",
                Some("alpha-core"),
            ),
            (
                "/build/checkout/target/debug/build/demo/123/out/demo-123",
                Some("demo"),
            ),
            ("target/debug/deps/alpha_core-0123abcd", None),
            ("target\\debug\\deps\\alpha_core-0123abcd.exe", None),
        ];
        for (path, package) in cases {
            let (got_package, got_krate) = binary_names(path);
            assert_eq!(got_package.as_deref(), package, "{path}");
            assert!(got_krate.is_some(), "{path}");
        }
    }

    #[test]
    fn custom_names_and_failure_shapes() {
        let report = fixture("edge.txt");
        assert_labels(
            &report,
            &[
                (Some("my-tool"), "lib", Status::Fail),
                (Some("my-tool"), "bin mt", Status::Fail),
                (Some("my-tool"), "test it", Status::Fail),
                (Some("my-tool"), "doc", Status::Fail),
            ],
        );
        let reruns: Vec<_> = report.targets.iter().map(|t| t.rerun_args()).collect();
        let reruns: Vec<_> = reruns.iter().map(|r| r.as_deref()).collect();
        assert_eq!(
            reruns,
            [
                Some("--lib"),
                Some("--bin mt"),
                Some("--test it"),
                Some("--doc")
            ]
        );
        let no_panic = &report.targets[0].tests;
        let no_panic = no_panic
            .iter()
            .find(|t| t.name == "tests::no_panic")
            .unwrap();
        assert!(no_panic.output.contains("did not panic as expected"));
        assert!(!report.stopped_early);
    }

    #[test]
    fn nocapture_output_that_looks_like_cargo() {
        let report = fixture("edge-nocapture.txt");
        let lib = &report.targets[0];
        assert_eq!(report.targets.len(), 4);
        assert_eq!(lib.kind.to_string(), "lib");
        assert_eq!(lib.status(), Status::Fail);
        assert_eq!(lib.count(Status::Pass), 2);
        assert_eq!(lib.count(Status::Fail), 4);
        assert_eq!(lib.count(Status::Skip), 1);
        assert_eq!(lib.count(Status::Abort), 0);
    }

    #[test]
    fn crash_without_suite_end_then_next_binary() {
        let input = r#"     Running tests/a.rs (target/debug/deps/a-0001)
{ "type": "suite", "event": "started", "test_count": 1 }
{ "type": "test", "event": "started", "name": "boom" }
error: test failed, to rerun pass `--test a`
     Running tests/b.rs (target/debug/deps/b-0002)
{ "type": "suite", "event": "started", "test_count": 1 }
{ "type": "test", "event": "started", "name": "fine" }
{ "type": "test", "name": "fine", "event": "ok" }
{ "type": "suite", "event": "ok", "passed": 1, "failed": 0, "ignored": 0 }
"#;
        let report = parse(input);
        assert_labels(
            &report,
            &[
                (None, "test a", Status::Abort),
                (None, "test b", Status::Pass),
            ],
        );
    }

    const LIB: &str = "Running unittests src/lib.rs (target/debug/build/demo/1/out/demo-1)";

    #[test]
    fn crash_before_first_event_fails() {
        let input = format!(
            r#"{LIB}
{{ "type": "suite", "event": "started", "test_count": 1 }}
{{ "type": "test", "event": "ok", "name": "works" }}
{{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }}
Running tests/crash.rs (target/debug/build/demo/2/out/crash-2)
error: test failed, to rerun pass `--test crash`
  process didn't exit successfully: `crash-2` (signal: 11, SIGSEGV: invalid memory reference)
error: 1 target failed:
    `--test crash`
"#
        );
        let report = parse(&input);
        assert!(report.failed());
        let crash = &report.targets[1];
        assert_eq!(crash.kind.to_string(), "test crash");
        assert_eq!(crash.status(), Status::Abort);
        assert!(!crash.is_empty());
        assert!(crash.exit_reason.as_deref().unwrap().contains("SIGSEGV"));
    }

    #[test]
    fn crash_after_suite_ok_fails() {
        let input = format!(
            r#"{LIB}
{{ "type": "suite", "event": "started", "test_count": 1 }}
{{ "type": "test", "event": "ok", "name": "works" }}
{{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }}
error: test failed, to rerun pass `--lib`
"#
        );
        let report = parse(&input);
        assert_eq!(report.targets[0].status(), Status::Fail);
        assert!(report.failed());
    }

    #[test]
    fn later_result_wins_over_printed_events() {
        let input = format!(
            r#"{LIB}
{{ "type": "suite", "event": "started", "test_count": 1 }}
{{ "type": "test", "event": "started", "name": "bad" }}
{{ "type": "test", "event": "ok", "name": "bad" }}
{{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }}
{{ "type": "test", "event": "failed", "name": "bad", "stdout": "real failure" }}
{{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }}
"#
        );
        let report = parse(&input);
        let target = &report.targets[0];
        assert_eq!(target.status(), Status::Fail);
        assert_eq!(target.count(Status::Fail), 1);
        assert_eq!(target.count(Status::Pass), 0);
        assert_eq!(target.tests[0].output, "real failure");
    }

    #[test]
    fn nocapture_output_is_kept_on_the_target() {
        let input = format!(
            r#"{LIB}
{{ "type": "suite", "event": "started", "test_count": 1 }}
{{ "type": "test", "event": "started", "name": "bad" }}
thread 'bad' panicked at src/lib.rs:3:1:
assertion failed: critical invariant
{{ "type": "test", "event": "failed", "name": "bad" }}
{{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }}
"#
        );
        let report = parse(&input);
        let output = report.targets[0].output.join("\n");
        assert!(output.contains("critical invariant"), "{output}");
    }

    #[test]
    fn event_after_partial_json_text() {
        let input = format!(
            r#"{LIB}
{{ "type": "suite", "event": "started", "test_count": 1 }}
{{ "type": "test", "event": "started", "name": "works" }}
log {{ "type": "unfinished" {{ "type": "test", "event": "ok", "name": "works" }}
{{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }}
"#
        );
        let report = parse(&input);
        assert_eq!(report.targets[0].status(), Status::Pass);
        assert_eq!(report.targets[0].count(Status::Pass), 1);
    }

    #[test]
    fn two_doc_suites_are_one_target() {
        let input = r#"Doc-tests demo
{ "type": "suite", "event": "started", "test_count": 1 }
{ "type": "test", "event": "ok", "name": "src/lib.rs - f (line 1)" }
{ "type": "suite", "event": "ok", "passed": 1, "failed": 0, "exec_time": 0.5 }
{ "type": "suite", "event": "started", "test_count": 1 }
{ "type": "test", "event": "failed", "name": "src/lib.rs - g (line 10)" }
{ "type": "suite", "event": "failed", "passed": 0, "failed": 1, "exec_time": 0.25 }
error: doctest failed, to rerun pass `--doc`
"#;
        let report = parse(input);
        assert_labels(&report, &[(Some("demo"), "doc", Status::Fail)]);
        assert_eq!(report.targets[0].tests.len(), 2);
        assert_eq!(report.targets[0].elapsed(), Some(0.75));
    }

    #[test]
    fn target_name_from_cargo_toml() {
        let header =
            Header::running("tests/smoke.rs (target/debug/build/demo/1/out/api_contract-1)");
        assert_eq!(header.kind.to_string(), "test api_contract");
        assert_eq!(header.selector, None);
        let header = Header::running("tests/my-api.rs (target/debug/build/demo/1/out/my_api-1)");
        assert_eq!(header.kind.to_string(), "test my-api");
    }

    #[test]
    fn doc_package_from_lib_only_and_rerun_hint() {
        let input = r#"Running unittests src/lib.rs (target/debug/build/alpha/1/out/shared-1)
{ "type": "suite", "event": "started", "test_count": 0 }
{ "type": "suite", "event": "ok", "passed": 0, "failed": 0 }
Running tests/shared.rs (target/debug/build/beta/2/out/shared-2)
{ "type": "suite", "event": "started", "test_count": 0 }
{ "type": "suite", "event": "ok", "passed": 0, "failed": 0 }
Doc-tests shared
{ "type": "suite", "event": "started", "test_count": 1 }
{ "type": "test", "event": "failed", "name": "src/lib.rs - f (line 1)" }
{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }
error: doctest failed, to rerun pass `-p alpha --doc`
"#;
        let report = parse(input);
        assert_eq!(report.targets[2].package.as_deref(), Some("alpha"));
    }

    #[test]
    fn timeout_reason_is_output() {
        let input = r#"{ "type": "suite", "event": "started", "test_count": 1 }
{ "type": "test", "event": "failed", "name": "slow", "exec_time": 61, "reason": "time limit exceeded" }
{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }
"#;
        let report = parse(input);
        assert_eq!(report.targets[0].tests[0].output, "time limit exceeded");
    }

    #[test]
    fn timeout_warning_is_not_a_result_or_output() {
        let input = r#"{ "type": "suite", "event": "started", "test_count": 1 }
{ "type": "test", "event": "started", "name": "slow" }
{ "type": "test", "event": "timeout", "name": "slow" }
{ "type": "test", "event": "ok", "name": "slow" }
{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }
"#;
        let report = parse(input);
        let target = &report.targets[0];
        assert_eq!(target.tests.len(), 1);
        assert_eq!(target.tests[0].status, Status::Pass);
        assert!(target.output.is_empty(), "{:?}", target.output);
    }

    #[test]
    fn colored_cargo_lines() {
        let input = "\x1b[1m\x1b[32m     Running\x1b[0m tests/api.rs (target/debug/build/demo/1/out/api-1)\n\
            { \"type\": \"suite\", \"event\": \"started\", \"test_count\": 0 }\n\
            { \"type\": \"suite\", \"event\": \"ok\", \"passed\": 0, \"failed\": 0 }\n";
        let report = parse(input);
        assert_labels(&report, &[(Some("demo"), "test api", Status::Pass)]);
    }

    #[test]
    fn quiet_names_from_rerun_hints() {
        let input = r#"{ "type": "suite", "event": "started", "test_count": 1 }
{ "type": "test", "event": "failed", "name": "src/lib.rs - f (line 1)" }
{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }
error: doctest failed, to rerun pass `-p alpha --doc`
"#;
        let report = parse(input);
        assert_labels(&report, &[(Some("alpha"), "doc", Status::Fail)]);
        assert!(report.targets[0].is_doc());
    }

    #[test]
    fn rerun_hint_after_text_without_newline() {
        let input = format!(
            r#"{LIB}
{{"type":"suite","event":"started","test_count":1}}
{{"type":"test","event":"ok","name":"works"}}
{{"type":"suite","event":"ok","passed":1,"failed":0}}
byeerror: test failed, to rerun pass `--lib`
  process didn't exit successfully: `demo-1` (signal: 11, SIGSEGV)
error: 1 target failed:
    `--lib`
"#
        );
        let report = parse(&input);
        let target = &report.targets[0];
        assert_eq!(target.status(), Status::Fail);
        assert_eq!(target.exit_reason.as_deref(), Some("signal: 11, SIGSEGV"));
        assert!(target.output.iter().any(|l| l == "bye"));
    }

    #[test]
    fn reopened_suite_replaces_printed_suite_end() {
        let input = r#"{"type":"suite","event":"started","test_count":1}
{"type":"test","event":"started","name":"works"}
{"type":"test","event":"ok","name":"works"}
{"type":"suite","event":"failed","passed":0,"failed":1,"filtered_out":9,"exec_time":10}
{"type":"test","event":"ok","name":"works"}
{"type":"suite","event":"ok","passed":1,"failed":0,"filtered_out":0,"exec_time":1}
"#;
        let report = parse(input);
        let target = &report.targets[0];
        assert_eq!(target.status(), Status::Pass);
        assert_eq!(target.elapsed(), Some(1.0));
        assert_eq!(target.filtered_out(), 0);
    }

    #[test]
    fn printed_rerun_hint_does_not_fail_a_passing_target() {
        let input = format!(
            r#"{LIB}
{{"type":"suite","event":"started","test_count":1}}
{{"type":"test","event":"started","name":"works"}}
error: test failed, to rerun pass `--lib`
{{"type":"test","event":"ok","name":"works"}}
{{"type":"suite","event":"ok","passed":1,"failed":0}}
"#
        );
        let report = parse(&input);
        assert_eq!(report.targets[0].status(), Status::Pass);
        assert!(!report.stopped_early);
    }

    #[test]
    fn unfinished_escape_before_event() {
        let input = "{\"type\":\"suite\",\"event\":\"started\",\"test_count\":1}\n\
            {\"type\":\"test\",\"event\":\"started\",\"name\":\"works\"}\n\
            \x1b[{ \"type\": \"test\", \"event\": \"ok\", \"name\": \"works\" }\n\
            {\"type\":\"suite\",\"event\":\"ok\",\"passed\":1,\"failed\":0}\n";
        let report = parse(input);
        assert_eq!(report.targets[0].status(), Status::Pass);
    }

    #[test]
    fn json_lines_that_are_not_events_are_output() {
        let input = r#"{"type":"suite","event":"started","test_count":1}
{"type":"test","event":"started","name":"bad"}
{"type":"error","message":"database unavailable"}
{"type":"test","event":"failed","name":"bad"}
{"type":"suite","event":"failed","passed":0,"failed":1}
"#;
        let report = parse(input);
        let output = report.targets[0].output.join("\n");
        assert!(output.contains("database unavailable"), "{output}");
    }

    #[test]
    fn quiet_doc_suites_are_one_target() {
        let input = r#"{"type":"suite","event":"started","test_count":1}
{"type":"test","event":"failed","name":"src/lib.rs - f (line 1)"}
{"type":"suite","event":"failed","passed":0,"failed":1}
{"type":"suite","event":"started","test_count":1}
{"type":"test","event":"ok","name":"src/lib.rs - g (line 10)"}
{"type":"suite","event":"ok","passed":1,"failed":0}
error: doctest failed, to rerun pass `--doc`
"#;
        let report = parse(input);
        assert_labels(&report, &[(None, "doc", Status::Fail)]);
        assert_eq!(report.targets[0].tests.len(), 2);
    }

    #[test]
    fn hint_restores_hyphen_in_target_name() {
        let input = r#"Running tests/smoke.rs (target/debug/build/demo/1/out/api_contract-1)
{"type":"suite","event":"started","test_count":1}
{"type":"test","event":"failed","name":"bad"}
{"type":"suite","event":"failed","passed":0,"failed":1}
error: test failed, to rerun pass `--test api-contract`
"#;
        let report = parse(input);
        assert_eq!(report.targets[0].kind.to_string(), "test api-contract");
    }

    #[test]
    fn header_at_end_of_input_is_abort() {
        let report = parse(&format!("{LIB}\n"));
        assert_labels(&report, &[(Some("demo"), "lib", Status::Abort)]);
    }

    #[test]
    fn doc_target_finishes_once() {
        let input = r#"Doc-tests demo
{"type":"suite","event":"started","test_count":1}
{"type":"test","event":"ok","name":"works"}
{"type":"suite","event":"ok","passed":1,"failed":0}
{"type":"suite","event":"started","test_count":1}
{"type":"test","event":"failed","name":"bad"}
{"type":"suite","event":"failed","passed":0,"failed":1}
"#;
        let mut parser = Parser::new();
        let mut finished: Vec<usize> = input.lines().filter_map(|l| parser.line(l)).collect();
        finished.extend(parser.flush());
        assert_eq!(finished, [0]);
    }

    const START1: &str = r#"{ "type": "suite", "event": "started", "test_count": 1 }"#;

    #[test]
    fn printed_process_error_does_not_fail_a_passing_test() {
        let input = format!(
            r#"{START1}
{{ "type": "test", "event": "started", "name": "works" }}
child process didn't exit successfully: `helper` (exit status: 1)
{{ "type": "test", "name": "works", "event": "ok" }}
{{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }}
"#
        );
        let report = parse(&input);
        assert_eq!(report.targets[0].status(), Status::Pass);
        assert!(!report.stopped_early);
        assert_eq!(report.targets[0].output.len(), 1);
    }

    #[test]
    fn printed_duplicate_start_is_ignored() {
        let input = format!(
            r#"{START1}
{{ "type": "test", "event": "started", "name": "works" }}
{{ "type": "test", "event": "started", "name": "works" }}
{{ "type": "test", "name": "works", "event": "ok" }}
{{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }}
"#
        );
        let report = parse(&input);
        assert_eq!(report.targets[0].status(), Status::Pass);
        assert_eq!(report.targets[0].tests.len(), 1);
    }

    #[test]
    fn quiet_doc_targets_of_two_packages_stay_apart() {
        let input = format!(
            r#"{START1}
{{ "type": "test", "name": "src/lib.rs - f (line 1)", "event": "failed" }}
{{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }}
error: doctest failed, to rerun pass `-p alpha --doc`
{START1}
{{ "type": "test", "name": "src/lib.rs - g (line 10)", "event": "failed" }}
{{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }}
error: doctest failed, to rerun pass `-p beta --doc`
error: 2 targets failed:
"#
        );
        let report = parse(&input);
        assert_labels(
            &report,
            &[
                (Some("alpha"), "doc", Status::Fail),
                (Some("beta"), "doc", Status::Fail),
            ],
        );
    }

    #[test]
    fn printed_failed_summary_keeps_later_output() {
        let input = format!(
            r#"{START1}
{{ "type": "test", "event": "started", "name": "bad" }}
error: 1 target failed:
database unavailable
{{ "type": "test", "name": "bad", "event": "failed" }}
{{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }}
"#
        );
        let report = parse(&input);
        let output = report.targets[0].output.join("\n");
        assert!(output.contains("database unavailable"), "{output}");
    }

    #[test]
    fn printed_report_type_json_is_output() {
        let input = format!(
            r#"{START1}
{{ "type": "test", "event": "started", "name": "bad" }}
{{"type":"report","message":"database unavailable"}}
{{ "type": "test", "name": "bad", "event": "failed" }}
{{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }}
{{ "type": "report", "total_time": 0.5, "compilation_time": 0.2 }}
"#
        );
        let report = parse(&input);
        let output = report.targets[0].output.join("\n");
        assert!(output.contains("database unavailable"), "{output}");
        assert!(!output.contains("total_time"), "{output}");
    }

    #[test]
    fn printed_hint_in_doc_suite_keeps_one_doc_target() {
        let input = format!(
            r#"Doc-tests demo
{START1}
{{ "type": "test", "event": "started", "name": "src/lib.rs - f (line 1)" }}
error: test failed, to rerun pass `--doc`
{{ "type": "test", "name": "src/lib.rs - f (line 1)", "event": "ok" }}
{{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }}
{START1}
{{ "type": "test", "event": "started", "name": "src/lib.rs - g (line 10)" }}
{{ "type": "test", "name": "src/lib.rs - g (line 10)", "event": "failed" }}
{{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }}
{{ "type": "report", "total_time": 0.5, "compilation_time": 0.2 }}
error: doctest failed, to rerun pass `--doc`
error: 1 target failed:
"#
        );
        let report = parse(&input);
        assert_labels(&report, &[(Some("demo"), "doc", Status::Fail)]);
        assert_eq!(report.targets[0].tests.len(), 2);
    }

    fn finished(input: &str) -> Vec<usize> {
        let mut parser = Parser::new();
        let mut finished: Vec<usize> = input.lines().filter_map(|l| parser.line(l)).collect();
        finished.extend(parser.flush());
        finished
    }

    #[test]
    fn quiet_doc_suites_finish_once() {
        let input = format!(
            r#"{START1}
{{ "type": "test", "name": "src/lib.rs - f (line 1)", "event": "ok" }}
{{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }}
{START1}
{{ "type": "test", "name": "src/lib.rs - g (line 10)", "event": "failed" }}
{{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }}
error: doctest failed, to rerun pass `--doc`
"#
        );
        assert_eq!(finished(&input), [0]);
    }

    #[test]
    fn crashed_target_finishes_once() {
        let input = format!(
            r#"{LIB}
{START1}
{{ "type": "test", "event": "started", "name": "works" }}
error: test failed, to rerun pass `--lib`
  process didn't exit successfully: `demo-1` (signal: 11, SIGSEGV)
error: 1 target failed:
"#
        );
        assert_eq!(finished(&input), [0]);
    }

    #[test]
    fn printed_hint_and_summary_do_not_fail_a_passing_test() {
        let input = format!(
            r#"{START1}
{{ "type": "test", "event": "started", "name": "works" }}
error: test failed, to rerun pass `--lib`
error: 1 target failed:
{{ "type": "test", "name": "works", "event": "ok" }}
{{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }}
"#
        );
        let report = parse(&input);
        assert_eq!(report.targets[0].status(), Status::Pass);
        assert_eq!(report.targets[0].count(Status::Pass), 1);
        assert!(!report.failed());
    }

    #[test]
    fn printed_result_for_another_test_is_output() {
        let input = format!(
            r#"{START1}
{{ "type": "test", "event": "started", "name": "works" }}
{{"type":"test","event":"failed","name":"sample","stdout":"example failure"}}
{{ "type": "test", "name": "works", "event": "ok" }}
{{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }}
"#
        );
        let report = parse(&input);
        let target = &report.targets[0];
        assert_eq!(target.status(), Status::Pass);
        assert_eq!(target.tests.len(), 1);
        assert!(target.output[0].contains("example failure"));
    }

    #[test]
    fn quiet_doc_report_ends_a_doc_target() {
        let input = format!(
            r#"{START1}
{{ "type": "test", "event": "started", "name": "src/lib.rs - f (line 1)" }}
{{ "type": "test", "name": "src/lib.rs - f (line 1)", "event": "ok" }}
{{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }}
{{ "type": "report", "total_time": 0.5, "compilation_time": 0.2 }}
{START1}
{{ "type": "test", "event": "started", "name": "src/lib.rs - g (line 10)" }}
{{ "type": "test", "name": "src/lib.rs - g (line 10)", "event": "failed" }}
{{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }}
{{ "type": "report", "total_time": 0.5, "compilation_time": 0.2 }}
error: doctest failed, to rerun pass `-p beta --doc`
error: 1 target failed:
"#
        );
        let report = parse(&input);
        assert_labels(
            &report,
            &[
                (None, "doc", Status::Pass),
                (Some("beta"), "doc", Status::Fail),
            ],
        );
        assert_eq!(finished(&input), [0, 1]);
    }

    #[test]
    fn printed_report_json_while_a_test_runs_is_output() {
        let input = format!(
            r#"{START1}
{{ "type": "test", "event": "started", "name": "bad" }}
{{"type":"report","total_time":0.1,"compilation_time":0.1,"message":"database unavailable"}}
{{ "type": "test", "name": "bad", "event": "failed" }}
{{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }}
"#
        );
        let report = parse(&input);
        let output = report.targets[0].output.join("\n");
        assert!(output.contains("database unavailable"), "{output}");
    }

    #[test]
    fn printed_hint_and_header_do_not_split_a_target() {
        let input = format!(
            r#"{START1}
{{ "type": "test", "event": "started", "name": "works" }}
error: test failed, to rerun pass `--lib`
Running tests/api.rs (target/debug/deps/api-0123456789abcdef)
{{ "type": "test", "name": "works", "event": "ok" }}
{{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }}
"#
        );
        let report = parse(&input);
        assert_labels(&report, &[(None, "#1", Status::Pass)]);
        let output = report.targets[0].output.join("\n");
        assert!(output.contains("Running tests/api.rs"), "{output}");
    }

    #[test]
    fn printed_start_for_another_test_is_dropped_at_suite_end() {
        let input = format!(
            r#"{START1}
{{ "type": "test", "event": "started", "name": "works" }}
{{"type":"test","event":"started","name":"sample"}}
{{ "type": "test", "name": "works", "event": "ok" }}
{{ "type": "suite", "event": "ok", "passed": 1, "failed": 0, "ignored": 0, "measured": 0 }}
"#
        );
        let report = parse(&input);
        let target = &report.targets[0];
        assert_eq!(target.status(), Status::Pass);
        assert_eq!(target.tests.len(), 1);
    }

    #[test]
    fn quiet_doc_suites_of_two_packages_without_report() {
        let input = format!(
            r#"{START1}
{{ "type": "test", "event": "started", "name": "src/lib.rs - f (line 1)" }}
{{ "type": "test", "name": "src/lib.rs - f (line 1)", "event": "ok" }}
{{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }}
{START1}
{{ "type": "test", "event": "started", "name": "src/lib.rs - g (line 10)" }}
{{ "type": "test", "name": "src/lib.rs - g (line 10)", "event": "failed" }}
{{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }}
error: doctest failed, to rerun pass `-p beta --doc`
error: 1 target failed:
"#
        );
        let report = parse(&input);
        assert_labels(&report, &[(None, "doc", Status::Fail)]);
        assert_eq!(
            report.targets[0].rerun_args().as_deref(),
            Some("-p beta --doc")
        );
    }

    #[test]
    fn printed_hint_and_summary_keep_later_output() {
        let input = format!(
            r#"{START1}
{{ "type": "test", "event": "started", "name": "bad" }}
error: test failed, to rerun pass `--lib`
error: 1 target failed:
database unavailable
{{ "type": "test", "name": "bad", "event": "failed" }}
{{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }}
"#
        );
        let report = parse(&input);
        let output = report.targets[0].output.join("\n");
        assert!(output.contains("database unavailable"), "{output}");
        assert!(report.other_lines.is_empty());
    }

    #[test]
    fn hint_names_a_lib_with_a_custom_path() {
        let input = r#"Running unittests tests/lib.rs (target/debug/build/demo/1/out/custom-1)
{ "type": "suite", "event": "started", "test_count": 1 }
{ "type": "test", "event": "started", "name": "bad" }
{ "type": "test", "name": "bad", "event": "failed", "stdout": "boom" }
{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }
error: test failed, to rerun pass `--lib`
"#;
        let report = parse(input);
        assert_labels(&report, &[(Some("demo"), "lib", Status::Fail)]);
    }
}
