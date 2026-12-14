#!/bin/sh
# SpiderLily single-curl installer.
#
#   curl -fsSL https://raw.githubusercontent.com/steamed-p0tato/spiderlily/main/install.sh | sh
#
# Env overrides:
#   REPO                 GitHub repo (default: steamed-p0tato/spiderlily)
#   SPIDERLILY_VERSION   release tag to install (default: latest release)
#   SPIDERLILY_INSTALL_DIR install directory (default: ~/.local/bin)
set -eu

REPO="${REPO:-steamed-p0tato/spiderlily}"
INSTALL_DIR="${SPIDERLILY_INSTALL_DIR:-$HOME/.local/bin}"
BIN="lily"

die() {
  echo "install: error: $1" >&2
  exit 1
}

need() {
  command -v "$1" >/dev/null 2>&1 || die "required command not found: $1"
}

need curl
if command -v sha256sum >/dev/null 2>&1; then
  SHA256="sha256sum"
elif command -v shasum >/dev/null 2>&1; then
  SHA256="shasum -a 256"
else
  die "need sha256sum or shasum to verify the download"
fi
need tar
need mktemp
need grep
need cut

OS="$(uname -s)"
ARCH="$(uname -m)"
case "$OS" in
  Linux) TARGET_OS="unknown-linux-musl" ;;
  Darwin) TARGET_OS="apple-darwin" ;;
  *) die "unsupported OS: $OS (only Linux and macOS are supported)" ;;
esac
case "$ARCH" in
  x86_64 | amd64) TARGET_ARCH="x86_64" ;;
  arm64 | aarch64) TARGET_ARCH="aarch64" ;;
  *) die "unsupported architecture: $ARCH (only x86_64 and aarch64 are supported)" ;;
esac
TARGET="${TARGET_ARCH}-${TARGET_OS}"

if [ -z "${SPIDERLILY_VERSION:-}" ]; then
  echo "install: resolving latest release of $REPO ..."
  TAG="$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest" | grep '"tag_name":' | cut -d'"' -f4)"
  [ -n "$TAG" ] || die "could not determine the latest release tag"
else
  TAG="$SPIDERLILY_VERSION"
fi

TARBALL="lily-${TARGET}.tar.gz"
BASE_URL="https://github.com/$REPO/releases/download/$TAG"

TMPDIR="$(mktemp -d)"
trap 'rm -rf "$TMPDIR"' EXIT INT TERM

echo "install: downloading $TARBALL ($TAG) ..."
curl -fsSL --retry 3 -o "$TMPDIR/$TARBALL" "$BASE_URL/$TARBALL" \
  || die "download failed: $BASE_URL/$TARBALL"
curl -fsSL --retry 3 -o "$TMPDIR/checksums.txt" "$BASE_URL/checksums.txt" \
  || die "download failed: $BASE_URL/checksums.txt"

echo "install: verifying checksum ..."
(cd "$TMPDIR" && grep "  $TARBALL\$" checksums.txt | $SHA256 -c -) \
  || die "checksum verification failed for $TARBALL"

echo "install: extracting to $INSTALL_DIR ..."
mkdir -p "$INSTALL_DIR"
tar -xzf "$TMPDIR/$TARBALL" -C "$TMPDIR"
[ -f "$TMPDIR/$BIN" ] || die "archive did not contain $BIN"
mv "$TMPDIR/$BIN" "$INSTALL_DIR/$BIN"
chmod +x "$INSTALL_DIR/$BIN"

echo "install: SpiderLily $TAG installed to $INSTALL_DIR/$BIN"
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *)
    echo "install: note: $INSTALL_DIR is not in your PATH."
    echo "install: add it with:  export PATH=\"\$HOME/.local/bin:\$PATH\""
    ;;
esac
"$INSTALL_DIR/$BIN" -p "hello" >/dev/null 2>&1 \
  && echo "install: smoke test passed (try: $BIN)" \
  || echo "install: warning: smoke test failed; run '$INSTALL_DIR/$BIN' to investigate"
