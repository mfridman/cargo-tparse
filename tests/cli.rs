//! End-to-end tests: run the binary on input from tests/testdata/ or on
//! short inputs, and check stdout, stderr and the exit code.
//!
//! The tests of the total time use a live pipe. They wait for the first
//! progress line before they time anything: then cargo tparse has started
//! its clock, so a slow process start cannot make the total less than the
//! time the test waits.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Output, Stdio};

fn run(input: &str, args: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_cargo-tparse"))
        .args(args)
        .env_remove("CLICOLOR_FORCE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/testdata/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

#[test]
fn failed_tests_exit_one_with_rerun_command() {
    let output = run(&fixture("workspace.txt"), &[]);
    assert_eq!(output.status.code(), Some(1));
    let text = stdout(&output);
    assert!(text.contains("rerun: cargo test -p alpha-core --lib -- t::fails --exact"));
    assert!(text.contains("3 passed, 1 failed, 0 skipped"));
}

#[test]
fn cargo_subcommand_argument_is_ignored() {
    let output = run(
        &fixture("workspace.txt"),
        &["tparse", "--format", "markdown"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).contains("| Status |"));
}

#[test]
fn piped_output_has_no_color() {
    let output = run(&fixture("single.txt"), &[]);
    let text = stdout(&output);
    assert!(text.contains("tests::bad"));
    assert!(!text.contains('\x1b'));
}

#[test]
fn markdown_summary() {
    let output = run(&fixture("single.txt"), &["--format", "markdown"]);
    let text = stdout(&output);
    assert!(text.contains("| Status | Elapsed | Package | Target | Pass | Fail | Skip |"));
    assert!(text.contains("Rerun: `cargo test --lib -- tests::bad --exact`"));
}

#[test]
fn progress_prints_a_line_for_each_target() {
    let output = run(&fixture("workspace.txt"), &["--progress"]);
    let text = stdout(&output);
    let start = "    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.00s\n\
        FAIL   alpha-core lib  1 failed";
    assert!(text.starts_with(start), "{text}");
    assert!(text.contains("PASS   beta bin"));
}

#[test]
fn progress_prints_cargo_status_lines() {
    let input = concat!(
        "    Updating crates.io index\n",
        "   Compiling demo v0.1.0 (/src/demo)\n",
        "warning: unused variable: `x`\n",
        "    Finished `test` profile [unoptimized + debuginfo] target(s) in 1.00s\n",
        "     Running tests/api.rs (target/debug/deps/api-0123abcd)\n",
        r#"{ "type": "suite", "event": "started", "test_count": 1 }"#,
        "\n",
        "   Compiling fake v0.0.0\n",
        r#"{ "type": "test", "name": "works", "event": "ok" }"#,
        "\n",
        r#"{ "type": "suite", "event": "ok", "passed": 1, "failed": 0, "exec_time": 0.002 }"#,
        "\n",
    );
    let text = stdout(&run(input, &["--progress"]));
    let progress = "    Updating crates.io index\n\
        \x20  Compiling demo v0.1.0 (/src/demo)\n\
        \x20   Finished `test` profile [unoptimized + debuginfo] target(s) in 1.00s\n\
        PASS   test api  0.00s\n\n";
    assert!(text.starts_with(progress), "{text}");
    assert!(!text.contains("fake"), "{text}");
    let text = stdout(&run(input, &[]));
    assert!(!text.contains("Compiling"), "{text}");
}

#[test]
fn build_error_prints_cargo_output() {
    let output = run(&fixture("build-error.txt"), &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).contains("error[E0308]"));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("no test events found"));
}

#[test]
fn passing_run_exits_zero() {
    let input = concat!(
        "     Running tests/api.rs (target/debug/deps/api-0123abcd)\n",
        r#"{ "type": "suite", "event": "started", "test_count": 1 }"#,
        "\n",
        r#"{ "type": "test", "event": "started", "name": "works" }"#,
        "\n",
        r#"{ "type": "test", "name": "works", "event": "ok" }"#,
        "\n",
        r#"{ "type": "suite", "event": "ok", "passed": 1, "failed": 0, "exec_time": 0.002 }"#,
        "\n",
    );
    let output = run(input, &[]);
    assert_eq!(output.status.code(), Some(0));
    assert!(stdout(&output).contains("1 passed, 0 failed, 0 skipped"));
}

