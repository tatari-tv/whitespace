# Implementation Notes: Make whitespace skip what git ignores

Planning doc: `docs/plan/2026-12-19-gitignore-aware-walk.md`

## Phase 1: Swap the walker and add back tracked files
### Design decisions
- One per-path filter for both sources: `src/walker.rs:FileWalker::consider` holds the directory skip, symlink skip, missing-path skip and `should_process_file`. The walk loop and the tracked add-back both call it, so the add-back cannot drift from the walk's filters.
- Missing tracked paths are skipped, not counted: `FileWalker::consider`. `git ls-files -c` lists a tracked file deleted from the work tree. Today's walk never sees such a file; counting it as a metadata error would make `--check` newly fail on a clean scan.
- The add-back runs only when the root is a directory: `collect_files_counted`. A file root is yielded at depth 0 regardless, and `git -C <file>` fails, which would count a bogus walk error.
- Work-tree detection canonicalizes the root first: `src/walker.rs:tracked_ignored`. `Path::ancestors` of a relative root like `.` never reaches the repo's `.git`. A canonicalize failure is an `Err`, so it counts as a walk error (fail closed).
- Dedupe compares `root.join(<git path>)` against the walk's paths: `collect_files_counted`. Both start from the same (possibly `./-`-rewritten) root, so the same file gives the same path.
- Non-recursive keeps git paths with exactly one component: `collect_files_counted`. Same as "no `/`" for `ls-files` output.
- `git ls-files -z` output decoded with `OsStrExt::from_bytes` on unix: `src/walker.rs:path_from_bytes`. Non-UTF-8 names survive. Non-unix builds error on a non-UTF-8 name rather than mangle it.
- The `-` test changes the process working directory under a `static CWD_LOCK` mutex and restores it: `walker::tests::dash_root_is_a_path_not_stdin`. A root of exactly `-` is relative to the cwd by definition, so the test cannot avoid it. No other lib test depends on the cwd.
- Test git calls pass `-c user.name`, `-c user.email`, `-c init.defaultBranch`, `-c commit.gpgsign=false` and set `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_SYSTEM=/dev/null`: `walker::tests::git`. Fixtures never read the developer's git setup.
- Two `RuntimeConfig` tests added for the new public field: `test_runtime_config_gitignore_on_by_default`, `test_runtime_config_no_gitignore_turns_it_off` (`src/config.rs`).
- `run` logs `Gitignore: <bool>` next to the other runtime settings: `src/lib.rs:run`.
- Quick bite checks run during the phase, not committed: `parents(false)` fails `subdir_root_honors_repo_gitignore`; `hidden(true)` fails `tracked_dotfile_still_found` plus four others. The full per-guard bite list is Phase 2's.

### Deviations
- `malformed_child_gitignore_counts_an_error` uses `[z-a]`, not the doc's `a[` example. `ignore`'s gitignore builder sets `allow_unclosed_class(true)` by default, matching git, so `a[` parses and no error comes back (observed: the test saw 0 errors). A reversed range is a `globset` `InvalidRange` error: same guard, with a glob that fails.

### Tradeoffs
- `std::process::Command` and `Path::canonicalize` called directly in `tracked_ignored` vs routing them through the `FileSystem` port: the doc's API makes `tracked_ignored(root)` a free function, and the port has no process or canonicalize seam. Adding one for a single call is more surface than it buys.
- `HashSet<PathBuf>` built once from the walk results vs a linear search of `files` per git path: the set reads as the intent and stays cheap on large trees.

### Open questions
- None.

## Phase 2: End-to-end tests, bite checks, CI
### Design decisions
- Eight e2e tests in `tests/gitignore.rs`: every `Command` runs with `HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME` pointed at an empty temp dir and `GIT_CONFIG_GLOBAL`/`GIT_CONFIG_SYSTEM` at `/dev/null`; fixture `git` calls carry `-c user.name -c user.email`. `non_git_dir_check_exits_one` asserts no `.git` ancestor first.
- `.otto.yml` lint is now `whitespace -r --check`; `ci.yml` pins `whitespace-version: "v0.2.0"` and its comment no longer claims the default is used. `docs/architecture.md` File Walker section names the `ignore` crate, the default, `--no-gitignore`, the tracked add-back, fail-closed; the diagram label `(walkdir)` became `(ignore)`.

