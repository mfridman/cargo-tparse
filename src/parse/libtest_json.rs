//! Read the libtest-json format of RFC 3558, which libtest2 harnesses write.
//!
//! The format is experimental and can change. This module follows the crate
//! libtest-json 0.0.2. A harness writes, in this order:
//!
//!   discover_start, discover_case..., discover_complete,
//!   run_start, case_start / case_message / case_complete..., run_complete
//!
//! Cases run in parallel, so the case events of different cases mix. Each
//! event has "elapsed_s": seconds from the process start, as a string.
//!
//! libtest2 does not capture test output, so a test can always print lines
//! that look like events. The rules are the same as for libtest: an event
//! that does not fit the state of the run is test output.
//!
//! Rules:
//!
//! - A target opens at run_start, not at discover_start. A binary that only
//!   lists its tests (--list) then does not hold the next header line. If
//!   cargo did not say that it failed, it is empty.
//! - A case passes unless a case_message says "error" (fail) or "ignored"
//!   (skip). An error wins. A message of an unknown kind is kept as output
//!   and does not change the result. The time of a case is case_complete
//!   minus case_start, never less than zero.
//! - run_complete while cases run is test output, unless a case failed: a
//!   harness with fail-fast ends the run without waiting for running cases.
//!   Their case_complete can still come after run_complete, and it updates
//!   the case in place.
//! - The time of the target is the elapsed_s of run_complete. It includes
//!   the time to find the tests, like libtest's exec_time.
//! - "elapsed_s" can be a string or a number. Another value gives no time,
//!   but the event still counts.
//! - An event with an unknown name is test output. Inside a run, the report
//!   counts it, so a hint can say that the format changed.
//! - The selected cases (discover_case) give the number of tests, and the
//!   unselected cases give the filtered count. When discover_complete did
//!   not come, the number of tests that did not run is not known.

use serde::Deserialize;

use super::{EventFormat, Header, Parser, Status, Suite, Test};

pub(super) const EVENT_START: &str = "{\"event\":\"";

