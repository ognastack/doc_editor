#!/usr/bin/env bash
# Prepares this container for a doc_editor cycle stage. Safe to run at every
# stage start: on a fresh container it clones the repo and the state branch and
# installs the pinned toolchain; on a warm one it only refreshes.
set -euo pipefail
STATE=/home/user/cycle_state
REPO=/home/user/doc_editor
URL=https://github.com/ognastack/doc_editor
B=claude/cycle-state

mkdir -p /home/user/doc_editor_files/target /home/user/cycle_work

if [ ! -d "$REPO/.git" ]; then
  git clone -q "$URL" "$REPO"
fi
git -C "$REPO" fetch -q origin main
git -C "$REPO" worktree prune

if [ ! -d "$STATE/.git" ]; then
  rm -rf "$STATE"
  git clone -q --single-branch -b "$B" "$URL" "$STATE"
else
  git -C "$STATE" fetch -q origin "$B"
  git -C "$STATE" reset -q --hard "origin/$B"
fi

if ! rustup toolchain list | grep -q '^1\.99\.1'; then
  rustup toolchain install 1.99.1 --profile minimal -c rustfmt -c clippy
fi
if ! rustup target list --toolchain 1.99.1 --installed | grep -q '^wasm32-unknown-unknown$'; then
  rustup target add --toolchain 1.99.1 wasm32-unknown-unknown
fi

echo "ready: repo $REPO, state $STATE (log: $STATE/digest_log.md, rules: $STATE/agent_safety_rules.md), work files: /home/user/cycle_work"
