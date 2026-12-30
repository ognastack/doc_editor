#!/usr/bin/env bash
# Prepares this container for a doc_editor cycle stage. Safe to run on every
# stage start: on a fresh container it clones the repo, installs the pinned
# toolchain and fetches the shared state; on a warm one it only refreshes.
set -euo pipefail
STATE=/home/user/cycle_state
REPO=/home/user/doc_editor
R=repos/ognastack/doc_editor
B=claude/cycle-state

mkdir -p "$STATE" /home/user/doc_editor_files/target

if [ ! -d "$REPO/.git" ]; then
  git clone -q https://github.com/ognastack/doc_editor "$REPO"
fi
git -C "$REPO" fetch -q origin main
git -C "$REPO" worktree prune

if ! rustup toolchain list | grep -q '^1\.99\.1'; then
  rustup toolchain install 1.99.1 --profile minimal -c rustfmt -c clippy
fi
if ! rustup target list --toolchain 1.99.1 --installed | grep -q '^wasm32-unknown-unknown$'; then
  rustup target add --toolchain 1.99.1 wasm32-unknown-unknown
fi

for f in agent_safety_rules.md digest_log.md; do
  gh api -H 'Accept: application/vnd.github.raw' "$R/contents/$f?ref=$B" > "$STATE/$f.tmp"
  mv "$STATE/$f.tmp" "$STATE/$f"
done

echo "ready: repo $REPO, state $STATE"
