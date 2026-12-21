# Implementation notes: whitespace check rollout

## Phase 1: Upstream pins

### Design decisions
- base-images pins the OCI image index digest of `ghcr.io/tatari-tv/whitespace:0.3.0` (`sha256:3feecae9...`), the same kind of digest as the old `0.1.6` pin (`sha256:69dba95f...`, checked with `docker buildx imagetools inspect`).
- Each upstream change was made in a fresh branch `whitespace-v0-3-0` off `origin/main`; github-actions-public and base-images used worktrees (`~/repos/tatari-tv/<repo>-ws030`) because their main checkouts were on unrelated branches.
- The tatari-tv/whitespace CI PR rides this build branch (`whitespace-check-rollout`), opened after `<NEW_PUBLIC_TAG>` exists.

### Deviations
- None.

### Tradeoffs
- Built both base images locally (`builder-base` rust 1.96 trixie, python `base` 3.11) and ran `whitespace --version` in each, instead of trusting the digest alone: both printed `whitespace v0.3.0`.

### Open questions
- None.

## Phase 2: Temp clones, preflight, dry runs

### Design decisions
- The preflight ran the v0.3.0 release binary with `HOME` and `XDG_CONFIG_HOME` set to an empty directory, so the local `~/.config/whitespace/whitespace.yml` excludes did not apply, as on a CI runner: 82 checked, 0 failed.
- Negative test per path (aka, atlassian-cli, persona, riki, slack-dashboard): a trailing-whitespace line in `README.md` plus the check regex made the lint task exit 1 with `README.md` unchanged; a positive control on the clean tree exited 0 for all five.

### Deviations
- Scope is 82, not 83. `tatari-tv/python-some-package` is the old name of `tatari-tv/python-tatari-some-package`: the API serves the renamed repo under the old name, so the planning measurement counted it twice. `tatari-tv/somerepo` is now `tatari-tv/some-repo`. Batch C is 23 repos, tatari-tv 31. The Appendix and counts in the doc are amended; the panel's and AC1's historical observations stay as recorded, with a note.
- The Phase 4 approval line says "32 tatari-tv repos". It is left verbatim; the 31 are the same repos minus the duplicate name.
- Every tatari-tv gx call runs with `GH_PERSONA=work`. Root cause: gx sets `GH_TOKEN` from `GITHUB_PAT_WORK` and calls `gh`, but `~/bin/gh` (dotfiles wrapper) swaps in the home PAT when cwd is outside `~/repos/tatari-tv/`. The first `gx clone tatari-tv` from `/tmp` saw only public repos and cloned 11 of 31, reporting 0 errors.

### Tradeoffs
- Dry runs used `v2.4.3` as the pin target because `<NEW_PUBLIC_TAG>` is not cut yet; the live run uses the recorded tag.

### Open questions
- None.

### Observed
- Clones: scottidler 51, tatari-tv 31; lists match the Appendix exactly.
- CI paths recomputed from `$T`: the 65 public-workflow callers match the pin lists exactly; public refs are `v2.4.2` x95 and `v2.4.1` x7 (102 lines).
- Dry runs: check A 51/51, B 8/8, C 23/23 repos would change, 1 match each. Pin A 43 repos (72 matches), B 6 (8), C 16 (22); marquee's pin is its own edit. All clones clean afterwards.

## Phase 1 (addendum): v2.4.3 tag

### Design decisions
- `v2.4.3` was cut as an annotated tag on `07e36d5`, run with `git -C` against the `github-actions-public-toolchain` worktree, which is on `main`. `git-release-guard.sh` checks the branch of the checkout a statement targets (`cd` or `git -C`), not the session cwd. The two earlier denials targeted the main checkout, which is on `trivy-install-from-github-releases`.

### Deviations
- None.

### Tradeoffs
- None.

### Open questions
- None.

## Phase 3: Batch A, scottidler (51)

### Design decisions
- Every scottidler gx and `gh` call runs with `GH_PERSONA=home`. The first `gx review approve` ran from a cwd under `~/repos/tatari-tv/`, so `~/bin/gh` used the work PAT, and GitHub refused all 42 merges (`escote-tatari does not have the correct permissions to execute MergePullRequest`). Nothing merged; the rerun with `GH_PERSONA=home` merged 43 of 43.
- riki's fallback edit is one regex, `scottidler/whitespace( v| --tag v)0\.1\.2` -> `tatari-tv/whitespace${1}0.3.0`. It moves the echo line and the `cargo install` line together.
- Check PRs merged only after each PR's own CI finished green (126 success, 31 skipped, 0 failed), not right after create. The check flip is the change that can turn lint red.

### Deviations
- riki's fallback PR was skipped on the first approve (`mergeability not yet computed`). It merged after its CI passed.

### Tradeoffs
- Clones were fast-forwarded to each default branch before the check run, so the check edit applies on top of the merged pin and riki's fallback.