### Deviations
- Orchestrator item: Phase 1's unit test `dash_root_is_a_path_not_stdin` (it called `std::env::set_current_dir`, process-global) and its `CWD_LOCK` mutex were deleted from `src/walker.rs`. The e2e test of the same name in `tests/gitignore.rs` uses `Command::current_dir(<tempdir>)`, argument `-`, a dir named `-` holding `dirty.txt`; asserts exit 1 and `dirty.txt` named in output. `tests/gitignore.rs` therefore holds eight tests, so the doc's "all seven tests" criterion is eight.
- Two bite checks did not bite as the doc specified, so the break or the test was adjusted:
  - Root check removed: `excluded_root_yields_nothing` still passed, because every file under an excluded root is also pruned by `filter_entry`/`consider` via the ancestor match, so the root check changes the result only when the root cannot be opened. Strengthened the test (`src/walker.rs`) with a missing path under the excluded root, asserting zero errors; it now fails without the guard.
  - "`entry.error()` read moved after the directory skip": the directory skip lives inside `consider`, which has no early return affecting the error read, so literally moving the read after `consider` is a no-op. The break used was the doc's intent: skip directory entries (`if self.fs.is_dir(entry.path()) { continue; }`) before the error read.

### Tradeoffs
- Strengthening `excluded_root_yields_nothing` vs dropping the root check as redundant: kept the check, since a missing or unreadable excluded root would otherwise report a spurious walk error.

### Bite checks
Each break applied, tests run, file reverted. Commands are `cargo test <args>`.

| Guard broken | Break | Command | Result |
|---|---|---|---|
| git rules off in default path | `.git_ignore/.git_exclude/.git_global/.parents` set `false` | `cargo test --lib gitignored_dir_is_skipped` | FAILED |
| same | same | `cargo test --test gitignore ignored_dirty_file_check_exits_zero` | FAILED |
| add-back removed | `if self.gitignore && ...is_dir(&root)` -> `if false && ...` | `cargo test --lib tracked_ignored_file_is_still_found` | FAILED |
| same | same | `cargo test --test gitignore tracked_ignored_dirty_file_check_exits_one` | FAILED |
| root check removed | `if is_excluded_path(.., root) {` -> `if false {` | `cargo test --lib excluded_root_yields_nothing` | FAILED (after strengthening; passed before) |
| `-` rewrite removed | `PathBuf::from("./-")` -> `PathBuf::from("-")` | `cargo test --test gitignore dash_root_is_a_path_not_stdin` | FAILED (exit 0, not 1: stdin read) |
| error read after dir skip | directory `continue` before `entry.error()` | `cargo test --lib malformed_child_gitignore_counts_an_error` | FAILED (passed with the literal move after `consider`) |
| `--no-gitignore` wiring dropped | `.with_gitignore(runtime_config.gitignore)` removed in `process_directory` | `cargo test --test gitignore no_gitignore_flag_check_exits_one` | FAILED |

### Open questions
- None. Hosted CI lints with v0.2.0, which is the pre-gitignore walk; expected and benign.

## Phase 3: Read-only differential across the lint repos
### Design decisions
- Method as the doc specifies: `-r -n` dry runs, three per repo (old v0.2.0, new, new `--no-gitignore`), each with a fresh scratch `XDG_DATA_HOME` and `RUST_LOG=debug`, paths from `Adding file for processing: ` log lines, sorted unique, made repo-relative. Oracle: old minus `git check-ignore -z --stdin` (no `--no-index`). Submodule paths (gitlinks, mode 160000) were to be removed from the check input and listed; there were none in any repo. All generated files lived in the session scratchpad; nothing was written to any repo or to `docs/`.
- `git status --porcelain` was snapshotted before and after each repo's runs: identical for all 124.

### Deviations
- None. The stale worktree `scottidler/.wt-dotfiles-user-unit-failure-visibility` was dropped as the doc says (125 -> 124).

### Tradeoffs
- Wall times are one cold-ish run each, serial, not averaged; they bound cost, they are not a benchmark.

