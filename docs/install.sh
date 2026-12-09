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
    echo "Unsupported OS: $OS (build from source with: cargo install --git https://github.com/$REPO.git)" >&2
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
VERSION="${ORBITA_VERSION:-latest}"

if [ "$VERSION" = "latest" ]; then
  URL="https://github.com/$REPO/releases/latest/download/$ARCHIVE"
else
  URL="https://github.com/$REPO/releases/download/$VERSION/$ARCHIVE"
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "Downloading Orbita ($ARCHIVE)..."
if ! curl -fsSL "$URL" -o "$TMP_DIR/$ARCHIVE"; then
  echo "Failed to download $URL" >&2
  echo "Fallback: cargo install --git https://github.com/$REPO.git" >&2
  exit 1
fi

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