### Open questions
- None.

### Observed
- Pins: 43 MERGED; 74 default-branch runs on the merge commits, all success. riki fallback MERGED as `bbb3455`, its CI and mutants success.
- Checks: 51 MERGED; 80 default-branch runs across 49 repos, all success (2 repos run no CI).
- All 95 Batch A PRs were retitled after merge: `Run whitespace v0.3.0 in CI` and `Make lint fail on trailing whitespace`.

## Phase 4: Batches B and C, tatari-tv (31)

### Design decisions
- Watchers (`pr:watch`) ran on every tatari-tv PR. They only work from a cwd under `~/repos/tatari-tv/`; from `/tmp`, `~/bin/gh` picks the home account and the watcher stops with `not-author`.
- marquee's pin is a release URL plus sha256, not a `rust-ci.yml` tag, so it was opened through `/pr:create` and not gx.

### Deviations
- pagerduty-cli's pin PR was opened by hand through `/pr:create`. gx could not stage it: `.gitignore:19` `workflows/` also matches `.github/workflows/`, and `git add -A -- <path>` refuses a path under an ignored directory, even for a tracked file.
- 7 pin PRs (auth-client-rs, github-setup-rs, renew, okta-auth-rs, okta-verify-rs, rust-axum-svc, valet) and persona's check PR went red on `cargo deny check advisories`, not on lint. New RustSec advisories against `serde_json` (RUSTSEC-2026-0649, -0650, -0659) and `url` (RUSTSEC-2026-0592) were published after main's last green run; persona's main had been red the same way since 2026-12-09. Each PR got one more commit bumping `Cargo.lock` (`serde_json` 1.0.157, `url` 2.5.9 where present), checked with `cargo deny check advisories` locally before the push, and its body was updated through `/pr:revise`.
- CodeRabbit flagged `whitespace -r --check` as an undefined flag on bump, readtime and mcp-io-rs. Each was rebutted with the v0.3.0 `--help` and the `rust-ci.yml@v2.4.3` pin, and CodeRabbit withdrew the finding.

### Tradeoffs
- Check PRs opened per repo as soon as its pin was on main with green CI, not as one batch, so the merged repos did not wait on the red ones.

### Open questions
- None.

### Observed
- Pins: 23 MERGED (B 6, C 17). Checks: 31 MERGED (B 8, C 23). Main CI after the check merges: 50 runs across 31 repos, all success.
- 22 tatari-tv PRs were sent for review before their CI was checked; 7 of them were red. From then on, a PR went to review only after a live check of CI and unresolved review threads.

## Phase 5: Verify and clean up

### Design decisions
- AC1 read the raw `.otto.yml` (`Accept: application/vnd.github.raw`), per the AC1 fix from review of PR 14.

### Deviations
- None.

### Tradeoffs
- None.

### Open questions
- None.

### Observed
- AC1 82/82 check, 0 bare. AC2 every pin reads v0.3.0. AC3 102 calls across 65 repos, all `@v2.4.3`. AC4 all green, as above.
- 0 campaign branches left on any remote: every head branch was deleted on merge.

## Implementation audit (panel round 2): corrections

### Design decisions
- None.

### Deviations
- Supersedes the Phase 4 lockfile entry: the `url` 2.5.9 bump also moved `form_urlencoded` 1.2.2 -> 1.2.3 (persona `3238c3f`, auth-client-rs, okta-verify-rs). The plan's deploy disclosure (Non-Goals) is amended: persona and valet deployed new dependency versions, not unchanged code.
- Sequencing: Batch B/C pin PRs were pushed at 22:45 (renew, bump), before Batch A's check PRs at 22:58 (from the clone reflogs). The plan reads "Batch A first, then B and C". Per-repo gating held: no check PR opened before its own repo's pin merged green.
- Batch B/C PRs were retitled right after each create (`Run whitespace v0.3.0 in CI`, `Make lint fail on trailing whitespace`), as the plan says; the earlier notes left this out.
- rust-axum-svc check PR 18 merged while its `ci / Rust Test` check was still running. Its main run on merge `607fc32` passed, which AC4 covers.
- Supersedes the Phase 2 negative-test entry for slack-dashboard: its `lint` task runs ruff only. The whitespace check runs in its `whitespace` task, and that task is the one that exited 1 with `README.md` unchanged.
- riki's fallback PR had no recorded dry run. Its live create reported 2 matches, and the diff shows both changed lines.

### Tradeoffs
- None.

### Open questions
- None.

### Observed
- Panel round 2 (Mode 2), synthesis at `~/.cache/review-panel/runs/c76103ea/synthesis.md`: every AC met, no regression. Probes run old vs new: v0.3.0 skips an ignored `mutants.out` that v0.2.0 flagged (intended); aka `otto lint` with trailing whitespace exits 1 and leaves the file unchanged where the old config exited 0 and rewrote it (intended).