### Results
- 124 repos: new == expected on 124, off == old on 124, mismatches 0. 52 repos have at least one ignored path removed; 72 are unchanged.
- Totals: old 30162 paths, new 13325. Submodule paths: none.
- `scottidler/rkvr`: old 156, new 21, expected 21, off 156 (ignored 135), as the doc predicted.
- Wall time (sum over 124 repos): old 4882 ms, new 2563 ms; slowest single repo old 981 ms, new 154 ms. The new walk is faster since it prunes ignored trees (`target/`, `mutants.out/`) instead of walking them; the `git ls-files -c -i` add-back did not show as a cost.
- Acceptance: `target/release/whitespace -r --check` on `scottidler/rkvr` exits 0; on `scottidler/multi-account-github-mcp` exits 0; `--help | rg -c -- '--no-gitignore'` prints 1; `cargo test --test gitignore` passes all 8 (the doc says seven; see Phase 2).

| repo | old | new | expected | new-off | old ms | new ms | new==expected | off==old |
|---|---|---|---|---|---|---|---|---|
| neuraphage/engram | 47 | 46 | 46 | 47 | 11 | 12 | OK | OK |
| neuraphage/neuraphage | 95 | 94 | 94 | 95 | 18 | 19 | OK | OK |
| otto-rs/otto | 1086 | 350 | 350 | 1086 | 180 | 55 | OK | OK |
| personal-ai-system/pais | 155 | 154 | 154 | 155 | 31 | 32 | OK | OK |
| scottidler/aka | 81 | 81 | 81 | 81 | 16 | 17 | OK | OK |
| scottidler/aws-tools | 24 | 23 | 23 | 24 | 8 | 9 | OK | OK |
| scottidler/cidr | 12 | 12 | 12 | 12 | 7 | 7 | OK | OK |
| scottidler/clapr | 18 | 18 | 18 | 18 | 7 | 9 | OK | OK |
| scottidler/claude | 815 | 373 | 373 | 815 | 183 | 79 | OK | OK |
| scottidler/cli-workspace | 14 | 14 | 14 | 14 | 7 | 8 | OK | OK |
| scottidler/cxn | 27 | 26 | 26 | 27 | 8 | 10 | OK | OK |
| scottidler/dashify | 13 | 13 | 13 | 13 | 7 | 7 | OK | OK |
| scottidler/deppy | 13 | 13 | 13 | 13 | 8 | 8 | OK | OK |
| scottidler/dotfiles | 175 | 175 | 175 | 175 | 34 | 35 | OK | OK |
| scottidler/e-means | 206 | 42 | 42 | 206 | 54 | 16 | OK | OK |
| scottidler/eratosthenes | 96 | 87 | 87 | 96 | 17 | 18 | OK | OK |
| scottidler/expand-tilde | 9 | 9 | 9 | 9 | 6 | 7 | OK | OK |
| scottidler/forge | 51 | 50 | 50 | 51 | 12 | 13 | OK | OK |
| scottidler/git-tools | 92 | 92 | 92 | 92 | 18 | 20 | OK | OK |
| scottidler/gx | 172 | 171 | 171 | 172 | 30 | 31 | OK | OK |
| scottidler/imap-filter | 12 | 12 | 12 | 12 | 6 | 7 | OK | OK |
| scottidler/imap-filter-rs | 15 | 15 | 15 | 15 | 7 | 7 | OK | OK |
| scottidler/imap-filter-rs-build-version | 14 | 14 | 14 | 14 | 7 | 7 | OK | OK |
| scottidler/imap-filter-rs-v2 | 53 | 53 | 53 | 53 | 13 | 13 | OK | OK |
| scottidler/imap-filter-rs-v2-build-version | 52 | 52 | 52 | 52 | 13 | 14 | OK | OK |
| scottidler/kat | 95 | 95 | 95 | 95 | 21 | 23 | OK | OK |
| scottidler/keyby | 14 | 13 | 13 | 14 | 7 | 8 | OK | OK |
| scottidler/keyby-rs | 13 | 13 | 13 | 13 | 6 | 8 | OK | OK |
| scottidler/Kondo | 18 | 17 | 17 | 18 | 7 | 8 | OK | OK |
| scottidler/Kondo-clean | 17 | 17 | 17 | 17 | 7 | 8 | OK | OK |
| scottidler/layer-config | 16 | 16 | 16 | 16 | 7 | 8 | OK | OK |
| scottidler/lint-unused | 28 | 28 | 28 | 28 | 9 | 10 | OK | OK |
| scottidler/lokr | 266 | 203 | 203 | 266 | 53 | 39 | OK | OK |
| scottidler/lotsa-plots | 92 | 85 | 85 | 92 | 18 | 18 | OK | OK |
| scottidler/manifest | 32 | 32 | 32 | 32 | 9 | 10 | OK | OK |
| scottidler/mermaid-rs | 114 | 95 | 95 | 114 | 21 | 19 | OK | OK |
| scottidler/multi-account-github-mcp | 75 | 38 | 38 | 75 | 18 | 11 | OK | OK |
| scottidler/namify | 12 | 12 | 12 | 12 | 7 | 7 | OK | OK |
| scottidler/nerf | 12 | 12 | 12 | 12 | 6 | 7 | OK | OK |
| scottidler/obsidian-bookmark | 16 | 16 | 16 | 16 | 7 | 7 | OK | OK |
| scottidler/obsidian-link | 13 | 13 | 13 | 13 | 6 | 7 | OK | OK |
| scottidler/otto-old | 27 | 27 | 27 | 27 | 8 | 9 | OK | OK |
| scottidler/paii | 95 | 95 | 95 | 95 | 18 | 20 | OK | OK |
| scottidler/paii-build-version | 94 | 94 | 94 | 94 | 17 | 18 | OK | OK |
| scottidler/pyr | 36 | 36 | 36 | 36 | 9 | 10 | OK | OK |
| scottidler/pyze | 10 | 10 | 10 | 10 | 5 | 6 | OK | OK |
| scottidler/qai | 26 | 26 | 26 | 26 | 7 | 8 | OK | OK |
| scottidler/readtime | 21 | 21 | 21 | 21 | 7 | 8 | OK | OK |
| scottidler/repo | 13 | 13 | 13 | 13 | 6 | 7 | OK | OK |
| scottidler/requote | 17 | 17 | 17 | 17 | 6 | 7 | OK | OK |
| scottidler/riki | 240 | 240 | 240 | 240 | 35 | 36 | OK | OK |
| scottidler/riki-theme | 233 | 233 | 233 | 233 | 34 | 36 | OK | OK |
| scottidler/rkvr | 156 | 21 | 21 | 156 | 35 | 9 | OK | OK |
| scottidler/rust-version | 14 | 14 | 14 | 14 | 6 | 7 | OK | OK |
| scottidler/scaffold | 26 | 25 | 25 | 26 | 7 | 9 | OK | OK |
| scottidler/scan | 134 | 133 | 133 | 134 | 23 | 23 | OK | OK |
| scottidler/scrabbler | 12 | 12 | 12 | 12 | 6 | 7 | OK | OK |
| scottidler/second-brain | 1037 | 1027 | 1027 | 1037 | 146 | 154 | OK | OK |
| scottidler/signal-rs | 60 | 59 | 59 | 60 | 13 | 13 | OK | OK |
| scottidler/sitr | 94 | 93 | 93 | 94 | 18 | 18 | OK | OK |
| scottidler/slack-dashboard | 89 | 88 | 88 | 89 | 16 | 17 | OK | OK |
| scottidler/spanish-verbs | 1594 | 1594 | 1594 | 1594 | 138 | 147 | OK | OK |
| scottidler/ssl | 12 | 12 | 12 | 12 | 6 | 7 | OK | OK |
| scottidler/stow | 10 | 10 | 10 | 10 | 6 | 7 | OK | OK |
| scottidler/tab-switcher | 51 | 50 | 50 | 51 | 10 | 11 | OK | OK |
| scottidler/taskstore | 61 | 60 | 60 | 61 | 12 | 14 | OK | OK |
| scottidler/tiler | 29 | 29 | 29 | 29 | 8 | 10 | OK | OK |
| scottidler/tmp | 16 | 16 | 16 | 16 | 6 | 8 | OK | OK |
| scottidler/viewport | 25 | 24 | 24 | 25 | 7 | 8 | OK | OK |
| scottidler/whitespace | 23 | 23 | 23 | 23 | 8 | 9 | OK | OK |
| scottidler/workweek | 12 | 12 | 12 | 12 | 6 | 7 | OK | OK |
| scottidler/xray | 26 | 25 | 25 | 26 | 8 | 10 | OK | OK |
| scottidler/yl | 81 | 81 | 81 | 81 | 18 | 20 | OK | OK |
| scottidler/ytx | 21 | 20 | 20 | 21 | 8 | 9 | OK | OK |
| tatari-tv/atlassian-cli | 187 | 187 | 187 | 187 | 33 | 34 | OK | OK |
| tatari-tv/auth-client-rs | 11 | 11 | 11 | 11 | 7 | 8 | OK | OK |
| tatari-tv/build-version-rs | 20 | 20 | 20 | 20 | 7 | 9 | OK | OK |
| tatari-tv/bump | 74 | 73 | 73 | 74 | 14 | 16 | OK | OK |
| tatari-tv/chirp | 123 | 122 | 122 | 123 | 21 | 22 | OK | OK |
| tatari-tv/claude-pricing | 35 | 35 | 35 | 35 | 9 | 10 | OK | OK |
| tatari-tv/clyde | 1156 | 532 | 532 | 1156 | 199 | 79 | OK | OK |
| tatari-tv/clyde-ft | 272 | 272 | 272 | 272 | 39 | 42 | OK | OK |
| tatari-tv/clyde-mutants | 500 | 500 | 500 | 500 | 68 | 75 | OK | OK |
| tatari-tv/clyde-release | 500 | 500 | 500 | 500 | 69 | 73 | OK | OK |
| tatari-tv/drata-cli | 440 | 439 | 439 | 440 | 65 | 68 | OK | OK |
| tatari-tv/github-setup-rs | 40 | 39 | 39 | 40 | 10 | 10 | OK | OK |
| tatari-tv/lackey | 7227 | 227 | 227 | 7227 | 981 | 34 | OK | OK |
| tatari-tv/marquee | 771 | 565 | 565 | 771 | 112 | 82 | OK | OK |
| tatari-tv/mcp-io-rs | 40 | 39 | 39 | 40 | 11 | 11 | OK | OK |
| tatari-tv/mcp-io-rs-status | 49 | 39 | 39 | 49 | 11 | 11 | OK | OK |
| tatari-tv/new-lackey | 6606 | 227 | 227 | 6606 | 893 | 33 | OK | OK |
| tatari-tv/okta-auth-py | 383 | 28 | 28 | 383 | 67 | 10 | OK | OK |
| tatari-tv/okta-auth-rs | 28 | 27 | 27 | 28 | 8 | 10 | OK | OK |
| tatari-tv/okta-cli | 176 | 176 | 176 | 176 | 36 | 37 | OK | OK |
| tatari-tv/okta-cli-audience | 173 | 173 | 173 | 173 | 37 | 37 | OK | OK |
| tatari-tv/okta-cli-mcpio | 175 | 175 | 175 | 175 | 35 | 37 | OK | OK |
| tatari-tv/okta-cli-old | 182 | 172 | 172 | 182 | 36 | 36 | OK | OK |
| tatari-tv/okta-verify-rs | 23 | 23 | 23 | 23 | 7 | 8 | OK | OK |
| tatari-tv/pagerduty-cli | 161 | 78 | 78 | 161 | 28 | 15 | OK | OK |
| tatari-tv/peer-match | 40 | 32 | 32 | 40 | 12 | 10 | OK | OK |
| tatari-tv/persona | 217 | 217 | 217 | 217 | 32 | 33 | OK | OK |
| tatari-tv/persona-cli | 71 | 70 | 70 | 71 | 18 | 19 | OK | OK |
| tatari-tv/persona-old | 204 | 204 | 204 | 204 | 30 | 32 | OK | OK |
| tatari-tv/persona-pr15-persona2-spec-split | 214 | 214 | 214 | 214 | 32 | 33 | OK | OK |
| tatari-tv/python-some-package | 25 | 25 | 25 | 25 | 8 | 10 | OK | OK |
| tatari-tv/python-tatari-some-package | 25 | 25 | 25 | 25 | 8 | 9 | OK | OK |
| tatari-tv/ralph-wiggum-loop | 26 | 26 | 26 | 26 | 8 | 10 | OK | OK |
| tatari-tv/readtime | 24 | 24 | 24 | 24 | 8 | 9 | OK | OK |
| tatari-tv/renew | 45 | 44 | 44 | 45 | 13 | 13 | OK | OK |
| tatari-tv/rust | 138 | 138 | 138 | 138 | 40 | 42 | OK | OK |
| tatari-tv/rust-axum-svc | 28 | 28 | 28 | 28 | 8 | 10 | OK | OK |
| tatari-tv/rust-cli | 14 | 14 | 14 | 14 | 7 | 7 | OK | OK |
| tatari-tv/sdv | 46 | 45 | 45 | 46 | 12 | 13 | OK | OK |
| tatari-tv/slack-cli | 206 | 204 | 204 | 206 | 37 | 39 | OK | OK |
| tatari-tv/some-api-service | 33 | 33 | 33 | 33 | 10 | 10 | OK | OK |
| tatari-tv/somerepo | 9 | 9 | 9 | 9 | 6 | 7 | OK | OK |
| tatari-tv/some-testserver | 34 | 34 | 34 | 34 | 9 | 11 | OK | OK |
| tatari-tv/some-webserver | 43 | 38 | 38 | 43 | 10 | 12 | OK | OK |
| tatari-tv/sys1 | 606 | 103 | 103 | 606 | 141 | 23 | OK | OK |
| tatari-tv/tatari-service-lib-rs | 22 | 22 | 22 | 22 | 7 | 9 | OK | OK |
| tatari-tv/tatari-service-lib-rs-build-version | 18 | 18 | 18 | 18 | 7 | 8 | OK | OK |
| tatari-tv/valet | 68 | 67 | 67 | 68 | 15 | 17 | OK | OK |
| tatari-tv/whitespace | 36 | 35 | 35 | 36 | 9 | 11 | OK | OK |
| tatari-tv/.wt-sdv-design-probe-until-rollout | 43 | 43 | 43 | 43 | 12 | 12 | OK | OK |

