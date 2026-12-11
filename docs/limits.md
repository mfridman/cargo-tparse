# Limits

- With `--nocapture`, libtest does not capture test output, so it shows under "More from <target>" instead of under each test.
- `cargo test -q` hides cargo's `Running` lines, so passing targets show as `#1`, `#2`, and doc tests from more than one package can share a row.
- A doc test rerun command uses one word of the test name, because rustdoc splits its filter on whitespace. If no word is unique, it can run a few more doc tests.
- When a rerun command gets a target name from a crate name with `_`, it leaves out `--bin` or `--test`, because the real name can have `-`. The command then runs the test name in all targets of the package.

## Custom test harnesses (libtest2)

Test binaries with `harness = false` that use [libtest2](https://github.com/assert-rs/libtest2) write the experimental JSON format of [RFC 3558](https://rust-lang.github.io/rfcs/3558-libtest-json.html) (crate `libtest-json` 0.0.2). `cargo tparse` reads it next to libtest's format, in the same run. The format can change before it is stable.

- libtest2 does not accept `--report-time`, and cargo gives the same test arguments to all test binaries. In a workspace with libtest2 harnesses, leave out `--report-time`: libtest2 always reports test times, but libtest then reports none, so `--slow` shows only libtest2 tests.
- [libtest-mimic](https://github.com/LukasKalbertodt/libtest-mimic) harnesses write libtest's format, so `cargo tparse` reads them like libtest. They do not accept `--report-time` either, and they report no test times.
- libtest2 does not capture test output, so it shows under "More from <target>".
- A custom harness that writes neither format has no rows, and a hint says so. If cargo says that it failed, it shows as `ABORT` with its output. The last test binary of a run shows as `ABORT` too, because `cargo tparse` cannot tell that it ended.

## Package names on older cargo

Older cargo (for example 1.95) puts test binaries in `target/debug/deps`, and their paths have no package name. Then `cargo tparse` guesses the name:

- It uses the crate name of the package's lib or `src/main.rs` bin, which has `_` where the package name has `-`.
- A package with neither (only `src/bin/*.rs`, or `[lib] test = false`) can show under the package before it.
- When cargo's rerun hint for a failed target names the package, all targets of that package use the name. A `--progress` line printed before the hint keeps the guessed name.
- A guessed name is never used in `-p` of a rerun command.
