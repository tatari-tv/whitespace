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