#[test]
fn empty_input_exits_one() {
    let output = run("", &[]);
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn rerun_commands_match_cargo_hints() {
    let text = stdout(&run(&fixture("edge.txt"), &[]));
    assert!(text.contains("rerun: cargo test --bin mt -- t::bin_fails --exact"));
    assert!(text.contains("rerun: cargo test --lib -- 'tests::ünïcödé_名前' --exact"));
    assert!(text.contains("rerun: cargo test --doc -- two\n"), "{text}");
}

#[test]
fn doc_rerun_filter_is_the_rarest_word() {
    let input = concat!(
        "   Doc-tests demo\n",
        r#"{ "type": "suite", "event": "started", "test_count": 4 }"#,
        "\n",
        r#"{ "type": "test", "event": "failed", "name": "src/lib.rs - add (line 10)" }"#,
        "\n",
        r#"{ "type": "test", "event": "ok", "name": "src/lib.rs - add_all (line 20)" }"#,
        "\n",
        r#"{ "type": "test", "event": "failed", "name": "src/lib.rs - (line 5)" }"#,
        "\n",
        r#"{ "type": "test", "event": "ok", "name": "src/lib.rs - Thing::new (line 50)" }"#,
        "\n",
        r#"{ "type": "suite", "event": "failed", "passed": 2, "failed": 2 }"#,
        "\n",
    );
    let text = stdout(&run(input, &[]));
    assert!(
        text.contains("rerun: cargo test --doc -- '10)'\n"),
        "{text}"
    );
    assert!(text.contains("rerun: cargo test --doc -- '5)'\n"), "{text}");
}

#[test]
fn compact_json_and_no_finished_targets() {
    let input = concat!(
        "     Running tests/a.rs (target/debug/deps/a-0001)\n",
        r#"{"type":"suite","event":"started","test_count":1}"#,
        "\n",
        r#"{"type":"test","event":"started","name":"hangs"}"#,
        "\n",
    );
    let output = run(input, &[]);
    assert_eq!(output.status.code(), Some(1));
    let text = stdout(&output);
    assert!(text.contains("ABORT  hangs  test a"), "{text}");
    assert!(
        text.contains("0 passed, 1 failed, 0 skipped in 0.00s"),
        "{text}"
    );
}

#[test]
fn markdown_output_cannot_break_out_of_code() {
    let input = concat!(
        "Doc-tests demo\n",
        r#"{ "type": "suite", "event": "started", "test_count": 1 }"#,
        "\n",
        r#"{ "type": "test", "event": "failed", "name": "src/a`b.rs - f (line 1)", "stdout": "before\n````\n# forged heading\n````\nafter" }"#,
        "\n",
        r#"{ "type": "suite", "event": "failed", "passed": 0, "failed": 1 }"#,
        "\n",
    );
    let text = stdout(&run(input, &["--format", "markdown"]));
    assert!(text.contains("``src/a`b.rs - f (line 1)``"), "{text}");
    assert!(
        text.contains("`````text\nbefore\n````\n# forged heading"),
        "{text}"
    );
}

#[test]
fn wide_characters_keep_the_table_aligned() {
    let input = concat!(
        "Running tests/界.rs (target/debug/build/demo/1/out/界-1)\n",
        r#"{ "type": "suite", "event": "started", "test_count": 1 }"#,
        "\n",
        r#"{ "type": "test", "event": "ok", "name": "works" }"#,
        "\n",
        r#"{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }"#,
        "\n",
    );
    let text = stdout(&run(input, &[]));
    let widths: Vec<usize> = text
        .lines()
        .filter(|l| l.starts_with('│') || l.starts_with('┌'))
        .map(unicode_width::UnicodeWidthStr::width)
        .collect();
    assert!(widths.windows(2).all(|w| w[0] == w[1]), "{text}");
}

#[test]
fn zero_tests_show_filtered_count() {
    let input = concat!(
        r#"{ "type": "suite", "event": "started", "test_count": 0 }"#,
        "\n",
        r#"{ "type": "suite", "event": "ok", "passed": 0, "failed": 0, "filtered_out": 12 }"#,
        "\n",
    );
    let output = run(input, &[]);
    assert_eq!(output.status.code(), Some(0));
    assert!(stdout(&output).contains("0 passed, 0 failed, 0 skipped, 12 filtered out"));
}

#[test]
fn crashed_target_without_tests_is_reported() {
    let input = concat!(
        "Running tests/crash.rs (target/debug/build/demo/2/out/crash-2)\n",
        "error: test failed, to rerun pass `--test crash`\n",
        "  process didn't exit successfully: `crash-2` (signal: 11, SIGSEGV: invalid memory reference)\n",
    );
    let output = run(input, &[]);
    assert_eq!(output.status.code(), Some(1));
    let text = stdout(&output);
    assert!(text.contains("ABORT  demo test crash"), "{text}");
    assert!(text.contains("Exit: signal: 11"), "{text}");
    assert!(text.contains("rerun: cargo test --test crash\n"), "{text}");
}

#[test]
fn stable_toolchain_hint() {
    let input = concat!(
        "     Running unittests src/lib.rs (target/debug/build/demo/1/out/demo-1)\n",
        "error: the option `Z` is only accepted on the nightly compiler\n",
        "error: test failed, to rerun pass `--lib`\n",
    );
    let output = run(input, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).contains("needs a nightly toolchain"));
}