### Open questions
- None.

## Audit round 2 fixes
Follow-up to Phases 1-2 from the round 2 implementation audit (`~/.cache/review-panel/runs/ebd662db/synthesis.md`, probes in `probes.md` beside it).

### Design decisions
- The shared `consider` filter is split in two: `src/walker.rs:FileWalker::consider_walked` (walk entries) is v0.2.0's chain exactly, directory skip, symlink skip, `should_process_file`, with no `exists()` skip, so a mode-0400 directory's files count as walk errors again. `FileWalker::consider_tracked` (add-back paths) owns the add-back-only rules. Both end in `push_if_eligible`.
- Symlink rule: `consider_tracked` walks the components of the added path below the root and calls `symlink_metadata` on each; a symlink anywhere (intermediate directory or leaf) skips the path. The root itself is not checked: a symlinked root is the caller's explicit target, as in v0.2.0 (probe Q2e still passes).
- Missing rule: in `consider_tracked` only, and only on `io::ErrorKind::NotFound` from that same `symlink_metadata` walk. Any other error is a `warn!` plus one walk error.
- `FileSystem` port gains `symlink_metadata(&Path) -> io::Result<FsMetadata>` and `FsMetadata` gains `is_symlink` (`src/ports/fs.rs`), so the component walk goes through the port and can be faked; `io::Result` keeps the error kind the NotFound rule needs. `MemFs` maps a miss to `NotFound`.
- Nested repos: `collect_files_counted` records each walk entry at depth > 0 that is a directory holding a `.git` dir or file (`symlink_metadata(dir/.git)` succeeds), then runs `tracked_ignored` for each after the root's repo, joining paths to that directory. Same `consider_tracked`, same seen set, same fail-closed error. Detection runs only on a recursive walk: non-recursive keeps paths one component below the root, which no nested repo can produce, so a `git` call there would be pure cost.
- Dedupe twice: `--deduplicate` on the `git ls-files` call, and `seen.insert` in `consider_tracked` (which also dedupes across the root and nested repos).
- `-` root: `walk_root` (`./-`) goes only to `WalkBuilder` and to `git -C`; `caller_spelling` strips the `./` from every walk path before the `filter_entry` prune, the filters, nested-repo detection and the results. Add-back paths join onto the caller's root, so they are already `-/...`.
- Dockerfile installs `git` (`--no-install-recommends`) and runs `git config --system --add safe.directory '*'` in the root-run `RUN`, before the `USER whitespace` switch. Not built here: no image build in this environment, so it is UNVERIFIED until the release pipeline builds it.
- `docs/architecture.md` Rust API block now shows `FileWalker<F: FileSystem>`, `new(config, fs)`, `with_gitignore`, `collect_files(root, recursive)`, `collect_files_counted`, and the free `is_excluded_path` / `tracked_ignored`; the bullets name the nested-repo add-back and the symlink/NotFound rules.

