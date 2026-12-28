#!/usr/bin/env bash
set -euo pipefail

# Usage: packaging/macos/package.sh <binary_path> <tag> <arch_label> <out_dir>
BINARY_PATH="${1:?missing binary path}"
TAG="${2:?missing release tag (e.g. v0.1.0)}"
ARCH_LABEL="${3:?missing arch label (e.g. arm64 or x86_64)}"
OUT_DIR="${4:?missing output dir}"

VERSION="${TAG#v}"
ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

APP_DIR="$WORK_DIR/Doc Editor.app"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources" "$OUT_DIR"
# The fonts built into the app are under the SIL Open Font License, which travels with them.
cp "$ROOT_DIR/crates/doc_ui/assets/fonts/inter/OFL.txt" "$APP_DIR/Contents/Resources/Inter-OFL.txt"
cp "$ROOT_DIR/crates/doc_ui/assets/fonts/jetbrains-mono/OFL.txt" "$APP_DIR/Contents/Resources/JetBrainsMono-OFL.txt"

cp "$BINARY_PATH" "$APP_DIR/Contents/MacOS/doc-editor"
chmod 755 "$APP_DIR/Contents/MacOS/doc-editor"
# The `doc` command (the editor API), built beside the app; its terminal puts it on PATH.
DOC_PATH="$(dirname "$BINARY_PATH")/doc"
[ -f "$DOC_PATH" ] || { echo "missing $DOC_PATH (build -p doc_cli)" >&2; exit 1; }
cp "$DOC_PATH" "$APP_DIR/Contents/MacOS/doc"
chmod 755 "$APP_DIR/Contents/MacOS/doc"

sed "s/__VERSION__/${VERSION}/g" "$ROOT_DIR/packaging/macos/Info.plist" > "$APP_DIR/Contents/Info.plist"

# Build multi-resolution AppIcon.icns from 1024x1024 PNG (all 1x & @2x PNG slots)
ICON_TMP="$WORK_DIR/icons"
mkdir -p "$ICON_TMP"
SRC_ICON="$ROOT_DIR/packaging/assets/icon.png"
for sz in 16 32 64 128 256 512 1024; do
  sips -z "$sz" "$sz" "$SRC_ICON" --out "$ICON_TMP/${sz}.png" >/dev/null
done
python3 - "$ICON_TMP" "$APP_DIR/Contents/Resources/AppIcon.icns" <<'PY'
import pathlib, struct, sys

icon_dir = pathlib.Path(sys.argv[1])
out_path = pathlib.Path(sys.argv[2])

# Standard Apple ICNS PNG chunk types (1x and @2x Retina slots)
SLOTS = [
    (b"icp4", 16),
    (b"icp5", 32),
    (b"icp6", 64),
    (b"ic07", 128),
    (b"ic08", 256),
    (b"ic09", 512),
    (b"ic10", 1024),
    (b"ic11", 32),
    (b"ic12", 64),
    (b"ic13", 256),
    (b"ic14", 512),
]

chunks = bytearray()
for tag, sz in SLOTS:
    data = (icon_dir / f"{sz}.png").read_bytes()
    chunks += tag + struct.pack(">I", len(data) + 8) + data

out_path.write_bytes(b"icns" + struct.pack(">I", len(chunks) + 8) + chunks)
PY

# Signing & notarization
#   MACOS_SIGNING_IDENTITY       "Developer ID Application: …" (else ad-hoc signing)
#   APPLE_ID / APPLE_TEAM_ID / APPLE_APP_SPECIFIC_PASSWORD   notarytool credentials (optional)
# Ad-hoc signed or un-notarized builds run locally but are blocked by Gatekeeper once downloaded.
SIGN_IDENTITY="${MACOS_SIGNING_IDENTITY:--}"
CAN_NOTARIZE=false
if [ "$SIGN_IDENTITY" != "-" ] && [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ] \
  && [ -n "${APPLE_APP_SPECIFIC_PASSWORD:-}" ]; then
  CAN_NOTARIZE=true
fi

notarize() {
  local artifact="$1" out status
  out="$(xcrun notarytool submit "$artifact" \
    --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --password "$APPLE_APP_SPECIFIC_PASSWORD" \
    --wait --output-format json)"
  echo "$out"
  status="$(python3 -c 'import json,sys; print(json.load(sys.stdin).get("status",""))' <<<"$out")"
  if [ "$status" != "Accepted" ]; then
    echo "::error::Notarization of $(basename "$artifact") failed (status: ${status:-unknown})"
    exit 1
  fi
}

# The helper is signed first, then the bundle (no `--deep`, which is deprecated for signing).
if [ "$SIGN_IDENTITY" = "-" ]; then
  codesign --force --sign - "$APP_DIR/Contents/MacOS/doc"
  codesign --force --sign - "$APP_DIR"
else
  codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$APP_DIR/Contents/MacOS/doc"
  codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$APP_DIR"
  codesign --verify --strict --verbose=2 "$APP_DIR"
  if [ "$CAN_NOTARIZE" = true ]; then
    # Notarize and staple the app itself so the .tar.gz distribution passes Gatekeeper offline.
    ditto -c -k --keepParent "$APP_DIR" "$WORK_DIR/notarize-app.zip"
    notarize "$WORK_DIR/notarize-app.zip"
    xcrun stapler staple "$APP_DIR"
  else
    echo "::warning::Signed with '$SIGN_IDENTITY' but notarization credentials are missing; downloads will be blocked by Gatekeeper."
  fi
fi

# 1. Portable tar.gz archive
TAR_STAGE="$WORK_DIR/tar_stage"
mkdir -p "$TAR_STAGE"
cp -R "$APP_DIR" "$TAR_STAGE/"
cp "$ROOT_DIR/README.md" "$ROOT_DIR/LICENSE" "$TAR_STAGE/"
TAR_PATH="$OUT_DIR/doc-editor-${TAG}-macos-${ARCH_LABEL}.tar.gz"
tar -czf "$TAR_PATH" -C "$TAR_STAGE" "Doc Editor.app" README.md LICENSE

# 2. Drag-to-Applications DMG disk image
DMG_STAGE="$WORK_DIR/dmg_stage"
mkdir -p "$DMG_STAGE"
cp -R "$APP_DIR" "$DMG_STAGE/"
ln -s /Applications "$DMG_STAGE/Applications"
DMG_PATH="$OUT_DIR/doc-editor-${TAG}-macos-${ARCH_LABEL}.dmg"
rm -f "$DMG_PATH"
hdiutil create \
  -volname "Doc Editor ${TAG}" \
  -srcfolder "$DMG_STAGE" \
  -ov \
  -format UDZO \
  "$DMG_PATH" >/dev/null

if [ "$SIGN_IDENTITY" != "-" ]; then
  codesign --force --timestamp --sign "$SIGN_IDENTITY" "$DMG_PATH"
  if [ "$CAN_NOTARIZE" = true ]; then
    notarize "$DMG_PATH"
    xcrun stapler staple "$DMG_PATH"
  fi
fi

echo "Packaged macOS artifacts:"
ls -lh "$TAR_PATH" "$DMG_PATH"