#[test]
fn markdown_color_codes_cannot_join_backticks() {
    let input = concat!(
        r#"{"type":"suite","event":"started","test_count":1}"#,
        "\n",
        r#"{"type":"test","event":"failed","name":"bad","stdout":"before\n`\u001b[0m``\n# forged heading\n`\u001b[0m``\nafter"}"#,
        "\n",
        r#"{"type":"suite","event":"failed","passed":0,"failed":1}"#,
        "\n",
    );
    let text = stdout(&run(input, &["--format", "markdown"]));
    assert!(
        text.contains("````text\nbefore\n```\n# forged heading"),
        "{text}"
    );
}

#[test]
fn markdown_escapes_target_names() {
    let input = concat!(
        "Running tests/__api__.rs (target/debug/build/demo/1/out/__api__-1)\n",
        r#"{"type":"suite","event":"started","test_count":1}"#,
        "\n",
        r#"{"type":"test","event":"failed","name":"works"}"#,
        "\n",
        r#"{"type":"suite","event":"failed","passed":0,"failed":1}"#,
        "\n",
    );
    let text = stdout(&run(input, &["--format", "markdown"]));
    assert!(text.contains(r"| test \_\_api\_\_ |"), "{text}");
    assert!(text.contains(r"(demo test \_\_api\_\_)"), "{text}");
}

#[test]
fn crash_after_failed_test_shows_exit() {
    let input = concat!(
        "     Running unittests src/lib.rs (target/debug/build/demo/1/out/demo-1)\n",
        r#"{"type":"suite","event":"started","test_count":1}"#,
        "\n",
        r#"{"type":"test","event":"failed","name":"bad"}"#,
        "\n",
        r#"{"type":"suite","event":"failed","passed":0,"failed":1}"#,
        "\n",
        "error: test failed, to rerun pass `--lib`\n",
        "\n",
        "Caused by:\n",
        "  process didn't exit successfully: `demo-1` (signal: 11, SIGSEGV)\n",
    );
    let text = stdout(&run(input, &[]));
    assert!(
        text.contains("More from demo lib:\n\n    Exit: signal: 11, SIGSEGV"),
        "{text}"
    );
}

#[test]
fn progress_waits_for_cargo_failure_hint() {
    let input = concat!(
        "     Running unittests src/lib.rs (target/debug/build/demo/1/out/demo-1)\n",
        r#"{"type":"suite","event":"started","test_count":1}"#,
        "\n",
        r#"{"type":"test","event":"ok","name":"works"}"#,
        "\n",
        r#"{"type":"suite","event":"ok","passed":1,"failed":0}"#,
        "\n",
        "error: test failed, to rerun pass `--lib`\n",
    );
    let text = stdout(&run(input, &["--progress"]));
    assert!(text.starts_with("FAIL   demo lib"), "{text}");
    assert!(!text.contains("PASS   demo lib"), "{text}");
}

#[test]
fn markdown_control_characters_cannot_join_backticks() {
    let input = concat!(
        r#"{"type":"suite","event":"started","test_count":1}"#,
        "\n",
        r#"{"type":"test","event":"failed","name":"bad","stdout":"before\n`\u0000``\n# forged heading\n`\u0008``\nafter"}"#,
        "\n",
        r#"{"type":"suite","event":"failed","passed":0,"failed":1}"#,
        "\n",
    );
    let text = stdout(&run(input, &["--format", "markdown"]));
    assert!(
        text.contains("````text\nbefore\n```\n# forged heading"),
        "{text}"
    );
}

