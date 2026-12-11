# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

- Show the hint for a rejected argument for libtest-mimic harnesses too. They reject `--report-time` with another message than libtest2

## [v0.3.0] - 2026-12-11

- Read the experimental libtest-json format of RFC 3558 that libtest2 harnesses (`harness = false`) write, next to libtest's format. Before, such a target was dropped or showed as `ABORT`, and `cargo tparse` exited 1 for a run that passed
- Show how many tests did not run when a test binary stops early, for example `80 of 83 tests did not run.` in the failure, and `80 did not run` on the totals line
- Add a hint when a test harness rejects an argument, for example a libtest2 harness and `--report-time`
- Raise the minimum supported Rust version (`rust-version`) from 1.85 to 1.88
- Name a lib or bin at a custom path, for example ripgrep's `crates/core/main.rs` now shows as `bin rg`, not as the path
- Fix the rerun command of a doc test. Rustdoc splits the filter on whitespace and runs every test that matches any word, so the full name, for example `src/lib.rs - add (line 1)`, reran every doc test in the file. The filter is now the one word of the name that matches the fewest doc tests, for example `add`
- Do not print `--bin` or `--test` with a crate name that has `_` in a rerun command. The target name can have `-` there, and cargo does not accept the crate name

## [v0.2.0] - 2026-11-27

- Add `--by package` to show one row for each package, with the number of test targets in each (#2)
- Add `--sort elapsed` to show the slowest rows first (#2)
- Show package names when cargo puts test binaries in `target/debug/deps` (older cargo, for example 1.95). Before, the Package column showed `-`. The name is a guess from the crate name of the package's lib or `src/main.rs` bin, or comes from cargo's rerun hint (#2)
- Do not use a guessed package name in `-p` of a rerun command, because a crate name such as `foo_bar` does not match the package `foo-bar` (#2)
- Add `--slow N` to show the N slowest passed tests of each package. Test times need libtest's `--report-time` option (#3)
- Start each hint after the totals line with "Hint:", so it does not look like part of the results
- Show the build time from cargo's `Finished` line on the totals line, and the total time of a live run, for example `in 12.27s (build 28.40s, total 53.00s)`. The test time counts only libtest's time in each test binary (#4)
- `--progress` now also prints cargo's build status lines (`Compiling`, `Finished`, and others), so a long build no longer looks stuck. Progress lines also show guessed package names

## [v0.1.0] - 2026-11-20

- Initial release

[Unreleased]: https://github.com/mfridman/cargo-tparse/compare/v0.3.0...HEAD
[v0.3.0]: https://github.com/mfridman/cargo-tparse/compare/v0.2.0...v0.3.0
[v0.2.0]: https://github.com/mfridman/cargo-tparse/compare/v0.1.0...v0.2.0
[v0.1.0]: https://github.com/mfridman/cargo-tparse/releases/tag/v0.1.0