### Deviations
- An extra test beyond the requested set: `walker::tests::unreadable_tracked_ignored_file_counts_an_error` (tracked-ignored file in a mode-0400 dir) pins the add-back's "any other error counts" branch; without it the NotFound-only rule had no test that bites. Also `deleted_tracked_ignored_file_is_skipped_not_counted`, which pins the Phase 1 deviation that had no test.
- Fix 4's test bites only when both dedupe layers are removed: removing either alone keeps `unmerged_tracked_ignored_file_is_listed_once` green (by design, each covers the other). Recorded in the bite table.
- Fix 2's e2e (`unsearchable_dir_check_exits_one`) detects root by trying the metadata read it needs to fail, not by checking the uid: if the read succeeds the test prints its reason and returns. Same for the unit test.

### Tradeoffs
- A `symlink_metadata` port method vs calling `std::fs::symlink_metadata` directly in the walker: the port keeps the walker testable with a fake (the synthesis asked for a fake whose `exists()` is false), at the cost of one trait method.
- Nested-repo add-back during the walk vs disclosing nested repos as a known limit: the fix keeps Goal 2 and Alternative 2's "keeps submodule coverage" true as written; cost is one `git` call per nested repo, and the 124-repo corpus has none.
- A bogus nested `.git` (empty dir, dead worktree pointer) now fails closed as one walk error, the same as a bogus `.git` at the root (P7). Accepted for consistency; not seen in the corpus.

