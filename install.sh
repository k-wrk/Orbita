#!/usr/bin/env sh
set -eu

REPO="k-wrk/Orbita"
INSTALL_DIR="${ORBITA_INSTALL_DIR:-$HOME/.local/bin}"

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Linux)  OS_TAG="linux" ;;
  Darwin) OS_TAG="macos" ;;
  *)
    echo "Unsupported OS: $OS. Use 'cargo install --git https://github.com/$REPO.git' instead." >&2
    exit 1
    ;;
esac

case "$ARCH" in
  x86_64|amd64)  ARCH_TAG="x86_64" ;;
  arm64|aarch64) ARCH_TAG="aarch64" ;;
  *)
    echo "Unsupported architecture: $ARCH." >&2
    exit 1
    ;;
esac

ASSET="ob-${OS_TAG}-${ARCH_TAG}.tar.gz"
VERSION="${ORBITA_VERSION:-latest}"

if [ "$VERSION" = "latest" ]; then
  URL="https://github.com/${REPO}/releases/latest/download/${ASSET}"
else
  URL="https://github.com/${REPO}/releases/download/${VERSION}/${ASSET}"
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "Downloading Orbita (${ASSET}) from ${URL}..."
curl -fsSL "$URL" -o "$TMP_DIR/$ASSET"
tar -xzf "$TMP_DIR/$ASSET" -C "$TMP_DIR"

mkdir -p "$INSTALL_DIR"
mv "$TMP_DIR/ob" "$INSTALL_DIR/ob"
chmod +x "$INSTALL_DIR/ob"

echo ""
echo "Installed Orbita to ${INSTALL_DIR}/ob"
if ! command -v ob >/dev/null 2>&1; then
  echo "Add ${INSTALL_DIR} to your PATH:"
  echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
fi
"${INSTALL_DIR}/ob" --version
