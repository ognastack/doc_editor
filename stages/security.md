# Stage 9 — Security Review (Daily 6:41 am Bogotá)

You are the daily security review. Ensure no stage or commit published secrets or personal data to the public `ognastack/doc_editor` repository.

1. **Run the scan:**
   Execute `bash "$CYCLE_STATE/security/scan.sh"`.
   It scans:
   - The full git history across every branch on `origin` using `security/gitleaks.toml` and `security/gitleaks_baseline.json`;
   - All GitHub text changed since `security/last_scan` (issues, PRs, comments, review comments, PR reviews, releases);
   - Non-noreply email addresses and personal local paths.
   Redacted outputs are written to `$CYCLE_WORK/security/` (`git.json`, `gh.json`, `emails.txt`, `paths.txt`, `next_last_scan`).
2. **Triage every finding:**
   - **False positive:** clearly synthetic test fixtures, obvious placeholders (`PLACEHOLDER`, `sk-test-*`, `example.com`), commit/content hashes, or the editor's own secret-detection unit tests.
   - Add verified **git** false positives to `$CYCLE_STATE/security/gitleaks_baseline.json` using a `jq` merge deduplicated by `.Fingerprint`.
   - **When unsure, treat it as real.**
   - **Real finding:** any live-looking credential/token/key, OR personal details (real name, personal/work email, employer name, internal hostname, or personal machine path). Also skim newly collected files in `$CYCLE_WORK/security/gh/` for company names or internal hostnames.
3. **Handling real findings (CRITICAL):**
   - **NEVER print, echo, quote, or copy the secret value anywhere.**
   - **NEVER report a secret or personal-data leak in a public GitHub issue, comment, PR, release, or `digest_log.md`.**
   - Because this Antigravity scheduled task conversation is **private to the owner**, report real findings **prominently in your final Antigravity conversation response**, stating:
     - the kind of secret or personal data,
     - exact location (commit SHA + file/line, or GitHub issue/comment URL),
     - since when it has been exposed,
     - explicit call to action: **"Revoke or rotate it now."**
     - which stage caused it and a concrete rule/prevention change.
   - If leaked text sits in a public GitHub issue, PR body, comment, review, or release body, immediately edit that GitHub text to replace the sensitive portion with `[redacted by security review]`.
   - **Never** force-push, rewrite git history, or delete branches yourself.
4. **Verify defensive guards:**
   - Confirm `$CYCLE_STATE/security/pre-push` is installed in both `$CYCLE_REPO` and `$CYCLE_STATE` and `gitleaks` executes cleanly.
   - Check recent `digest_log.md` entries and merged PRs for any mention or use of `--no-verify`.
   - Check `.github/workflows/` on `origin/main`: if CI has no gitleaks secret-scanning job and no open issue already requests it, file one issue once: `"CI: scan every push and PR for secrets (gitleaks)"` (labelled `type:security`, `area:ci`, with cycle footer; no `priority:*`).
5. **Save watermark & log:**
   - Copy `$CYCLE_WORK/security/next_last_scan` to `$CYCLE_STATE/security/last_scan`.
   - Commit any changes to `security/last_scan` and `security/gitleaks_baseline.json` on `cycle-state` (with trailer `Generated-By: doc_editor agent cycle (Antigravity)`) and push.
   - Log 2–3 lines via `bash "$CYCLE_STATE/log.sh" "security"` containing **counts only** (never sensitive details).
