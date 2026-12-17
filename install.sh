#!/usr/bin/env sh
# Installer for Orbita.
#
# The archive is verified against the SHA-256 published alongside it in the
# GitHub release before anything is extracted or executed, and the extracted
# binary must be a regular file (not a symlink or a device node).
set -eu

REPO="k-wrk/Orbita"
INSTALL_DIR="${ORBITA_INSTALL_DIR:-$HOME/.local/bin}"

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Linux)  OS_TAG="linux" ;;
  Darwin) OS_TAG="macos" ;;
  *)
    echo "Unsupported OS: $OS. Use 'cargo install --git https://github.com/$REPO.git orbita-cli' instead." >&2
    exit 1
    ;;
esac

case "$ARCH" in
  x86_64|amd64)  ARCH_TAG="x64" ;;
  arm64|aarch64) ARCH_TAG="arm64" ;;
  *)
    echo "Unsupported architecture: $ARCH." >&2
    exit 1
    ;;
esac

ASSET="ob-${OS_TAG}-${ARCH_TAG}.tar.gz"
if [ "$OS_TAG" = "linux" ] && [ "$ARCH_TAG" = "x64" ]; then
  if ldd --version 2>&1 | grep -qi musl; then
    ASSET="ob-linux-x64-musl.tar.gz"
  fi
fi
VERSION="${ORBITA_VERSION:-latest}"

if [ "$VERSION" = "latest" ]; then
  BASE_URL="https://github.com/${REPO}/releases/latest/download"
else
  BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
fi
URL="${BASE_URL}/${ASSET}"
SUMS_URL="${BASE_URL}/${ASSET}.sha256"

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

# --- download -------------------------------------------------------------
echo "Downloading Orbita (${ASSET}) from ${URL}..."
curl -fsSL --proto '=https' --tlsv1.2 "$URL" -o "$TMP_DIR/$ASSET"

echo "Downloading the checksum from ${SUMS_URL}..."
curl -fsSL --proto '=https' --tlsv1.2 "$SUMS_URL" -o "$TMP_DIR/$ASSET.sha256"

# --- verify ---------------------------------------------------------------
# The release publishes "<sha256>  <filename>". Accept either `sha256sum` or
# `shasum -a 256`, and fall back to `openssl` when neither is available.
verify_checksum() {
  file="$1"
  sums="$2"

  expected="$(awk '{ for (i = 1; i <= NF; i++) if ($i ~ /^[0-9a-fA-F]{64}$/ && length($i) == 64) { print $i; exit } }' "$sums" | tr '[:upper:]' '[:lower:]')"
  if [ -z "$expected" ]; then
    echo "Could not read a SHA-256 checksum from ${sums}." >&2
    return 1
  fi

  if command -v sha256sum >/dev/null 2>&1; then
    actual="$(sha256sum "$file" | awk '{print $1}')"
  elif command -v shasum >/dev/null 2>&1; then
    actual="$(shasum -a 256 "$file" | awk '{print $1}')"
  elif command -v openssl >/dev/null 2>&1; then
    actual="$(openssl dgst -sha256 "$file" | awk '{print $NF}')"
  else
    echo "No sha256sum, shasum or openssl available to verify the download." >&2
    return 1
  fi

  actual="$(printf '%s' "$actual" | tr '[:upper:]' '[:lower:]')"
  if [ "$actual" != "$expected" ]; then
    echo "Checksum mismatch for ${ASSET}." >&2
    echo "  expected: ${expected}" >&2
    echo "  actual:   ${actual}" >&2
    echo "The download was corrupted or tampered with; nothing was installed." >&2
    return 1
  fi
  echo "Verified SHA-256 ${actual}"
}

verify_checksum "$TMP_DIR/$ASSET" "$TMP_DIR/$ASSET.sha256"

# --- extract ---------------------------------------------------------------
# Extract into a dedicated directory so a stray path in the archive cannot
# write outside it.
EXTRACT_DIR="$TMP_DIR/extract"
mkdir -p "$EXTRACT_DIR"
tar -xzf "$TMP_DIR/$ASSET" -C "$EXTRACT_DIR"

if [ ! -f "$EXTRACT_DIR/ob" ] || [ -L "$EXTRACT_DIR/ob" ]; then
  echo "The archive did not contain a regular 'ob' file." >&2
  exit 1
fi

# --- install ---------------------------------------------------------------
mkdir -p "$INSTALL_DIR"
# Remove the destination first: `mv` across filesystems is not atomic, and an
# existing symlink at the destination would otherwise be followed.
rm -f "$INSTALL_DIR/ob"
cp "$EXTRACT_DIR/ob" "$INSTALL_DIR/ob"
chmod 755 "$INSTALL_DIR/ob"

echo ""
echo "Installed Orbita to ${INSTALL_DIR}/ob"
if ! command -v ob >/dev/null 2>&1; then
  echo "Add ${INSTALL_DIR} to your PATH:"
  echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
fi
"${INSTALL_DIR}/ob" --version
