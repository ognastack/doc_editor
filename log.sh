#!/usr/bin/env bash
# Appends one entry to the shared digest log on the claude/cycle-state branch.
# Usage: bash /home/user/cycle_state/log.sh "<stage name>" <<'TXT'
#        - line one
#        - line two
#        TXT
# Run bootstrap.sh first. Retries when another stage pushed at the same moment.
set -euo pipefail
stage=$1
entry=$(cat)
STATE=/home/user/cycle_state
B=claude/cycle-state
stamp=$(date -u +%Y-%m-%dT%H:%MZ)
cd "$STATE"
for i in 1 2 3 4 5 6; do
  git fetch -q origin "$B"
  git reset -q --hard "origin/$B"
  printf '\n## %s %s\n%s\n' "$stamp" "$stage" "$entry" >> digest_log.md
  git add digest_log.md
  git -c user.name=Claude -c user.email=noreply@anthropic.com commit -q -m "log: $stage

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
Claude-Session: https://claude.ai/code/session_011dApqtjvdJPbm9zpPFcJjR"
  if git push -q origin "HEAD:$B" 2>/dev/null; then
    echo "logged: $stage"
    exit 0
  fi
  sleep $((i * 3))
done
echo "log.sh: could not push the log after 6 tries" >&2
exit 1
