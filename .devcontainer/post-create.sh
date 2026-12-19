#!/usr/bin/env bash
set -euo pipefail

REPO="BurhanKARADUMAN/detforge-studio"
ASSET="detforge-linux-x86_64.tar.gz"
URL="https://github.com/${REPO}/releases/latest/download/${ASSET}"
TMP_TAR="/tmp/${ASSET}"
TMP_DIR="/tmp/detforge-pkg-extract"

mkdir -p target/release

download_pkg() {
  rm -f "$TMP_TAR"
  if command -v gh >/dev/null 2>&1; then
    if gh release download --repo "$REPO" --pattern "$ASSET" --output "$TMP_TAR" --clobber 2>/dev/null; then
      return 0
    fi
  fi
  if command -v curl >/dev/null 2>&1; then
    if curl -fsSL --retry 2 --connect-timeout 15 -o "$TMP_TAR" "$URL"; then
      return 0
    fi
  fi
  return 1
}

if download_pkg; then
  rm -rf "$TMP_DIR"
  mkdir -p "$TMP_DIR"
  if tar -xzf "$TMP_TAR" -C "$TMP_DIR"; then
    for bin in df-server df-studio; do
      found="$(find "$TMP_DIR" -maxdepth 3 -type f -name "$bin" | head -n 1 || true)"
      if [ -n "$found" ]; then
        cp "$found" "target/release/$bin"
        chmod +x "target/release/$bin"
      fi
    done
    rm -rf "$TMP_DIR" "$TMP_TAR"
    if [ -x target/release/df-server ] || [ -x target/release/df-studio ]; then
      echo "Installed prebuilt Linux binaries from latest release (${ASSET})."
      exit 0
    fi
  fi
  rm -rf "$TMP_DIR" "$TMP_TAR"
fi

echo "Prebuilt Linux package unavailable; falling back to cargo build --release -p df-server -p df-cli..."
cargo build --release -p df-server -p df-cli
