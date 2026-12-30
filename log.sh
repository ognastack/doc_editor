#!/usr/bin/env bash
# Appends one entry to the shared digest log on the claude/cycle-state branch.
# Usage: log.sh "<stage name>" <<'TXT'
#        - line one
#        - line two
#        TXT
# Retries when another stage wrote at the same moment (the sha moved).
set -euo pipefail
stage=$1
entry=$(cat)
R=repos/ognastack/doc_editor
P=digest_log.md
B=claude/cycle-state
msg=$(printf 'log: %s\n\nCo-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>\nClaude-Session: https://claude.ai/code/session_011dApqtjvdJPbm9zpPFcJjR\n' "$stage")
tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
for i in 1 2 3 4 5 6; do
  sha=$(gh api "$R/contents/$P?ref=$B" --jq .sha)
  gh api -H 'Accept: application/vnd.github.raw' "$R/contents/$P?ref=$B" > "$tmp"
  printf '\n## %s %s\n%s\n' "$(date -u +%Y-%m-%dT%H:%MZ)" "$stage" "$entry" >> "$tmp"
  if base64 -w0 "$tmp" | jq -Rn --arg m "$msg" --arg b "$B" --arg s "$sha" \
       '{message:$m, branch:$b, sha:$s, content:input}' \
     | gh api -X PUT "$R/contents/$P" --input - >/dev/null 2>&1; then
    mkdir -p /home/user/cycle_state && cp "$tmp" /home/user/cycle_state/$P
    echo "logged: $stage"
    exit 0
  fi
  sleep $((i * 3))
done
echo "log.sh: could not write the log after 6 tries" >&2
exit 1