#[test]
fn package_rows() {
    let text = stdout(&run(&fixture("workspace-deps.txt"), &["--by", "package"]));
    assert!(
        text.contains("│ Status │ Elapsed │ Package    │ Targets │ Pass │ Fail │ Skip │"),
        "{text}"
    );
    assert!(
        text.contains("│ FAIL   │   0.53s │ alpha-core │       4 │    4 │    1 │    0 │"),
        "{text}"
    );
    assert!(text.contains("9 passed, 1 failed, 0 skipped in 1.20s"));
}

#[test]
fn sort_by_elapsed_puts_the_slowest_first() {
    let order = |args: &[&str]| {
        let text = stdout(&run(&fixture("workspace-deps.txt"), args));
        let packages = ["alpha-core", "beta", "gamma", "delta"];
        let mut found: Vec<(usize, &str)> = packages
            .iter()
            .filter_map(|p| text.find(&format!("│ {p} ")).map(|i| (i, *p)))
            .collect();
        found.sort();
        found.into_iter().map(|(_, p)| p).collect::<Vec<_>>()
    };
    let by_package = ["--by", "package"];
    assert_eq!(order(&by_package), ["alpha-core", "beta", "delta", "gamma"]);
    let slowest = ["--by", "package", "--sort", "elapsed"];
    assert_eq!(order(&slowest), ["alpha-core", "beta", "gamma", "delta"]);
    let text = stdout(&run(&fixture("workspace-deps.txt"), &["--sort", "elapsed"]));
    let first_row = text
        .lines()
        .find(|l| l.starts_with("│ PASS") || l.starts_with("│ FAIL"));
    assert_eq!(
        first_row,
        Some("│ PASS   │   0.50s │ beta       │ test cli  │    1 │    0 │    0 │")
    );
}

#[test]
fn package_rows_in_markdown() {
    let text = stdout(&run(
        &fixture("workspace.txt"),
        &["--by", "package", "--format", "markdown"],
    ));
    assert!(text.contains("| Status | Elapsed | Package | Targets | Pass | Fail | Skip |"));
    assert!(
        text.contains("| --- | ---: | --- | ---: | ---: | ---: | ---: |"),
        "{text}"
    );
    assert!(
        text.contains("| FAIL | 0.00s | alpha-core | 1 | 2 | 1 | 0 |"),
        "{text}"
    );
}

#[test]
fn slow_shows_the_slowest_passed_tests_of_each_package() {
    let text = stdout(&run(&fixture("workspace.txt"), &["--slow", "1"]));
    let slow = "│ Elapsed │ Package    │ Target │ Test    │\n\
        ├─────────┼────────────┼────────┼─────────┤\n\
        │   0.00s │ alpha-core │ lib    │ t::fine │\n\
        │   0.00s │ beta       │ bin    │ t::fine │\n\
        └─────────┴────────────┴────────┴─────────┘\n\n┌";
    assert!(text.contains(slow), "{text}");
    assert!(text.find("│ Test ") < text.find("│ Status "), "{text}");
}

#[test]
fn slow_sorts_tests_by_time() {
    let text = stdout(&run(&fixture("single.txt"), &["--slow", "2"]));
    let slow = text.find("│ demo    │ test api │ slow ");
    let doc = text.find("│ demo    │ doc      │ src/lib.rs - add (line 1) │");
    assert!(slow.is_some() && doc.is_some() && slow < doc, "{text}");
    assert!(!text.contains("│ tests::ok"), "{text}");
}

#[test]
fn slow_without_test_times_has_a_hint() {
    let text = stdout(&run(&fixture("workspace-deps.txt"), &["--slow", "3"]));
    assert!(!text.contains("│ Test "), "{text}");
    assert!(text.contains("\nHint: test times need libtest's --report-time option."));
    let text = stdout(&run(&fixture("workspace-deps.txt"), &[]));
    assert!(!text.contains("--report-time"), "{text}");
}