### Bite checks
Each break applied, tests run, file reverted (scratch script, not committed). Commands are `cargo test <args>`.

| Fix | Break | Command | Result |
|---|---|---|---|
| 1 symlink | symlink check on the leaf only (pre-fix behavior) | `--lib tracked_path_through_symlinked_dir_is_skipped` | FAILED |
| 1 symlink | same | `--test gitignore tracked_path_through_symlink_fixer_leaves_outside_file` | FAILED |
| 2 walk | `if !self.fs.exists(path) { return; }` restored in `consider_walked` | `--lib unreadable_walk_entry_counts_an_error_even_when_exists_is_false` | FAILED |
| 2 walk | same | `--test gitignore unsearchable_dir_check_exits_one` | FAILED |
| 2 add-back | `Err(e) if e.kind() == NotFound` -> `Err(_)` | `--lib unreadable_tracked_ignored_file_counts_an_error` | FAILED |
| 3 nested | `bases.extend(nested_repos)` removed | `--lib nested_repo_under_non_git_parent_adds_back_its_tracked_files` | FAILED |
| 3 nested | same | `--lib nested_repo_inside_repo_adds_back_its_tracked_files` | FAILED |
| 4 dedupe | `--deduplicate` and `seen.insert` both removed | `--lib unmerged_tracked_ignored_file_is_listed_once` | FAILED |
| 4 dedupe | `--deduplicate` alone removed | same | passed (seen set covers it) |
| 4 dedupe | `seen.insert` alone removed | same | passed (`--deduplicate` covers it) |
| 5 `-` root | `caller_spelling` returns the path unchanged | `--test gitignore dash_root_is_a_path_not_stdin` | FAILED |
| 5 `-` root | same | `--test gitignore dash_root_exclude_paths_match_caller_spelling` | FAILED |