#[derive(Debug, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub(super) enum Event {
    DiscoverStart {},
    DiscoverCase(DiscoverCase),
    DiscoverComplete {},
    RunStart {},
    CaseStart(Case),
    CaseMessage(CaseMessage),
    CaseComplete(Case),
    RunComplete(Times),
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Deserialize)]
pub(super) struct Times {
    elapsed_s: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub(super) struct DiscoverCase {
    #[expect(dead_code)]
    name: String,
    #[serde(default)]
    mode: Mode,
    #[serde(default = "selected_default")]
    selected: bool,
}

fn selected_default() -> bool {
    true
}

#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    #[default]
    Test,
    Bench,
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
pub(super) struct Case {
    name: String,
    elapsed_s: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub(super) struct CaseMessage {
    name: String,
    kind: MessageKind,
    message: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum MessageKind {
    Error,
    Ignored,
    #[serde(other)]
    Other,
}

fn seconds(value: Option<&serde_json::Value>) -> Option<f64> {
    match value? {
        serde_json::Value::String(text) => text.parse().ok(),
        serde_json::Value::Number(number) => number.as_f64(),
        _ => None,
    }
    .filter(|seconds: &f64| seconds.is_finite())
}

impl Parser {
    pub(super) fn discovering(&self) -> Option<usize> {
        let index = self.current?;
        let target = &self.report.targets[index];
        let discovering = target.format == EventFormat::LibtestJson
            && !target.run_started
            && !target.finished
            && self.open.is_none();
        discovering.then_some(index)
    }

    pub(super) fn close_listed(&mut self) {
        let Some(index) = self.discovering() else {
            return;
        };
        let target = &mut self.report.targets[index];
        if !target.cargo_failed && target.tests.is_empty() {
            target.test_count = 0;
            target.finished = true;
        }
    }

    fn running_case(&self, name: &str) -> Option<(usize, usize)> {
        let index = self
            .open_with(EventFormat::LibtestJson)
            .or(self.last.filter(|&index| {
                let target = &self.report.targets[index];
                target.format == EventFormat::LibtestJson && target.finished
            }))?;
        let tests = &self.report.targets[index].tests;
        let test = tests
            .iter()
            .rposition(|t| t.name == name && t.status == Status::Abort)?;
        Some((index, test))
    }

    pub(super) fn json_event(&mut self, event: Event, text: &str) -> Option<usize> {
        match event {
            Event::DiscoverStart {} => {
                if self.open.is_some() || self.discovering().is_some() {
                    self.other_line(text);
                    return None;
                }
                let finished = self.done_later.take();
                self.crashed = None;
                let index = match self.pending.take() {
                    Some(header) => self.push_target(header, 0),
                    None => {
                        let number = self.report.targets.len() + 1;
                        self.push_target(Header::anonymous(number), 0)
                    }
                };
                self.report.targets[index].format = EventFormat::LibtestJson;
                self.doc_continues = false;
                finished
            }
            Event::DiscoverCase(case) => {
                let Some(index) = self.discovering() else {
                    self.other_line(text);
                    return None;
                };
                let target = &mut self.report.targets[index];
                match (case.mode, case.selected) {
                    (Mode::Test, true) => target.test_count += 1,
                    (Mode::Test, false) => target.unselected += 1,
                    _ => {}
                }
                None
            }
            Event::DiscoverComplete {} => {
                match self.discovering() {
                    Some(index) => self.report.targets[index].discovered = true,
                    None => self.other_line(text),
                }
                None
            }
            Event::RunStart {} => {
                match self.discovering() {
                    Some(index) => {
                        let target = &mut self.report.targets[index];
                        target.run_started = true;
                        target.suite_start = target.tests.len();
                        self.open = Some(index);
                    }
                    None => self.other_line(text),
                }
                None
            }
            Event::CaseStart(case) => {
                let Some(index) = self.open_with(EventFormat::LibtestJson) else {
                    self.other_line(text);
                    return None;
                };
                let target = &mut self.report.targets[index];
                let running = |t: &Test| t.name == case.name && t.status == Status::Abort;
                if target.tests.iter().any(running) {
                    return None;
                }
                let mut test = Test::new(case.name, Status::Abort, None, String::new());
                test.start = seconds(case.elapsed_s.as_ref());
                target.tests.push(test);
                None
            }
            Event::CaseMessage(message) => {
                let Some((index, test)) = self.running_case(&message.name) else {
                    self.other_line(text);
                    return None;
                };
                let test = &mut self.report.targets[index].tests[test];
                match message.kind {
                    MessageKind::Error => test.outcome = Some(Status::Fail),
                    MessageKind::Ignored if test.outcome.is_none() => {
                        test.outcome = Some(Status::Skip);
                    }
                    _ => {}
                }
                if let Some(text) = message.message {
                    if !test.output.is_empty() {
                        test.output.push('\n');
                    }
                    test.output.push_str(&text);
                }
                None
            }
            Event::CaseComplete(case) => {
                let Some((index, test)) = self.running_case(&case.name) else {
                    self.other_line(text);
                    return None;
                };
                let test = &mut self.report.targets[index].tests[test];
                test.status = test.outcome.unwrap_or(Status::Pass);
                let end = seconds(case.elapsed_s.as_ref());
                test.elapsed = test
                    .start
                    .zip(end)
                    .map(|(start, end)| (end - start).max(0.0));
                None
            }
            Event::RunComplete(times) => {
                let Some(index) = self.open_with(EventFormat::LibtestJson) else {
                    self.other_line(text);
                    return None;
                };
                let target = &mut self.report.targets[index];
                let tests = &target.tests[target.suite_start.min(target.tests.len())..];
                let running = tests.iter().any(|t| t.status == Status::Abort);
                let failed = tests.iter().any(|t| t.status == Status::Fail);
                if running && !failed {
                    self.other_line(text);
                    return None;
                }
                self.open = None;
                target.finished = true;
                target.suites.push(Suite {
                    failed,
                    filtered_out: target.unselected,
                    elapsed: seconds(times.elapsed_s.as_ref()),
                });
                self.done_later = Some(index);
                None
            }
            Event::Unknown => {
                let in_run = self.open_with(EventFormat::LibtestJson).is_some()
                    || self.discovering().is_some();
                if in_run {
                    self.report.unknown_events += 1;
                }
                self.other_line(text);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{EventFormat, Kind, Parser, Report, Status, Target};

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

    fn counts(target: &Target) -> [usize; 4] {
        [Status::Pass, Status::Fail, Status::Skip, Status::Abort].map(|s| target.count(s))
    }

    fn test<'a>(target: &'a Target, name: &str) -> &'a super::Test {
        target.tests.iter().find(|t| t.name == name).unwrap()
    }

    const HEADER: &str = "     Running tests/mimic.rs (target/debug/build/demo/1/out/mimic-1)";

    #[test]
    fn mixed_formats_in_one_run() {
        let report = fixture("libtest-json.txt");
        let [lib, mimic, doc] = &report.targets[..] else {
            panic!("{:?}", report.targets);
        };
        assert_eq!(lib.format, EventFormat::Libtest);
        assert_eq!(counts(lib), [1, 1, 1, 0]);
        assert_eq!(mimic.format, EventFormat::LibtestJson);
        assert_eq!(mimic.kind, Kind::Test("mimic".to_string()));
        assert_eq!(counts(mimic), [3, 2, 1, 0]);
        assert_eq!(mimic.status(), Status::Fail);
        assert_eq!(mimic.not_run(), Some(0));
        assert_eq!(test(mimic, "fails").output, "expected 1, got 2");
        assert_eq!(test(mimic, "panics").output, "test panicked: boom in mimic");
        assert_eq!(test(mimic, "ignored_with_reason").output, "needs network");
        let slow = test(mimic, "slow_passes").elapsed.unwrap();
        assert!((0.19..0.21).contains(&slow), "{slow}");
        assert!(
            mimic
                .output
                .contains(&"hello from a mimic test".to_string())
        );
        assert!(doc.is_empty());
    }

    #[test]
    fn crash_leaves_running_cases_aborted() {
        let report = fixture("libtest-json-abort.txt");
        let mimic = &report.targets[0];
        assert_eq!(mimic.status(), Status::Abort);
        assert_eq!(counts(mimic), [2, 2, 1, 2]);
        assert_eq!(test(mimic, "aborts").status, Status::Abort);
        assert_eq!(
            mimic.exit_reason.as_deref(),
            Some("signal: 6, SIGABRT: process abort signal")
        );
        assert_eq!(mimic.not_run(), Some(0));
    }

    #[test]
    fn fail_fast_run_complete_with_running_cases() {
        let report = fixture("libtest-json-fail-fast.txt");
        let mimic = &report.targets[0];
        assert!(mimic.finished);
        assert_eq!(mimic.status(), Status::Fail);
        assert_eq!(counts(mimic), [1, 1, 1, 2]);
        assert_eq!(mimic.not_run(), Some(1));
    }

    #[test]
    fn late_case_complete_after_fail_fast_run_complete() {
        let input = format!(
            "{HEADER}\n{}",
            r#"{"event":"discover_start"}
{"event":"discover_case","name":"a"}
{"event":"discover_case","name":"slow"}
{"event":"discover_complete"}
{"event":"run_start"}
{"event":"case_start","name":"a","elapsed_s":"0.1"}
{"event":"case_start","name":"slow","elapsed_s":"0.1"}
{"event":"case_message","name":"a","kind":"error","message":"bad"}
{"event":"case_complete","name":"a","elapsed_s":"0.2"}
{"event":"run_complete","elapsed_s":"0.3"}
{"event":"case_complete","name":"slow","elapsed_s":"0.6"}
"#
        );
        let report = parse(&input);
        let target = &report.targets[0];
        assert_eq!(counts(target), [1, 1, 0, 0]);
        assert_eq!(target.status(), Status::Fail);
        assert_eq!(target.elapsed(), Some(0.3));
        let slow = test(target, "slow").elapsed.unwrap();
        assert!((slow - 0.5).abs() < 1e-9, "{slow}");
        assert!(target.output.is_empty(), "{:?}", target.output);
    }

    #[test]
    fn printed_run_complete_while_cases_run_is_output() {
        let input = format!(
            "{HEADER}\n{}",
            r#"{"event":"discover_start"}
{"event":"discover_case","name":"a"}
{"event":"discover_complete"}
{"event":"run_start"}
{"event":"case_start","name":"a"}
{"event":"run_complete"}
{"event":"case_complete","name":"a"}
{"event":"run_complete"}
"#
        );
        let report = parse(&input);
        let target = &report.targets[0];
        assert_eq!(target.status(), Status::Pass);
        assert_eq!(counts(target), [1, 0, 0, 0]);
        assert_eq!(target.output, [r#"{"event":"run_complete"}"#]);
    }

    #[test]
    fn listed_tests_do_not_hold_the_next_header() {
        let input = format!(
            "{HEADER}\n{}",
            r#"{"event":"discover_start"}
{"event":"discover_case","name":"a"}
{"event":"discover_complete"}
     Running unittests src/lib.rs (target/debug/build/demo/1/out/demo-1)
{ "type": "suite", "event": "started", "test_count": 1 }
{ "type": "test", "event": "started", "name": "t" }
{ "type": "test", "event": "ok", "name": "t" }
{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }
"#
        );
        let report = parse(&input);
        assert!(report.targets[0].is_empty());
        assert_eq!(report.targets[1].kind, Kind::Lib);
        assert_eq!(counts(&report.targets[1]), [1, 0, 0, 0]);
    }

    #[test]
    fn crash_while_finding_tests() {
        let input = format!(
            "{HEADER}\n{}",
            r#"{"event":"discover_start"}
{"event":"discover_case","name":"a"}
error: test failed, to rerun pass `--test mimic`

Caused by:
  process didn't exit successfully: `mimic-1` (signal: 11, SIGSEGV: invalid memory reference)
"#
        );
        let report = parse(&input);
        let target = &report.targets[0];
        assert_eq!(target.status(), Status::Abort);
        assert_eq!(target.not_run(), None);
        assert!(target.exit_reason.as_deref().unwrap().contains("SIGSEGV"));
    }

    #[test]
    fn events_of_the_other_format_are_output() {
        let input = format!(
            "{HEADER}\n{}",
            r#"{"event":"discover_start"}
{"event":"discover_case","name":"a"}
{"event":"discover_complete"}
{"event":"run_start"}
{"event":"case_start","name":"a"}
{ "type": "test", "event": "failed", "name": "a" }
{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }
{"event":"case_complete","name":"a"}
{"event":"run_complete"}
     Running unittests src/lib.rs (target/debug/build/demo/1/out/demo-1)
{ "type": "suite", "event": "started", "test_count": 1 }
{ "type": "test", "event": "started", "name": "t" }
{"event":"case_start","name":"t"}
{"event":"case_complete","name":"t"}
{"event":"run_complete"}
{ "type": "test", "event": "ok", "name": "t" }
{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }
"#
        );
        let report = parse(&input);
        let [json, classic] = &report.targets[..] else {
            panic!("{:?}", report.targets);
        };
        assert_eq!(json.status(), Status::Pass);
        assert_eq!(counts(json), [1, 0, 0, 0]);
        assert_eq!(json.output.len(), 2);
        assert_eq!(classic.status(), Status::Pass);
        assert_eq!(counts(classic), [1, 0, 0, 0]);
        assert_eq!(classic.output.len(), 3);
    }

    #[test]
    fn elapsed_as_number_or_bad_value() {
        let input = format!(
            "{HEADER}\n{}",
            r#"{"event":"discover_start"}
{"event":"discover_complete"}
{"event":"run_start"}
{"event":"case_start","name":"a","elapsed_s":1}
{"event":"case_complete","name":"a","elapsed_s":1.5}
{"event":"case_start","name":"b","elapsed_s":"soon"}
{"event":"case_complete","name":"b","elapsed_s":"2"}
{"event":"run_complete","elapsed_s":null}
"#
        );
        let report = parse(&input);
        let target = &report.targets[0];
        assert_eq!(counts(target), [2, 0, 0, 0]);
        assert_eq!(test(target, "a").elapsed, Some(0.5));
        assert_eq!(test(target, "b").elapsed, None);
        assert_eq!(target.elapsed(), None);
    }

    #[test]
    fn unknown_kinds_and_events() {
        let input = format!(
            "{HEADER}\n{}",
            r#"{"event":"discover_start"}
{"event":"discover_complete"}
{"event":"run_start"}
{"event":"case_start","name":"a"}
{"event":"case_message","name":"a","kind":"warning","message":"slow"}
{"event":"case_progress","name":"a"}
{"event":"case_complete","name":"a"}
{"event":"run_complete"}
"#
        );
        let report = parse(&input);
        let target = &report.targets[0];
        assert_eq!(test(target, "a").status, Status::Pass);
        assert_eq!(test(target, "a").output, "slow");
        assert_eq!(report.unknown_events, 1);
        assert_eq!(target.output, [r#"{"event":"case_progress","name":"a"}"#]);
    }

    #[test]
    fn messages_for_cases_that_do_not_run_are_output() {
        let input = format!(
            "{HEADER}\n{}",
            r#"{"event":"case_start","name":"early"}
{"event":"discover_start"}
{"event":"discover_complete"}
{"event":"run_start"}
{"event":"case_start","name":"a"}
{"event":"case_start","name":"a"}
{"event":"case_message","name":"other","kind":"error"}
{"event":"case_complete","name":"other"}
{"event":"case_message","name":"a","kind":"ignored"}
{"event":"case_message","name":"a","kind":"error","message":"bad"}
{"event":"case_message","name":"a","kind":"ignored"}
{"event":"case_complete","name":"a"}
{"event":"run_complete"}
"#
        );
        let report = parse(&input);
        let target = &report.targets[0];
        assert_eq!(target.tests.len(), 1);
        assert_eq!(test(target, "a").status, Status::Fail);
        assert_eq!(target.output.len(), 3, "{:?}", target.output);
    }

    #[test]
    fn harness_that_rejects_an_argument() {
        let input = format!(
            "{HEADER}\n{}",
            "unexpected argument, found `--report-time`
error: test failed, to rerun pass `--test mimic`

Caused by:
  process didn't exit successfully: `mimic-1 --report-time` (exit status: 1)
"
        );
        let report = parse(&input);
        let target = &report.targets[0];
        assert_eq!(target.status(), Status::Abort);
        assert_eq!(
            target.output[0],
            "unexpected argument, found `--report-time`"
        );
    }
}
