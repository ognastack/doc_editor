#!/usr/bin/env bash
set -euo pipefail

# Usage: packaging/linux/package.sh <binary_path> <tag> <arch_label> <deb_arch> <out_dir>
# The `doc` command (the editor API) is taken from beside <binary_path>.
BINARY_PATH="${1:?missing binary path}"
TAG="${2:?missing release tag (e.g. v0.1.0)}"
ARCH_LABEL="${3:?missing arch label (e.g. x86_64 or arm64)}"
DEB_ARCH="${4:?missing debian arch (e.g. amd64 or arm64)}"
OUT_DIR="${5:?missing output dir}"

VERSION="${TAG#v}"
# Debian sorts pre-release versions properly when '-' is replaced with '~'
DEB_VERSION="${VERSION//-/\~}"
ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
DOC_PATH="$(dirname "$BINARY_PATH")/doc"
[ -f "$DOC_PATH" ] || { echo "missing $DOC_PATH (build -p doc_cli)" >&2; exit 1; }
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

mkdir -p "$OUT_DIR"

# 1. Portable tar.gz archive
STAGE_NAME="doc-editor-${TAG}-linux-${ARCH_LABEL}"
TAR_STAGE="$WORK_DIR/$STAGE_NAME"
mkdir -p "$TAR_STAGE"
cp "$BINARY_PATH" "$TAR_STAGE/doc-editor"
chmod 755 "$TAR_STAGE/doc-editor"
cp "$DOC_PATH" "$TAR_STAGE/doc"
chmod 755 "$TAR_STAGE/doc"
cp "$ROOT_DIR/packaging/linux/doc-editor.desktop" "$TAR_STAGE/"
cp "$ROOT_DIR/packaging/assets/icon.svg" "$TAR_STAGE/doc-editor.svg"
cp "$ROOT_DIR/README.md" "$ROOT_DIR/LICENSE" "$TAR_STAGE/"
# The fonts built into the app are under the SIL Open Font License, which travels with them.
mkdir -p "$TAR_STAGE/fonts"
cp "$ROOT_DIR/crates/doc_ui/assets/fonts/inter/OFL.txt" "$TAR_STAGE/fonts/Inter-OFL.txt"
cp "$ROOT_DIR/crates/doc_ui/assets/fonts/jetbrains-mono/OFL.txt" "$TAR_STAGE/fonts/JetBrainsMono-OFL.txt"

TAR_PATH="$OUT_DIR/${STAGE_NAME}.tar.gz"
tar -czf "$TAR_PATH" -C "$WORK_DIR" "$STAGE_NAME"

# 2. Debian/Ubuntu .deb package
DEB_ROOT="$WORK_DIR/deb_pkg"
mkdir -p \
  "$DEB_ROOT/DEBIAN" \
  "$DEB_ROOT/usr/bin" \
  "$DEB_ROOT/usr/lib/doc-editor" \
  "$DEB_ROOT/usr/share/applications" \
  "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps" \
  "$DEB_ROOT/usr/share/doc/doc-editor"

cp "$BINARY_PATH" "$DEB_ROOT/usr/bin/doc-editor"
chmod 755 "$DEB_ROOT/usr/bin/doc-editor"
# Not in /usr/bin: the editor's terminal puts it on PATH; a generic name stays off everyone's.
cp "$DOC_PATH" "$DEB_ROOT/usr/lib/doc-editor/doc"
chmod 755 "$DEB_ROOT/usr/lib/doc-editor/doc"
cp "$ROOT_DIR/packaging/linux/doc-editor.desktop" "$DEB_ROOT/usr/share/applications/doc-editor.desktop"
cp "$ROOT_DIR/packaging/assets/icon.svg" "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps/doc-editor.svg"
cp "$ROOT_DIR/LICENSE" "$DEB_ROOT/usr/share/doc/doc-editor/copyright"
cp "$ROOT_DIR/crates/doc_ui/assets/fonts/inter/OFL.txt" "$DEB_ROOT/usr/share/doc/doc-editor/Inter-OFL.txt"
cp "$ROOT_DIR/crates/doc_ui/assets/fonts/jetbrains-mono/OFL.txt" "$DEB_ROOT/usr/share/doc/doc-editor/JetBrainsMono-OFL.txt"

INSTALLED_KB="$(du -sk "$DEB_ROOT/usr" | cut -f1)"
cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: doc-editor
Version: ${DEB_VERSION}
Section: editors
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_KB}
Maintainer: Doc Editor Contributors
Recommends: libxkbcommon0, libwayland-client0, libvulkan1
Description: Native GPU-rendered Obsidian-style Markdown editor
 Local-first Markdown note editor built in Rust with anomalyco/rune featuring
 live side-by-side preview, wikilinks, backlinks, Mermaid diagrams, LaTeX math,
 and instant vault search.
EOF

DEB_PATH="$OUT_DIR/doc-editor_${DEB_VERSION}_${DEB_ARCH}.deb"
dpkg-deb --build --root-owner-group "$DEB_ROOT" "$DEB_PATH" >/dev/null

echo "Packaged Linux artifacts:"
ls -lh "$TAR_PATH" "$DEB_PATH"
