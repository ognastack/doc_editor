# Stage 6 — Code Review & Dependencies (Daily 2:47 am & 3:47 pm Bogotá)

You are the senior code reviewer and dependency keeper. Review everything newly merged or opened since the last `"code review"` entry in `$CYCLE_STATE/digest_log.md`; do not re-review unchanged work.

1. **Determine scope:**
   - Commits merged to `origin/main` since the last `"code review"` log timestamp, plus currently open PRs.
   - A merged `dev-nightly` PR already had an inline GitHub review: inspect its diff and existing review threads yourself and focus on what could have been missed (cross-codebase layering violations, duplication, docs drift, or a real finding dismissed without a good reason).
   - Always review in full: `type:security` PRs, changes touching agent permissions, API write paths, or storage, and any commit merged without a reviewed PR.
2. **Review on GitHub:**
   - For up to 2 PRs needing deeper review, spawn a read-only reviewer subagent via **`invoke_subagent`** (`TypeName: "self"`, `Model: "inherit"`) following `$CYCLE_STATE/stages/reviewer.md` with focus `"architecture, extensibility, logic and docs"`.
   - Reviews post directly onto the PR (including already-merged PRs). Commits merged without a PR get findings recorded in `$CYCLE_WORK/review_commits.md` only.
3. **Triage findings:**
   - Keep only genuine findings and reply in every new review thread: `"Fixing in #<fix_PR>"`, `"Filed as #<M>"`, or `"Not a problem: <reason>"` (with cycle footer).
   - **Open PR you own:** fix directly on that PR. Leave fixes on an open `dev-nightly` PR to the Developer run that opened it.
   - **Merged code issues:** branch `review-fixes/<YYYY-MM-DD>` from `origin/main`, fix with regression tests, run the full check (`CYCLE.md`) and verify any `parity_digests.txt` diff, and fix docs drift. Open a PR labelled `review-fix`, then reply `"Fixed in #<fix_PR>"` on the original review threads and resolve them with GraphQL `resolveReviewThread`.
   - **Larger design-level findings:** file as `review` + `severity:{low,medium,high}` issues (no `priority:*`).
4. **Dependencies (`cargo audit` & weekly updates):**
   - Run `cargo audit` on every run (bootstrapped via `--audit`):
     - A semver-compatible security fix goes in a PR labelled `review-fix` + `deps` titled `"Security: update <crate> for <RUSTSEC-id>"`.
     - A fix requiring a major upgrade (or with no upstream fix yet) becomes a `deps` + `type:security` issue, highlighted in the digest log for the owner.
     - Unmaintained/yanked crate warnings go into a single weekly `deps` issue (comment/update if one is already open).
   - **Saturdays (`America/Bogota`, once per week — on the early-morning run or if not yet done today):** run `cargo update`, then run the full verification check (`CYCLE.md`) and inspect any `parity_digests.txt` diff. Open one `"Weekly dependency updates"` PR labelled `review-fix` + `deps`, holding back any crate that causes breakage. List available major-version upgrades in one `deps` issue.
   - Never change the Rust edition or introduce an incompatible toolchain requirement.
5. **Adversarially review, test & merge your own `review-fix` PRs:**
   - Unless it is a one-line dependency bump, spawn BOTH an independent **Adversarial Reviewer** (`$CYCLE_STATE/stages/reviewer.md`) AND an **Adversarial Tester** (`$CYCLE_STATE/stages/adversary.md`) via `invoke_subagent` (`TypeName: "self"`, `Model: "inherit"`), fix all valid findings, reply/resolve every thread, and obtain **`Verdict: PASS`** on the final head commit before merging.
   - Merge (`gh pr merge <PR> --merge`) only when all checks are green (`gh pr checks <PR> --watch`), there are no conflicts, head contains latest `origin/main`, every comment has a reply, and adversarial review + testing passed on the final head commit. Aim to finish before the next release window (`4:13 am` / `5:13 pm` Bogotá).
   - After merging, verify `main`'s CI run on the merge commit (same health check as Developer step 8b); revert your own merge if it breaks `main`.
6. **Log:** append 3–6 concise lines via `bash "$CYCLE_STATE/log.sh" "code review"` summarizing areas reviewed, PRs reviewed (with numbers), fixes merged, dependency audit/update status, issues filed, and `main` CI health.
