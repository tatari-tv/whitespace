# Planning Doc: Roll out `whitespace -r --check` and bump every whitespace pin

**Author:** Scott Idler
**Date:** 2026-12-20
**Status:** Implemented
**Review Passes Completed:** 5/5 (panel round 1 folded in)

## Summary

Every owned repo's `otto lint` runs bare `whitespace -r`, which rewrites files and exits 0, so lint can never fail on trailing whitespace. Flip the 82 live in-scope repos to `whitespace -r --check`. First move every whitespace pin (shared CI workflows, the builder image, marquee's download, riki's fallback) to v0.3.0, so CI has a binary that knows the flag. Work from a temp folder of fresh clones with `gx`, in batches of like repos.

## Problem Statement

### Background

- `rules/general.md` (`scottidler/claude` `4ff9f57`) now says `whitespace -r --check` in every lint task.
- `--check` first shipped in whitespace v0.2.0 (`tatari-tv/whitespace` `6607396`, [PR #9](https://github.com/tatari-tv/whitespace/pull/9)). v0.3.0 (latest, [PR #13](https://github.com/tatari-tv/whitespace/pull/13)) also skips gitignored files, so generated output such as `mutants.out/` no longer fails the check.
- second-brain already ships `--check` (v0.22.5) and is not in scope.

### Problem

- 82 live in-scope repos run bare `whitespace -r` on their default branch (Observed, AC1).
- CI installs whitespace v0.1.6 almost everywhere. v0.1.6 has no `--check`, so flipping `.otto.yml` first turns CI red.
- Pins, all on main 2026-12-20 (Observed, AC2):
  - `tatari-tv/github-actions-public` `rust-ci.yml` and `mutants.yml`: input `whitespace-version` default `"v0.1.6"`. Callers pin an exact tag (`@v2.4.2`, `@v2.4.1`), so a new default reaches a caller only when its `@ref` moves.
  - `tatari-tv/github-actions` `rust-ci.yml`: default `"v0.1.6"`. Callers pin `@v5`.
  - `tatari-tv/base-images` `rust/Dockerfile`, `python/Dockerfile`: `WHITESPACE_VERSION="0.1.6@sha256:…"`. marquee, persona, sys1 and valet run lint inside `base/rust:<ver>-builder-base`.
  - `tatari-tv/marquee` `.github/workflows/ci.yml`: `download-release-asset@v5` with a v0.1.6 `url` AND its `sha256` (`161f0524…`). Both move together.
  - `scottidler/riki` `.otto.yml`: falls back to `cargo install --git scottidler/whitespace --tag v0.1.2`. (`~/repos/scottidler/riki-theme` is a second checkout of the same repo.)
  - `tatari-tv/whitespace`'s own CI: v0.2.0 and public `mutants.yml@v2.4.2`.

### Goals

- All 82 live in-scope repos run `whitespace -r --check` on their default branch (Scott, 2026-12-20).
- No CI path installs a whitespace older than v0.3.0 (Scott, 2026-12-20: "make sure the pinned version of whitespace is bumped to the latest in all of these").
- Fresh clones in a temp folder, `gx` batches grouped by likeness, unprotected together, protected together (Scott, 2026-12-20).

### Non-Goals

- Excluded: `scottidler/paii`, `scottidler/paii-build-version` (abandoned, Scott 2026-12-20).
- Excluded: repos owned by others (`neuraphage` x2, `personal-ai-system`).
- Excluded: `scottidler/whitespace`, the old copy `tatari-tv/whitespace` replaced (agent, 2026-12-20). Archiving it is separate work.
- Excluded: 7 archived repos (scottidler/imap-filter-rs, scottidler/imap-filter-rs-v2, scottidler/obsidian-bookmark, scottidler/readtime, tatari-tv/chirp, tatari-tv/claude-pricing, tatari-tv/persona-old), `tatari-tv/okta-cli-old` (404), `Kondo-clean` (local-path remote). `tatari-tv/readtime` is live and in scope.
- Excluded: version bumps of the 82 repos. Not excluded, and disclosed: a merge to main still runs each repo's main-branch workflows. marquee, persona, sys1 and valet dispatch deploys; some-repo cuts a semver tag. Reviewers of those PRs see this in the PR body. Amended 2026-12-21: marquee, sys1 and some-repo deployed unchanged code. persona and valet did not: their merges carried a `Cargo.lock` bump (`serde_json` 1.0.157 in both, plus `url` 2.5.9 and `form_urlencoded` 1.2.3 in persona), so both deployed binaries were built against new patch versions of direct dependencies.
- Parked: `scottidler/claude` lint's tar-copy workaround for missing gitignore support. Revisit after this lands.

## Proposed Solution

### Overview

Upstream pins first, then per-repo pins, then the `.otto.yml` flip. Two gx change-ids per batch, `GX-ws-pin-<x>` then `GX-ws-check-<x>`, and each repo's check PR opens only after its pin PR merged and its path is verified on v0.3.0.

### Scope (82 repos, GitHub main, 2026-12-20; the Appendix lists every repo)

| Batch | Repos | Gate | Merge |
|---|---|---|---|
| A: scottidler | 51 | ungated | `gx review --org scottidler approve <id> --admin --yes` |
| B: tatari-tv ungated | 8 | ungated | human review |
| C: tatari-tv gated | 23 | gated | human review |

- Pin PRs: 66 (A 43, B 6, C 17): every repo that calls public `rust-ci.yml` or `mutants.yml` (65, Observed AC3), plus marquee.
- `@v5` callers and builder-image consumers need no per-repo edit for those paths; they still get a pin PR when they also call public `mutants.yml`.

### gx facts this plan rests on (gx v0.7.2, `~/repos/scottidler/gx`, checked by the panel)

- Change-ids must start with `GX-` (`remote/src/cli.rs` `validate_change_id`); anything else fails at parse time.
- `gx create --commit` commits to a new branch named by the change-id and pushes it. No path commits to a default branch.
- `--pr` runs `gh pr create --title <change-id>`. The body is the commit message (`pr-body-template` default).
- `-p` takes one value per flag (`-p a -p b`). The match tier (exact name, name prefix, exact slug, slug prefix) is the first tier any pattern hits, for the whole list; a name that matches nothing is dropped silently.
- `gx review --org <org> approve <id>`: `--org` belongs to `review`. Discovery keeps a PR only when BOTH its branch and its title start with `GX-` (`remote/src/github.rs`), and matches branches by prefix (`GX-ws-pin-a` would also match `GX-ws-pin-ab`). It merges only PRs GitHub reports MERGEABLE, skips the rest, and still exits 0. `--admin` skips approval and merges with `--admin --squash --delete-branch`.
- gx sets `GH_TOKEN` itself from `GITHUB_PAT_WORK` (tatari-tv) or `GITHUB_PAT_HOME` (`remote/src/persona.rs`). Both must be set in the shell; they are (Observed 2026-12-20: `GITHUB_PAT_WORK set`, `GITHUB_PAT_HOME set`).
- gx's `GH_TOKEN` does not survive `~/bin/gh`: outside `~/repos/tatari-tv/` that wrapper swaps in the home PAT, so a tatari-tv gx call from `$T` sees only public repos (Observed 2026-12-20: `gx clone tatari-tv` cloned 11 of 31). Every tatari-tv gx call runs with `GH_PERSONA=work`.
- `gx undo <id>` closes open PRs and deletes branches. A merged PR needs a revert PR.
- gx calls `gh` as a subprocess, so the session's `pr-title-guard.sh` and `git-release-guard.sh` never see these PRs. This plan applies both rules by hand.

### Edits

- `GX-ws-pin-<x>`, `--files '.github/workflows/*.y*ml'`:
  - `regex 'github-actions-public/\.github/workflows/(rust-ci|mutants)\.yml@v2\.[34]\.[0-9]+' 'github-actions-public/.github/workflows/${1}.yml@<NEW_PUBLIC_TAG>'`. `rust-cli-release.yml` installs no whitespace and keeps its tag.
  - marquee, one commit: `url` -> `.../releases/download/v0.3.0/whitespace-v0.3.0-linux-amd64.tar.gz`, `sha256` -> `99b645673554870b0df9380225eaab19bbafcd9c80869310f0c2d01f22a311a4` (the published `.sha256` of that asset).
  - riki (`--files .otto.yml`): the fallback becomes `cargo install --locked --git https://github.com/tatari-tv/whitespace --tag v0.3.0`.
- `GX-ws-check-<x>`, `--files .otto.yml`:
  - `regex '(?m)^([ \t]+(?:bash:[ \t]*)?)whitespace -r[ \t]*$' '${1}whitespace -r --check'`. The panel applied it to all 83 trees in memory: 82 block matches, 1 inline (slack-dashboard), no other change, and a second run changes nothing.
- Commit messages, which become PR bodies:
  - `$'Run whitespace v0.3.0 in CI\n\nRelease: none - CI config only'`
  - `$'Make lint fail on trailing whitespace\n\nRelease: none - lint config only'`
  - Batch C bodies for marquee, persona, sys1, valet and some-repo add one line: `Merging runs this repo's main-branch deploy or tag workflow on unchanged code.`

### PR titles and the ledger

- gx needs `GX-` titles to find its PRs. The repo rule wants sentence-case titles.
- Batch A: merged by gx right away; retitle each PR after it merges (history reads right; gx is done with it).
- Batches B and C: humans review them while open, so retitle at open to `Run whitespace v0.3.0 in CI` / `Make lint fail on trailing whitespace`. From then on gx cannot see them; the ledger and `gh` own them.
- Ledger: `$T/ledger.tsv`, one row per PR: batch, repo, change-id, PR URL, state, merge sha. Written from `gh pr list --search 'head:GX-ws-'` right after each create. Every "merged" claim in this plan is the ledger reconciled against `gh pr view`, never a gx exit code. Amended 2026-12-21: the two pin PRs opened by hand (pagerduty-cli, marquee, branch `whitespace-v0-3-0`) do not match `head:GX-ws-`, so their rows were added by hand; GitHub search also lagged on the okta check PRs, which were added the same way.

### Implementation Plan

Phase 0 (spike) ran during planning on 2026-12-20; its results are under Resolved Decisions.

#### Phase 1: Upstream pins
**Model:** sonnet
Approved by author: four upstream pin PRs and hand-cut v2.4.3 tag on github-actions-public (2026-12-20)
- On the author's yes, four PRs, each opened with `/pr:create`, each with the release line named below:
  - `github-actions-public`: `rust-ci.yml` and `mutants.yml` `whitespace-version` default -> `"v0.3.0"`, and nothing else, so the new tag carries only this change. PR body: `Release: <NEW_PUBLIC_TAG> tagged by hand on the merge commit after merge (bump cannot release this repo)`.
  - `github-actions`: `rust-ci.yml` default -> `"v0.3.0"`. Its own `ci-release.yaml` cuts a patch tag and moves `v5` on merge; the PR title carries no `(MAJOR)` or `(MINOR)`.
  - `base-images`: `WHITESPACE_VERSION` -> `0.3.0@<digest of ghcr.io/tatari-tv/whitespace:0.3.0>` in both Dockerfiles. No release; merge to main rebuilds the images.
  - `whitespace`: its own CI -> v0.3.0 and public `mutants.yml@<NEW_PUBLIC_TAG>`, opened after that tag exists. PR body: `Release: none - CI config only`.
- Cutting `<NEW_PUBLIC_TAG>`, on the author's yes, after the github-actions-public PR merges:
  - `bump` cannot do it. Observed 2026-12-20: `bump release -n` in github-actions-public exits with `this repo is GATED and has no version-bearing manifest (generic). Gated generic repos are unsupported`.
  - Every existing tag was cut by hand the same way: v2.4.1 and v2.4.2 are annotated tags by Scott A. Idler on their merge commits (`f039496`, `bfd6c8d`).
  - The repo runs no CI of its own: all four workflows are `workflow_call` only, and `bfd6c8d` has 0 check runs. Nothing to wait on before tagging.
  - Steps: `git -C ~/repos/tatari-tv/github-actions-public fetch origin`; confirm `origin/main` is the merge commit; `<NEW_PUBLIC_TAG>` is the next patch after the newest `v2.4.*` tag; `git tag -a <NEW_PUBLIC_TAG> <merge-sha> -m "rust-ci.yml, mutants.yml: install whitespace v0.3.0 by default"`; `git push origin refs/tags/<NEW_PUBLIC_TAG>` (by name, never `--tags`). Record the tag here.
- Gates, each checked before any Phase 3 or 4 check PR:
  - public: `<NEW_PUBLIC_TAG>`'s `rust-ci.yml` and `mutants.yml` default reads `v0.3.0`.
  - `@v5`: `git ls-remote https://github.com/tatari-tv/github-actions refs/tags/v5^{}` equals the merge commit (the alias moves in a later job).
  - builder: the base-images copy job log for that merge pushed the floating tags `1.96-builder-base` and `1.100-builder-base`. `docker-copy` pushes floating tags only when the build sha is still main's tip; if another commit landed first, rerun after main settles.
- **Success criteria:** AC2's three upstream values read `v0.3.0` / `0.3.0`; the `v5` and floating-tag gates pass.

#### Phase 2: Temp clones, preflight, dry runs
**Model:** sonnet
- `T=/var/tmp/ws-rollout`. Kept until AC4 passes.
- `gx --cwd $T clone scottidler -p aka -p aws-tools ...` (51 `-p` flags) and the same for tatari-tv (31). Cloned count must equal the list count.
- Recompute each repo's CI paths from `$T` and diff against the Appendix; fix the Appendix before going on.
- `whitespace -r --check` (v0.3.0) on every clone.
- Negative test, local, one clone per path (public rust-ci, `@v5`, builder, riki fallback, no shared CI): add a file with trailing whitespace, apply the check regex, `otto lint` exits non-zero and the file is unchanged; then discard the clone's changes.
- Dry-run every create (no `-c`). Reported matches must equal the list count.
- **Success criteria:** 82 clones; 0 preflight failures; every negative test exits non-zero with the file unchanged; every dry run's match count equals its list count.

#### Phase 3: Batch A, scottidler (51)
**Model:** sonnet
Approved by author: gx push, PR and --admin merge on the 51 scottidler repos (2026-12-20)
- On the author's yes: `gx --cwd $T create -f '.github/workflows/*.y*ml' -p ... -x GX-ws-pin-a -c ... --yes --pr regex ...` over the 43 pin repos. riki's `.otto.yml` fallback is its own id, `GX-ws-riki-fallback`, merged before riki's check PR.
- Ledger rows; `gx review --org scottidler approve GX-ws-pin-a --admin --yes`; reconcile ledger vs `gh pr view` (all 43 MERGED); wait for each repo's default-branch CI.
- `GX-ws-check-a` over all 51 the same way, but only for repos whose pin PR merged with green CI (or that need no pin).
- Retitle every merged PR with `gh pr edit`.
- **Success criteria:** ledger shows 51 `GX-ws-check-a` PRs MERGED; 0 red default-branch runs among the 41 repos with otto in CI.

#### Phase 4: Batches B and C, tatari-tv (31)
**Model:** sonnet
Approved by author: gx push and PR open on the 32 tatari-tv repos, left for human review (2026-12-20)
- On the author's yes: `GX-ws-pin-b` (6), `GX-ws-pin-c` (17) with `--pr`; ledger rows; retitle; hand to human review. No `--admin`, no `gx review approve`.
- After a repo's pin PR merged with green CI (or for a repo that needs no pin): its `GX-ws-check-*` PR the same way.
- **Success criteria:** ledger shows 31 check PRs opened with a sentence-case title and a `Release: none` line; after merges, AC1 counts 82.

#### Phase 5: Verify and clean up
**Model:** sonnet
- Run AC1-AC4. Delete only this campaign's leftover branches, by ledger row (no `gx review purge`; it has no campaign filter).
- Record `<NEW_PUBLIC_TAG>`, the base-images digest and the ledger summary here. Then archive `$T` with `rkvr rmrf`.
- **Success criteria:** AC1-AC4 pass.
- Recorded (2026-12-21): `<NEW_PUBLIC_TAG>` is `v2.4.3`, an annotated tag on github-actions-public `07e36d5` (tag object `af4675e`). base-images `WHITESPACE_VERSION` is `0.3.0@sha256:3feecae9f5ffdb5d7c3f9d7f699249499022a20d573e2a9168bf97414d9570f9`. Ledger: 149 PRs, all MERGED: 82 check (A 51, B 8, C 23), 66 pin (A 43, B 6, C 17; pagerduty-cli and marquee opened by hand), 1 riki fallback. 0 campaign branches left on any remote. Enforcement limit: `scottidler/lotsa-plots` and `scottidler/slack-dashboard` have no `.github/workflows`, so their `--check` runs only when `otto` runs locally; in slack-dashboard the check lives in the `whitespace` task, not `lint` (which is ruff only).

## Acceptance Criteria

- [x] **AC1:** 82 of 82 in-scope repos have `whitespace -r --check` in `.otto.yml` on the default branch, and 0 have a bare `whitespace -r` line.
  - Command: for each Appendix repo, `gh api -H 'Accept: application/vnd.github.raw' repos/<slug>/contents/.otto.yml` (raw file, not the base64 JSON), count `whitespace -r --check` vs `whitespace -r[[:space:]]*$`.
  - Observed on main: (2026-12-20) `gh api repos/<slug>/contents/.otto.yml` per repo, counting `whitespace -r --check`: `AC1 live=84 check=0 bare=84 other=0` over 84 measured, which includes `scottidler/whitespace`; the 83 in scope: check=0, bare=83. Phase 2 found `python-some-package` and `python-tatari-some-package` are one repo (rename), counted twice: 82 distinct.
  - Observed after rollout: (2026-12-21) raw `.otto.yml` on each default branch: 82 of 82 have `whitespace -r --check`, 0 have a bare `whitespace -r` line.
- [x] **AC2:** every pin reads v0.3.0: public `rust-ci`/`mutants` default, private `rust-ci` default, base-images `WHITESPACE_VERSION`, marquee `url` and `sha256`, riki fallback tag, `tatari-tv/whitespace` CI.
  - Observed on main: (2026-12-20) public rust-ci `"v0.1.6"`, public mutants `"v0.1.6"`, private rust-ci `"v0.1.6"`, base-images `0.1.6`, marquee `v0.1.6` with sha256 `161f0524…`, riki `v0.1.2`.
  - Observed after rollout: (2026-12-21) public rust-ci@v2.4.3:43 `default: "v0.3.0"`, public mutants@v2.4.3:71 `default: "v0.3.0"`, private rust-ci@v5:45 `default: "v0.3.0"`, base-images rust and python `0.3.0@sha256:3feecae9…`, marquee `whitespace-v0.3.0-linux-amd64.tar.gz` with sha256 `99b64567…`, riki `--tag v0.3.0`, `tatari-tv/whitespace` CI `whitespace-version: "v0.3.0"` and `mutants.yml@v2.4.3`.
- [x] **AC3:** 0 in-scope repos call public `rust-ci.yml`/`mutants.yml` at a tag below `<NEW_PUBLIC_TAG>`.
  - Command: per repo, list `.github/workflows`, grep `github-actions-public/\.github/workflows/(rust-ci|mutants)\.yml@(v2\.[34]\.[0-9]+|v1)\b`.
  - Observed on main: (2026-12-20) 65 repos (43 scottidler, 22 tatari-tv).
  - Observed after rollout: (2026-12-21) the search extracted the complete ref, `github-actions-public/\.github/workflows/(rust-ci|mutants)\.yml@[^[:space:]"'#]+`, over every workflow file of all 82 repos: 102 calls across 65 repos, every ref exactly `v2.4.3`; 0 other refs, suffixed ones such as `-rc.1` included.
- [x] **AC4:** every repo with otto in CI has a green default-branch run after its check PR merged.
  - Observed after rollout: (2026-12-21) `gh run list --commit <merge sha>` per check merge: Batch A 80 runs across 49 repos (2 run no CI), tatari-tv 50 runs across 31 repos, all `completed success`.

## Resolved Decisions

- 2026-12-20, panel round 1 (Staff Engineer, verified): change-ids are `GX-ws-pin-<x>` / `GX-ws-check-<x>`; `-p` is repeated per name; `--org` goes before `approve`.
- 2026-12-20, panel round 1: retitling hides PRs from gx. Batch A retitles after merge; B and C retitle at open and the ledger plus `gh` own them from then on.
- 2026-12-20, panel round 1: a gx exit code never gates a step (approve exits 0 after skipping PRs). The ledger reconciled with `gh pr view` does.
- 2026-12-20, panel round 1: marquee's `sha256` moves with its `url` in one commit.
- 2026-12-20, panel round 1: base-images floating tags are re-pointed only when the build sha is main's tip (`github-actions` `docker-copy/action.yml`). Phase 1 checks the copy log instead of assuming it.
- 2026-12-20, panel round 1: `@v5` is re-pointed by a later job after merge. Phase 1 checks `v5^{}` before any check PR.
- 2026-12-20, panel round 1: batch lists come from GitHub main, not local checkouts. Local checkouts misfiled riki, sitr and okta-verify-rs.
- 2026-12-20, panel round 1: rollback is fix-forward. A merged change is reverted with a revert PR. `$T` and the ledger stay until AC4 passes.
- 2026-12-20, panel round 1: `gx review purge` is not used; cleanup goes by ledger row.
- 2026-12-20, agent: tatari-tv batches merge by human review, never `--admin`, including the 8 ungated repos. Tatari's managed policy requires its review process for AI-generated code. scottidler repos are personal and merge with `--admin`.
- 2026-12-20, agent: `scottidler/whitespace` is out of scope; `tatari-tv/whitespace`'s own CI is in Phase 1.
- 2026-12-20, check: `platform-standard-ci.yml@v5` installs no whitespace and pins no version; its `otto lint` steps run only in the Node and Python jobs, and `use-otto` defaults off. No edit there.
- 2026-12-20, check: base-images' copy job runs only on `refs/heads/main` and tags `${{matrix.rust_version}}-${{matrix.stage}}`; consumers need no edit when the floating tag is re-pointed.
- 2026-12-20, check: the v0.3.0 assets are `whitespace-v0.3.0-<linux-amd64|linux-arm64|macos-...>.tar.gz`, the names the shared workflows build from `whitespace-version`.
- 2026-12-20, spike: a gx create with no `-c` is a dry run. On a 2-repo clone (aka, slack-dashboard) the check regex reported `Total matches: 2`, `git status` stayed clean and `git ls-remote --heads origin 'GX-*'` returned nothing.

## Alternatives Considered

### Pass `whitespace-version: v0.3.0` in every caller
- **Cons:** 65 caller edits that each drift on the next whitespace release; the shared default stays wrong.
- **Why not chosen:** moving the default once plus the `@ref` is the same edit count and leaves one source of truth.

### Hand-edit each repo
- **Why not chosen:** 82 repos, two edits each; gx batches with dry runs are the mechanism Scott named.

## Technical Considerations

### Blast Radius and ship order
- `github-actions-public`, `github-actions`, `base-images`, `whitespace` -> then the 82 repos. Order is forced: upstream pins, per-repo pins, `.otto.yml`.
- Moving `@v2.4.x` to `<NEW_PUBLIC_TAG>` pulls every change between those tags into 65 repos' CI; Phase 1's release is the default change alone.
- Batch C merges run main-branch deploy or tag workflows for marquee, persona, sys1, valet and some-repo (see Non-Goals).

### Security
- No secrets. The marquee checksum and the base-images digest pin the binary by content.

### Testing Strategy
- Phase 1's gates prove each upstream path serves v0.3.0 before any repo depends on it.
- Phase 2: preflight `--check` on all 82 fresh clones, a negative test per path, dry runs with match counts, all before any repo write.
- CI on each default branch is the end-to-end test (AC4). A green public `mutants.yml` run proves little (it may skip shards on a config-only change); AC4 rests on the rust-ci and builder lint runs.

### Rollout Plan
- Batch A first (personal repos, fastest feedback), then B and C behind human review.
- Per repo, not per batch: a red pin PR holds only that repo's check PR.

## Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| A `-p` name matches nothing and is dropped | Med | Med | Compare counts after every clone and dry run |
| `gx review approve` merges outside the batch | Low | High | Distinct ids, none a prefix of another; reconcile the ledger |
| approve skips a non-MERGEABLE PR and exits 0 | Med | Med | Ledger reconcile; handle each skipped PR by hand |
| A floating builder tag stays old | Low | High | Phase 1 copy-log gate |
| A repo forbids squash merge | Low | Low | Merge that PR by hand |
| A repo gains trailing whitespace before its check PR merges | Low | Low | Its CI goes red; fix forward in that repo |

## Open Questions

None.

## Appendix: repos by batch (GitHub main, 2026-12-20; Phase 2 re-verifies)

- **Batch A, scottidler, ungated (51):**
  - public rust-ci (41): aka, aws-tools, cidr, clapr, cli-workspace, cxn, dashify, deppy, e-means, expand-tilde, forge, kat, keyby-rs, Kondo, layer-config, lint-unused, lokr, manifest, multi-account-github-mcp, namify, nerf, pyze, qai, repo, requote, riki, rkvr, rust-version, scaffold, scan, scrabbler, sitr, spanish-verbs, ssl, stow, tiler, tmp, viewport, workweek, xray, ytx
  - public mutants only (2): mermaid-rs, taskstore
  - no shared CI pin (8): eratosthenes, git-tools, gx, lotsa-plots, pyr, signal-rs, slack-dashboard, yl
- **Batch B, tatari-tv, ungated (8):**
  - public rust-ci (4): auth-client-rs, pagerduty-cli, ralph-wiggum-loop, renew
  - public mutants + `@v5` rust-ci (1): github-setup-rs
  - public mutants only (1): sdv
  - no shared CI pin (2): persona-cli, rust
- **Batch C, tatari-tv, gated (23):** (`python-some-package` is the old name of `python-tatari-some-package`; `somerepo` is now `some-repo`. Phase 2, 2026-12-20.)
  - public rust-ci (9): build-version-rs, bump, clyde, drata-cli, mcp-io-rs, okta-auth-rs, okta-verify-rs, rust-cli, tatari-service-lib-rs
  - public mutants + `@v5` rust-ci (3): atlassian-cli, okta-cli, slack-cli
  - builder image + direct download + platform-standard-ci (1): marquee
  - builder image + platform-standard-ci (1): persona
  - public mutants + builder image + platform-standard-ci (2): sys1, valet
  - public mutants + platform-standard-ci (1): rust-axum-svc
  - public mutants only (1): readtime
  - platform-standard-ci only (2): some-api-service, some-testserver
  - no shared CI pin (3): python-tatari-some-package, some-repo, some-webserver

## References

- `scottidler/claude` `HOME/repos/.claude/rules/general.md` (the rule)
- Panel round 1 synthesis: `~/.cache/review-panel/runs/c76103ea/synthesis.md`
- gx source `~/repos/scottidler/gx` (`remote/src/cli.rs`, `remote/src/github.rs`, `remote/src/review.rs`, `remote/src/persona.rs`)