#[test]
fn slow_says_how_many_tests_it_hides() {
    let text = stdout(&run(&fixture("workspace.txt"), &["--slow", "1"]));
    let note = "Slowest 1 passed test of each package (2 of 3 shown):\n┌";
    assert!(text.contains(note), "{text}");
    let args = ["--slow", "2", "--format", "markdown"];
    let text = stdout(&run(&fixture("single.txt"), &args));
    let note = "Slowest 2 passed tests of each package (2 of 4 shown):\n\n| Elapsed |";
    assert!(text.contains(note), "{text}");
    let text = stdout(&run(&fixture("workspace.txt"), &["--slow", "5"]));
    assert!(text.contains("│ Test "), "{text}");
    assert!(!text.contains("Slowest"), "{text}");
}

#[test]
fn progress_lines_have_guessed_package_names() {
    let text = stdout(&run(&fixture("workspace-deps.txt"), &["--progress"]));
    assert!(text.contains("\nPASS   alpha_core lib  0.01s\n"), "{text}");
    assert!(text.contains("\nPASS   delta bin delta  0.03s\n"), "{text}");
}

#[test]
fn totals_show_build_time_but_no_total_for_a_file() {
    let path = format!(
        "{}/tests/testdata/workspace.txt",
        env!("CARGO_MANIFEST_DIR")
    );
    let output = Command::new(env!("CARGO_BIN_EXE_cargo-tparse"))
        .stdin(std::fs::File::open(path).unwrap())
        .output()
        .unwrap();
    let text = stdout(&output);
    assert!(
        text.contains("\n3 passed, 1 failed, 0 skipped in 0.00s (build 0.00s)\n"),
        "{text}"
    );
}

#[test]
fn totals_show_total_time_for_a_live_pipe() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_cargo-tparse"))
        .arg("--progress")
        .env_remove("CLICOLOR_FORCE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(fixture("workspace.txt").as_bytes())
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut text = String::new();
    out.read_line(&mut text).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    drop(stdin);
    out.read_to_string(&mut text).unwrap();
    assert!(child.wait().is_ok());
    let (_, rest) = text.split_once("(build 0.00s, total ").expect(&text);
    let total: f64 = rest.split_once("s)").unwrap().0.parse().unwrap();
    assert!(total >= 0.3, "{text}");
}

#[test]
fn totals_show_no_total_for_saved_output_in_a_pipe() {
    let text = stdout(&run(&fixture("single.txt"), &[]));
    assert!(text.contains(" in 0.31s (build 0.00s)\n"), "{text}");
}

#[test]
fn libtest_json_report() {
    let output = run(&fixture("libtest-json.txt"), &[]);
    assert_eq!(output.status.code(), Some(1));
    let text = stdout(&output);
    assert!(
        text.contains("FAIL  fails  mixed-demo test mimic\n\n    expected 1, got 2\n"),
        "{text}"
    );
    assert!(
        text.contains("rerun: cargo test --test mimic -- panics --exact"),
        "{text}"
    );
    assert!(
        text.contains("\n4 passed, 3 failed, 2 skipped in 0.20s"),
        "{text}"
    );
}

#[test]
fn libtest_json_pass_exits_zero_and_needs_no_report_time() {
    let input = concat!(
        "     Running tests/mimic.rs (target/debug/build/demo/1/out/mimic-1)\n",
        r#"{"event":"discover_start","elapsed_s":"0.001"}"#,
        "\n",
        r#"{"event":"discover_case","name":"a","elapsed_s":"0.002"}"#,
        "\n",
        r#"{"event":"discover_complete","elapsed_s":"0.003"}"#,
        "\n",
        r#"{"event":"run_start","elapsed_s":"0.004"}"#,
        "\n",
        r#"{"event":"case_start","name":"a","elapsed_s":"0.005"}"#,
        "\n",
        r#"{"event":"case_complete","name":"a","elapsed_s":"0.255"}"#,
        "\n",
        r#"{"event":"run_complete","elapsed_s":"0.260"}"#,
        "\n",
    );
    let output = run(input, &["--slow", "1"]);
    assert_eq!(output.status.code(), Some(0));
    let text = stdout(&output);
    assert!(
        text.contains("│   0.25s │ demo    │ test mimic │ a    │"),
        "{text}"
    );
    assert!(
        text.contains("1 passed, 0 failed, 0 skipped in 0.26s"),
        "{text}"
    );
    assert!(!text.contains("--report-time"), "{text}");
}