### Probes, v0.2.0 vs this build
Round 2 probe harness re-run against `target/release/whitespace` (fixtures in scratch, isolated `HOME`/`XDG_*`/git config).

| # | v0.2.0 | before fixes | after fixes |
|---|---|---|---|
| P1 symlinked `gen`, `-r --check .` | rc=0 | rc=1 | rc=0 |
| P1b same, plain `-r .` | (never sees it) | rewrote `../outside/keep.txt` | rc=0, outside bytes still `x \n` |
| P3 non-git parent root | rc=1, `./child/gen/keep.txt` | rc=0 | rc=1, `./child/gen/keep.txt` |
| P3b repo with nested checkout | rc=1, `./inner/gen/keep.txt` | rc=0 | rc=1, `./inner/gen/keep.txt` |
| P4 mode-0400 dir | rc=1, 1 file failed | rc=0 | rc=1, 1 file failed |
| P4b same, `--no-gitignore` | (flag unknown) | rc=0 | rc=1, 1 file failed |
| P5 unmerged path | rc=1, 1 file | rc=1, listed 3x | rc=1, `./gen.txt` once |
| P6 `exclude-paths: ["-/private"]`, root `-` | rc=0 | rc=1 | rc=0; without the config both print `-/private/a.txt` |
| P2, P7, Q2a-f | | | unchanged from round 1 (intended) |

