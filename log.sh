#!/usr/bin/env bash
# Appends one UTC-timestamped entry to digest_log.md on the cycle-state branch
# and pushes with retries on concurrent updates.
#
# Usage:
#   bash "$CYCLE_STATE/log.sh" "<stage name>" <<'TXT'
#   - line one
#   - line two
#   TXT
set -euo pipefail

if [ $# -lt 1 ]; then
  echo "Usage: log.sh <stage name> (entry on stdin)" >&2
  exit 2
fi

stage="$1"
entry="$(cat)"
STATE="${CYCLE_STATE:-$HOME/cycle_state}"
BIN_DIR="${CYCLE_BIN:-$HOME/.local/bin}"
BRANCH="${CYCLE_BRANCH:-cycle-state}"
export PATH="$BIN_DIR:$PATH"

stamp="$(date -u +%Y-%m-%dT%H:%MZ)"
author_name="${CYCLE_GIT_NAME:-doc_editor cycle}"
author_email="${CYCLE_GIT_EMAIL:-234272464+ognastack@users.noreply.github.com}"

cd "$STATE"
for i in 1 2 3 4 5 6; do
  git fetch -q origin "$BRANCH"
  git reset -q --hard "origin/$BRANCH"
  printf '\n## %s %s\n%s\n' "$stamp" "$stage" "$entry" >> digest_log.md
  git add digest_log.md
  git -c user.name="$author_name" -c user.email="$author_email" \
    commit -q -m "log: $stage

Generated-By: doc_editor agent cycle (Antigravity)"
  if git push -q origin "HEAD:$BRANCH"; then
    echo "logged: $stage ($stamp)"
    exit 0
  fi
  sleep $((i * 3))
done

echo "log.sh: failed to push log entry after 6 attempts" >&2
exit 1
