# AGENTS.md

cargo-tparse is a Rust CLI (`cargo tparse`) that reads `cargo test` JSON output from stdin and prints failures with rerun commands, tables of targets or packages, and the slowest tests. It is the Rust version of [tparse](https://github.com/mfridman/tparse) for Go.

## Comments

Do not write comments. No inline `//` comments, and no `///` doc comments on functions, types, fields, variables, or tests. Names and tests carry the meaning.

The only comments are module-level `//!` docs at the top of a module file (the Rust equivalent of Go's `doc.go`). Use them to describe what the module does, the input it reads, and the rules that a reader must know to change it safely. When code needs an explanation, put it in the module doc or make the code clearer.

Exception: `///` on the clap `Args` fields in `src/main.rs`. clap turns them into `--help` text, so they are user-facing output, not comments.

## Layout

- `src/main.rs`: CLI arguments, the input loop, and `--progress` output.
- `src/parse.rs`: the parser for libtest's nightly JSON (`{ "type": "test", ... }`) mixed with cargo's stderr lines (`Running`, `Doc-tests`, rerun hints, `Finished`).
- `src/parse/libtest_json.rs`: the parser for the experimental RFC 3558 format (crate `libtest-json`) that libtest2 harnesses write. Each target has one format.
- `src/package.rs`: package names for targets that cargo does not name (older cargo), and package rows.
- `src/render.rs`: failures, tables (box and Markdown), the totals line, and hints.
- `src/ansi.rs`: removes terminal escape sequences.
- `tests/cli.rs`: end-to-end tests that run the binary on input. `tests/testdata/`: real cargo output used as fixtures.
- `tests/canary.rs` and `canary/`: ignored tests that a weekly workflow runs to detect changes in libtest's JSON format.
- `docs/`: user docs (examples, times, limits). `CHANGELOG.md`: add user-facing changes under `## [Unreleased]`.

## Commands

```
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo +1.88 check --locked
cargo +nightly test --test canary -- --ignored nightly_format
cargo +stable test --test canary -- --ignored stable_has_no_json
```

CI runs fmt, clippy, tests, the MSRV check (`rust-version` 1.88), and `cargo tparse` on its own tests. If a canary fails because of an intended change in the output, run it again with `CANARY_UPDATE=1` and review the diff.

## Correctness

Correctness comes first. The input is a stream in which test output can look like cargo lines or JSON events, so the parser decides by state: an event that does not fit the state of the run is test output.

- Make fixtures from real `cargo test` output, not from hand-written JSON, when the case can be produced. Remove absolute paths.
- A rerun command must select the failed test when you run it. Check new forms of rerun commands against a real project.
- Compare the output before and after a refactor. The output for existing fixtures must not change unless the change is intended.
- The libtest JSON formats are unstable. Follow the current nightly libtest and the latest `libtest-json` release, and record what changed in `docs/limits.md` and the changelog.
