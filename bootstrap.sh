#!/usr/bin/env bash
# Prepares an Antigravity VM for a doc_editor autonomous cycle stage.
# Idempotent and safe to run at the start of every stage.
#
# Usage:
#   bash bootstrap.sh [--rust] [--audit]
#
# Environment overrides:
#   CYCLE_REPO   (default: $HOME/ognastack/doc_editor)
#   CYCLE_STATE  (default: $HOME/cycle_state)
#   CYCLE_WORK   (default: $HOME/cycle_work)
#   CYCLE_BIN    (default: $HOME/.local/bin)
#   CYCLE_BRANCH (default: cycle-state)
set -euo pipefail

NEED_RUST=0
NEED_AUDIT=0
for arg in "$@"; do
  case "$arg" in
    --rust)  NEED_RUST=1 ;;
    --audit) NEED_AUDIT=1 ;;
    *) echo "bootstrap.sh: unknown flag: $arg" >&2; exit 2 ;;
  esac
done

REPO="${CYCLE_REPO:-$HOME/ognastack/doc_editor}"
STATE="${CYCLE_STATE:-$HOME/cycle_state}"
WORK="${CYCLE_WORK:-$HOME/cycle_work}"
BIN_DIR="${CYCLE_BIN:-$HOME/.local/bin}"
BRANCH="${CYCLE_BRANCH:-cycle-state}"
URL="${CYCLE_URL:-https://github.com/ognastack/doc_editor.git}"

GITLEAKS_VER="8.30.1"
CARGO_AUDIT_VER="0.23.0"

mkdir -p "$BIN_DIR" "$WORK"
export PATH="$BIN_DIR:$PATH"

# Verify GitHub CLI authentication and ensure git credential helper is configured.
if ! gh auth status >/dev/null 2>&1; then
  echo "bootstrap.sh: gh is not authenticated; cannot access GitHub." >&2
  exit 1
fi

# Ensure main repo checkout exists and main ref is fresh.
if [ ! -d "$REPO/.git" ]; then
  mkdir -p "$(dirname "$REPO")"
  git clone -q --branch main "$URL" "$REPO"
fi
git -C "$REPO" fetch -q origin main
git -C "$REPO" worktree prune

# Ensure cycle-state checkout exists and is synced to origin/$BRANCH.
if [ "${CYCLE_SKIP_STATE_PULL:-0}" != "1" ]; then
  if [ ! -d "$STATE/.git" ]; then
    rm -rf "$STATE"
    git clone -q --single-branch -b "$BRANCH" "$URL" "$STATE"
  else
    git -C "$STATE" fetch -q origin "$BRANCH"
    git -C "$STATE" reset -q --hard "origin/$BRANCH"
  fi
fi

# Install pinned gitleaks binary (verified against release checksums).
have_gitleaks=0
if command -v gitleaks >/dev/null 2>&1; then
  if gitleaks version 2>/dev/null | grep -q "$GITLEAKS_VER"; then
    have_gitleaks=1
  fi
fi
if [ "$have_gitleaks" -eq 0 ]; then
  tmp_gl="$(mktemp -d)"
  trap 'rm -rf "$tmp_gl"' EXIT
  base="https://github.com/gitleaks/gitleaks/releases/download/v${GITLEAKS_VER}"
  tarball="gitleaks_${GITLEAKS_VER}_linux_x64.tar.gz"
  curl -fsSL "$base/$tarball" -o "$tmp_gl/$tarball"
  curl -fsSL "$base/gitleaks_${GITLEAKS_VER}_checksums.txt" -o "$tmp_gl/checksums.txt"
  (cd "$tmp_gl" && grep "  ${tarball}$" checksums.txt | sha256sum -c - >/dev/null)
  tar -xzf "$tmp_gl/$tarball" -C "$tmp_gl" gitleaks
  install -m 755 "$tmp_gl/gitleaks" "$BIN_DIR/gitleaks"
  rm -rf "$tmp_gl"
  trap - EXIT
fi

# Install gitleaks pre-push hook into both repo and state clones.
for g in "$REPO" "$STATE"; do
  if [ -d "$g/.git" ] || [ -f "$g/.git" ]; then
    hooks_dir="$(git -C "$g" rev-parse --path-format=absolute --git-common-dir)/hooks"
    mkdir -p "$hooks_dir"
    install -m 755 "$STATE/security/pre-push" "$hooks_dir/pre-push"
  fi
done

# Optional Rust setup (matches CI's stable toolchain + wasm32 target).
if [ "$NEED_RUST" -eq 1 ]; then
  if ! rustup target list --installed | grep -q '^wasm32-unknown-unknown$'; then
    rustup target add wasm32-unknown-unknown
  fi
fi

# Optional cargo-audit prebuilt binary for dependency security audits.
if [ "$NEED_AUDIT" -eq 1 ]; then
  if ! command -v cargo-audit >/dev/null 2>&1; then
    tmp_ca="$(mktemp -d)"
    trap 'rm -rf "$tmp_ca"' EXIT
    ca_url="https://github.com/rustsec/rustsec/releases/download/cargo-audit/v${CARGO_AUDIT_VER}/cargo-audit-x86_64-unknown-linux-musl-v${CARGO_AUDIT_VER}.tgz"
    curl -fsSL "$ca_url" -o "$tmp_ca/cargo-audit.tgz"
    tar -xzf "$tmp_ca/cargo-audit.tgz" -C "$tmp_ca"
    ca_bin="$(find "$tmp_ca" -type f -name cargo-audit | head -n 1)"
    install -m 755 "$ca_bin" "$BIN_DIR/cargo-audit"
    rm -rf "$tmp_ca"
    trap - EXIT
  fi
fi

echo "ready: repo=$REPO state=$STATE work=$WORK bin=$BIN_DIR gitleaks=$(gitleaks version 2>/dev/null || echo unknown)"
