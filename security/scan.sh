#!/usr/bin/env bash
# Nightly secrets scan for the security stage. Scans the whole git history of
# every branch, and the GitHub text (issues, PRs, comments, reviews, releases)
# changed since the last scan. Writes findings to /home/user/cycle_work/security/.
# Prints redacted findings only; never prints a secret.
set -uo pipefail
R=ognastack/doc_editor
REPO=/home/user/doc_editor
SEC=/home/user/cycle_state/security
OUT=/home/user/cycle_work/security
rm -rf "$OUT"; mkdir -p "$OUT/gh"
since=$(cat "$SEC/last_scan" 2>/dev/null || date -u -d '7 days ago' +%Y-%m-%dT%H:%M:%SZ)
now=$(date -u +%Y-%m-%dT%H:%M:%SZ)

git -C "$REPO" fetch -q origin '+refs/heads/*:refs/remotes/origin/*' || echo "WARN: fetch failed"
gitleaks git "$REPO" -c "$SEC/gitleaks.toml" --log-opts="--all" --redact --no-banner -l error \
  --baseline-path "$SEC/gitleaks_baseline.json" -f json -r "$OUT/git.json"
echo "git: $(jq length "$OUT/git.json") new finding(s) in $(git -C "$REPO" rev-list --all --count) commits"

page() { local p=1; while :; do local r; r=$(gh api "$1${1/*\?*/&}per_page=100&page=$p") || return; [ "$(jq length <<<"$r")" = 0 ] && break; echo "$r"; p=$((p+1)); [ $p -gt 30 ] && break; done; }
dump() { jq -r --arg d "$OUT/gh" --arg k "$2" '.[] | [($d+"/"+$k+"_"+(.number // .id|tostring)+".md"), ((.title // .name // "")+"\n"+(.body // ""))] | @tsv' \
  | while IFS=$'\t' read -r f b; do printf '%b\n' "$b" >> "$f"; done; }
page "repos/$R/issues?state=all&since=$since&" | dump - issue
page "repos/$R/issues/comments?since=$since&" | dump - comment
page "repos/$R/pulls/comments?since=$since&" | dump - review_comment
page "repos/$R/releases?" | dump - release
for n in $(page "repos/$R/pulls?state=all&sort=updated&direction=desc&" | jq -r --arg s "$since" '.[]|select(.updated_at>=$s)|.number'); do
  page "repos/$R/pulls/$n/reviews?" | dump - "review_pr$n"
done
echo "github: $(ls "$OUT/gh" | wc -l) text item(s) changed since $since"
gitleaks dir "$OUT/gh" -c "$SEC/gitleaks.toml" --redact --no-banner -l error -f json -r "$OUT/gh.json"
echo "github: $(jq length "$OUT/gh.json") finding(s)"

# Email addresses and home paths that are not known-safe (personal-data check).
grep -rnoE '[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}' "$OUT/gh" \
  | grep -viE '@(anthropic\.com|users\.noreply\.github\.com|example\.(com|org)|localhost)|@[A-Za-z0-9.-]+\.example\b|\.(png|jpe?g|gif|svg|webp)\b' > "$OUT/emails.txt" || true
git -C "$REPO" log --all -p --since="$since" | grep -noE '^\+.*[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}' \
  | grep -viE '@(anthropic\.com|users\.noreply\.github\.com|example\.(com|org)|localhost)|@[A-Za-z0-9.-]+\.example\b|\.(png|jpe?g|gif|svg|webp)\b' >> "$OUT/emails.txt" || true
echo "emails: $(wc -l < "$OUT/emails.txt") line(s) to check by hand"
echo "$now" > "$OUT/next_last_scan"