#[test]
fn libtest_json_fail_fast_report() {
    let text = stdout(&run(&fixture("libtest-json-fail-fast.txt"), &[]));
    assert!(
        text.contains("No result. The harness ended the run before this test finished."),
        "{text}"
    );
    assert!(text.contains("    1 of 6 tests did not run.\n"), "{text}");
    assert!(
        text.contains("1 passed, 3 failed, 1 skipped, 1 did not run in"),
        "{text}"
    );
}

#[test]
fn crash_shows_tests_that_did_not_run() {
    let input = concat!(
        "     Running unittests src/lib.rs (target/debug/build/demo/1/out/demo-1)\n",
        r#"{ "type": "suite", "event": "started", "test_count": 5 }"#,
        "\n",
        r#"{ "type": "test", "event": "started", "name": "a" }"#,
        "\n",
        r#"{ "type": "test", "event": "started", "name": "b" }"#,
        "\n",
        r#"{ "type": "test", "event": "ok", "name": "a" }"#,
        "\n",
        "error: test failed, to rerun pass `-p demo --lib`\n",
        "\n",
        "Caused by:\n",
        "  process didn't exit successfully: `demo-1` (signal: 6, SIGABRT: process abort signal)\n",
    );
    let text = stdout(&run(input, &[]));
    assert!(text.contains("    3 of 5 tests did not run.\n"), "{text}");
    assert!(
        text.contains("1 passed, 1 failed, 0 skipped, 3 did not run in"),
        "{text}"
    );
}

#[test]
fn hint_for_a_harness_that_rejects_an_argument() {
    let input = concat!(
        "     Running tests/mimic.rs (target/debug/build/demo/1/out/mimic-1)\n",
        "unexpected argument, found `--report-time`\n",
        "error: test failed, to rerun pass `-p demo --test mimic`\n",
    );
    let text = stdout(&run(input, &[]));
    assert!(
        text.contains("Hint: a test harness rejected an argument."),
        "{text}"
    );
}

#[test]
fn binary_with_no_test_events_is_not_dropped_or_aborted() {
    let input = concat!(
        "     Running tests/custom.rs (target/debug/build/demo/1/out/custom-1)\n",
        "custom harness: 3 checks passed\n",
        "     Running unittests src/lib.rs (target/debug/build/demo/1/out/demo-1)\n",
        r#"{ "type": "suite", "event": "started", "test_count": 1 }"#,
        "\n",
        r#"{ "type": "test", "event": "ok", "name": "t" }"#,
        "\n",
        r#"{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }"#,
        "\n",
    );
    let output = run(input, &[]);
    assert_eq!(output.status.code(), Some(0));
    let text = stdout(&output);
    assert!(!text.contains("ABORT"), "{text}");
    assert!(
        text.contains("Hint: a test binary wrote no test events"),
        "{text}"
    );
}

#[test]
fn hint_for_libtest_mimic_and_report_time() {
    let output = run(&fixture("libtest-mimic-report-time.txt"), &[]);
    assert_eq!(output.status.code(), Some(1));
    let text = stdout(&output);
    assert!(
        text.contains("ABORT  yaml-rust2 test yaml-test-suite"),
        "{text}"
    );
    assert!(
        text.contains("rerun: cargo test --test yaml-test-suite\n"),
        "{text}"
    );
    assert!(
        text.contains("Hint: a test harness rejected an argument."),
        "{text}"
    );
    assert!(
        text.contains("175 passed, 0 failed, 0 skipped in"),
        "{text}"
    );
}

#[test]
fn no_rejected_argument_hint_for_test_output() {
    let input = concat!(
        "     Running unittests src/lib.rs (target/debug/build/demo/1/out/demo-1)\n",
        r#"{ "type": "suite", "event": "started", "test_count": 1 }"#,
        "\n",
        r#"{ "type": "test", "event": "started", "name": "t" }"#,
        "\n",
        "error: unexpected argument '--x' found\n",
        r#"{ "type": "test", "event": "ok", "name": "t" }"#,
        "\n",
        r#"{ "type": "suite", "event": "ok", "passed": 1, "failed": 0 }"#,
        "\n",
    );
    let text = stdout(&run(input, &[]));
    assert!(!text.contains("rejected an argument"), "{text}");
}