### Differential re-run
Phase 3's method unchanged (same script, new output dir), new = this build: 124 repos, new == expected on 124, off == old on 124, 0 mismatches; `git status --porcelain` identical before and after on all 124. Per-repo old/new/expected/off counts are identical to the Phase 3 table (old 30162, new 13325, 52 repos with paths removed; `scottidler/rkvr` 156 -> 21). Submodule paths: none; no `Nested git repository` log line in any repo, so the nested add-back never fired on this corpus. Wall time sum: old 4930 ms, new 2619 ms.

### Open questions
- The Dockerfile change is unbuilt here; the release pipeline's image build is its first check.

## Orchestrator verification after the round 2 fixes

### Design decisions
- Broken nested `.git` (empty `.git` dir, dead worktree pointer) counts one walk error, same as a broken `.git` at the root. Consistent with the fail-closed rule in Resolved Decisions; the 124-repo differential had none.

### Deviations
- None.

### Tradeoffs
- None.

### Open questions
- None. Dockerfile verified locally on 2026-12-19: binary built inside `rust:1-bookworm` (a host build needs `GLIBC_2.39`; bookworm ships 2.36), image built with `docker buildx build --build-context binaries=<dir>`, then `docker run -v <repo>:/src:ro -w /src <image> -r --check .` exits 0 on `scottidler/rkvr` and on `tatari-tv/pagerduty-cli` (which has tracked-ignored files, so the in-image `git ls-files` add-back ran under `safe.directory '*'` as the non-root `whitespace` user).

## PR review: mutants and CodeRabbit (2026-12-19)

### Design decisions
- Mutation gaps from the first CI run (7 survivors) closed with tests, commit `c3e83c4`. `path_from_bytes` keeps its platform split inside one function: a whole `cfg(not(unix))` function is a mutant no Linux run can kill.
- The add-back lists every tracked file (`src/walker.rs:tracked_files`, `ls-files -c --deduplicate`), superseding the `-c -i --exclude-standard` form recorded in Phase 1. The walk's matchers can disagree with git (repo-local `core.excludesFile`, global patterns anchored at the process directory); the index settles it. `consider_tracked` now checks the seen set first, so a file the walk yielded costs one set lookup.
- The seen set holds every path the walk yielded, eligible or not (`collect_files_counted`), so a filtered file (binary, too large) is not re-filtered, and a failed metadata read is not counted twice.
- `consider_tracked` skips an `exclude-paths` match before any disk read: an all-tracked listing includes every file under a tracked excluded dir such as `vendor/`.
- A listed path that is a directory holding `.git` (a gitlink) queues that submodule for its own add-back, on a recursive walk only (`collect_files_counted` worklist, deduplicated by path).
- `tracked_files` removes every variable `git rev-parse --local-env-vars` names (`GIT_LOCAL_ENV_VARS`) before running git. The unit-test and end-to-end git helpers do the same.

### Deviations
- Phase 1 specified the `-c -i --exclude-standard` add-back. Replaced as above, and the planning doc's Architecture, Resolved Decisions and Risks are updated to match.

### Tradeoffs
- An all-tracked listing vs teaching the walk git's exact matcher config: the listing covers every disagreement at once for tracked files, at the cost of listing the whole index per repo. Phase 3 rerun: summed new-binary time 2808 ms vs 5322 ms for v0.2.0 (the earlier run was 2619 vs 4930), so the ratio holds.
- Untracked files under a mis-anchored global pattern stay a residual: fixing it needs a per-repo global base, which `WalkBuilder` takes only once per walk.

### Open questions
None.

### Verification
- Bite checks: restoring `-i --exclude-standard` fails `submodule_under_ignored_path_adds_back_its_tracked_files` and `repo_local_excludes_file_keeps_tracked_file_checked`; removing the env strip fails `inherited_git_index_file_does_not_hide_tracked_files`; removing the submodule queue fails `submodule_under_ignored_path_adds_back_its_tracked_files`.
- Phase 3 differential rerun on 124 repos: new == expected 124/124, off == old 124/124, totals 30162 old and 13325 new, `git status --porcelain` unchanged in every repo.
- The add-back worklist is a `VecDeque` drained with `pop_front`, not an index counter: `next += 1` mutated to `next *= 1` hung the test run, and CI's mutants report counts a timeout as a survivor. Mutants on the PR diff after the change: 77 tested, 68 caught, 9 unviable, 0 survived.
