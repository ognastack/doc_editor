#!/usr/bin/env bash
# Nightly secrets & personal-data scan for the security stage.
# Scans full git history of all branches on origin, plus GitHub text
# (issues, PRs, comments, reviews, releases) updated since security/last_scan.
# Writes redacted reports to $CYCLE_WORK/security/; never prints secret values.
set -uo pipefail

R="ognastack/doc_editor"
REPO="${CYCLE_REPO:-$HOME/ognastack/doc_editor}"
STATE="${CYCLE_STATE:-$HOME/cycle_state}"
WORK="${CYCLE_WORK:-$HOME/cycle_work}"
BIN_DIR="${CYCLE_BIN:-$HOME/.local/bin}"
export PATH="$BIN_DIR:$PATH"

SEC="$STATE/security"
OUT="$WORK/security"
rm -rf "$OUT"
mkdir -p "$OUT/gh"

since="$(cat "$SEC/last_scan" 2>/dev/null || date -u -d '7 days ago' +%Y-%m-%dT%H:%M:%SZ)"
now="$(date -u +%Y-%m-%dT%H:%M:%SZ)"

git -C "$REPO" fetch -q origin '+refs/heads/*:refs/remotes/origin/*' || echo "WARN: git fetch failed"

base_args=()
if [ -f "$SEC/gitleaks_baseline.json" ]; then
  base_args=(--baseline-path "$SEC/gitleaks_baseline.json")
fi

# 1. Scan full git history across all fetched branches.
gitleaks git "$REPO" -c "$SEC/gitleaks.toml" --log-opts="--all" --redact --no-banner -l error \
  "${base_args[@]}" -f json -r "$OUT/git.json" || true
[ -f "$OUT/git.json" ] || echo '[]' > "$OUT/git.json"
echo "git: $(jq length "$OUT/git.json") new finding(s) across $(git -C "$REPO" rev-list --all --count) commits"

# 2. Fetch GitHub text changed since $since.
page() {
  local endpoint="$1"
  local p=1
  while :; do
    local sep='?'
    [[ "$endpoint" == *\?* ]] && sep='&'
    local resp
    resp="$(gh api "${endpoint}${sep}per_page=100&page=$p")" || return 0
    [ "$(jq length <<<"$resp")" -eq 0 ] && break
    echo "$resp"
    p=$((p + 1))
    [ "$p" -gt 30 ] && break
  done
}

dump() {
  local kind="$1"
  jq -r --arg d "$OUT/gh" --arg k "$kind" \
    '.[] | [($d + "/" + $k + "_" + ((.number // .id) | tostring) + ".md"), ((.title // .name // "") + "\n" + (.body // ""))] | @tsv' \
  | while IFS=$'\t' read -r file body; do
      printf '%b\n' "$body" >> "$file"
    done
}

page "repos/$R/issues?state=all&since=$since" | dump issue
page "repos/$R/issues/comments?since=$since" | dump comment
page "repos/$R/pulls/comments?since=$since" | dump review_comment
page "repos/$R/releases" | dump release

pr_nums="$(page "repos/$R/pulls?state=all&sort=updated&direction=desc" \
  | jq -r --arg s "$since" '.[] | select(.updated_at >= $s) | .number' | sort -u)"
for n in $pr_nums; do
  page "repos/$R/pulls/$n/reviews" | dump "review_pr${n}"
done

gh_count="$(find "$OUT/gh" -maxdepth 1 -type f | wc -l)"
echo "github: ${gh_count} text item(s) collected since $since"

gitleaks dir "$OUT/gh" -c "$SEC/gitleaks.toml" --redact --no-banner -l error \
  -f json -r "$OUT/gh.json" || true
[ -f "$OUT/gh.json" ] || echo '[]' > "$OUT/gh.json"
echo "github: $(jq length "$OUT/gh.json") finding(s)"

# 3. Check for unknown email addresses and non-sandbox home paths.
EMAIL_SAFE='@(users\.noreply\.github\.com|noreply\.github\.com|example\.(com|org|net)|localhost)|@[A-Za-z0-9.-]+\.example\b|\.(png|jpe?g|gif|svg|webp)\b'
: > "$OUT/emails.txt"
if [ "$gh_count" -gt 0 ]; then
  grep -rnoE '[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}' "$OUT/gh" \
    | grep -viE "$EMAIL_SAFE" >> "$OUT/emails.txt" || true
fi
git -C "$REPO" log --all -p --since="$since" \
  | grep -noE '^\+.*[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}' \
  | grep -viE "$EMAIL_SAFE" >> "$OUT/emails.txt" || true
echo "emails: $(wc -l < "$OUT/emails.txt") line(s) to check manually"

: > "$OUT/paths.txt"
if [ "$gh_count" -gt 0 ]; then
  grep -rnoP '(/Users/[A-Za-z0-9._-]+|/home/(?!antigravity\b|user\b|runner\b)[A-Za-z0-9._-]+|[A-Za-z]:\\Users\\[A-Za-z0-9._-]+)' "$OUT/gh" \
    >> "$OUT/paths.txt" 2>/dev/null || true
fi
echo "paths: $(wc -l < "$OUT/paths.txt") personal path line(s) to check manually"

echo "$now" > "$OUT/next_last_scan"
echo "report_dir: $OUT"
