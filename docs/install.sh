#!/usr/bin/env sh
# Orbita (ob) 1-line installer — https://k-wrk.github.io/Orbita/
set -eu

REPO="k-wrk/Orbita"
INSTALL_DIR="${ORBITA_INSTALL_DIR:-$HOME/.local/bin}"

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Darwin) OS_NAME="macos" ;;
  Linux)  OS_NAME="linux" ;;
  *)
    echo "Unsupported OS: $OS (build from source with: cargo install --git https://github.com/$REPO.git orbita-cli)" >&2
    exit 1
    ;;
esac

case "$ARCH" in
  arm64|aarch64) ARCH_NAME="arm64" ;;
  x86_64|amd64)  ARCH_NAME="x64" ;;
  *)
    echo "Unsupported architecture: $ARCH" >&2
    exit 1
    ;;
esac

ARCHIVE="ob-${OS_NAME}-${ARCH_NAME}.tar.gz"
if [ "$OS_NAME" = "linux" ] && [ "$ARCH_NAME" = "x64" ]; then
  if ldd --version 2>&1 | grep -qi musl; then
    ARCHIVE="ob-linux-x64-musl.tar.gz"
  fi
fi
VERSION="${ORBITA_VERSION:-latest}"

if [ "$VERSION" = "latest" ]; then
  BASE_URL="https://github.com/$REPO/releases/latest/download"
else
  BASE_URL="https://github.com/$REPO/releases/download/$VERSION"
fi
URL="$BASE_URL/$ARCHIVE"
SUMS_URL="$BASE_URL/$ARCHIVE.sha256"

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "Downloading Orbita ($ARCHIVE)..."
if ! curl -fsSL --proto '=https' --tlsv1.2 "$URL" -o "$TMP_DIR/$ARCHIVE"; then
  echo "Failed to download $URL" >&2
  echo "Fallback: cargo install --git https://github.com/$REPO.git orbita-cli" >&2
  exit 1
fi

echo "Downloading checksum ($ARCHIVE.sha256)..."
if ! curl -fsSL --proto '=https' --tlsv1.2 "$SUMS_URL" -o "$TMP_DIR/$ARCHIVE.sha256"; then
  echo "Failed to download $SUMS_URL" >&2
  exit 1
fi

expected="$(awk '{ for (i = 1; i <= NF; i++) if ($i ~ /^[0-9a-fA-F]{64}$/ && length($i) == 64) { print $i; exit } }' "$TMP_DIR/$ARCHIVE.sha256" | tr '[:upper:]' '[:lower:]')"
if [ -z "$expected" ]; then
  echo "Could not read a SHA-256 checksum from $ARCHIVE.sha256." >&2
  exit 1
fi

if command -v sha256sum >/dev/null 2>&1; then
  actual="$(sha256sum "$TMP_DIR/$ARCHIVE" | awk '{print $1}')"
elif command -v shasum >/dev/null 2>&1; then
  actual="$(shasum -a 256 "$TMP_DIR/$ARCHIVE" | awk '{print $1}')"
elif command -v openssl >/dev/null 2>&1; then
  actual="$(openssl dgst -sha256 "$TMP_DIR/$ARCHIVE" | awk '{print $NF}')"
else
  echo "No SHA-256 tool (sha256sum, shasum, openssl) found; refusing to install unverified archive." >&2
  exit 1
fi

actual="$(printf '%s' "$actual" | tr '[:upper:]' '[:lower:]')"
if [ "$actual" != "$expected" ]; then
  echo "Checksum mismatch for $ARCHIVE: expected $expected, got $actual" >&2
  exit 1
fi
echo "Verified SHA-256: $actual"

mkdir -p "$INSTALL_DIR"
tar -xzf "$TMP_DIR/$ARCHIVE" -C "$TMP_DIR"
install -m 755 "$TMP_DIR/ob" "$INSTALL_DIR/ob"

echo "Installed ob to $INSTALL_DIR/ob"
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *)
    echo ""
    echo "Add this to your shell profile (~/.zshrc or ~/.bashrc):"
    echo "  export PATH=\"$INSTALL_DIR:\$PATH\""
    ;;
esac
"$INSTALL_DIR/ob" --version || true
