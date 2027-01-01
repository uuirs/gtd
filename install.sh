#!/bin/sh
set -eu

REPO="uuirs/gtd"
INSTALL_DIR=${GTD_INSTALL_DIR:-$HOME/.local/bin}

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Darwin)
    case "$ARCH" in
      arm64|aarch64) TARGET="aarch64-apple-darwin" ;;
      *)
        echo "error: unsupported macOS architecture: $ARCH" >&2
        exit 1
        ;;
    esac
    ;;
  Linux)
    case "$ARCH" in
      x86_64|amd64)  TARGET="x86_64-unknown-linux-musl" ;;
      arm64|aarch64) TARGET="aarch64-unknown-linux-gnu" ;;
      *)
        echo "error: unsupported Linux architecture: $ARCH" >&2
        exit 1
        ;;
    esac
    ;;
  *)
    echo "error: unsupported OS: $OS (install from source with 'cargo install gtd')" >&2
    exit 1
    ;;
esac

ARCHIVE="gtd-${TARGET}.tar.gz"
if [ -n "${GTD_VERSION:-}" ]; then
  BASE_URL="https://github.com/${REPO}/releases/download/${GTD_VERSION}"
else
  BASE_URL="https://github.com/${REPO}/releases/latest/download"
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT INT TERM

echo "Downloading ${ARCHIVE}..."
curl -fsSL "${BASE_URL}/${ARCHIVE}" -o "${TMP_DIR}/${ARCHIVE}"
curl -fsSL "${BASE_URL}/SHA256SUMS.txt" -o "${TMP_DIR}/SHA256SUMS.txt"

EXPECTED="$(awk -v file="$ARCHIVE" '$2 == file { print $1 }' "${TMP_DIR}/SHA256SUMS.txt")"
if [ -z "$EXPECTED" ]; then
  echo "error: checksum entry for ${ARCHIVE} not found in SHA256SUMS.txt" >&2
  exit 1
fi

if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL="$(sha256sum "${TMP_DIR}/${ARCHIVE}" | awk '{ print $1 }')"
elif command -v shasum >/dev/null 2>&1; then
  ACTUAL="$(shasum -a 256 "${TMP_DIR}/${ARCHIVE}" | awk '{ print $1 }')"
else
  echo "error: neither sha256sum nor shasum found to verify download" >&2
  exit 1
fi

if [ "$EXPECTED" != "$ACTUAL" ]; then
  echo "error: checksum mismatch for ${ARCHIVE}" >&2
  echo "  expected: $EXPECTED" >&2
  echo "  actual:   $ACTUAL" >&2
  exit 1
fi

tar -xzf "${TMP_DIR}/${ARCHIVE}" -C "$TMP_DIR"
mkdir -p "$INSTALL_DIR"
binary=$INSTALL_DIR/gtd
if [ -d "$binary" ] || [ -L "$binary" ]; then
  echo "error: refusing to replace a directory or symlink at $binary. Set GTD_INSTALL_DIR to another directory." >&2
  exit 1
fi
chmod 755 "${TMP_DIR}/gtd"
mv -f "${TMP_DIR}/gtd" "$binary"
version=$("$binary" --version)
echo "Installed $version at $binary"

NEED_PATH_HINT=0
check_path() {
  if [ -n "$2" ] && [ "$2" -ef "$binary" ]; then
    echo "OK: $1 finds $binary"
  else
    NEED_PATH_HINT=1
    echo "Warning: $1 resolves gtd to ${2:-nothing}." >&2
  fi
}

check_path "installer shell" "$(command -v gtd || :)"
for shell in bash zsh; do
  if command -v "$shell" >/dev/null 2>&1; then
    resolved=$(env -i HOME="$HOME" PATH="/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin" "$shell" -c 'command -v gtd' </dev/null || :)
    check_path "non-interactive $shell" "$resolved"
  fi
done

if [ "$NEED_PATH_HINT" -eq 1 ]; then
  cat >&2 <<EOF
Hint: add $INSTALL_DIR to PATH (for non-interactive zsh, use ~/.zshenv):
  export PATH="$INSTALL_DIR:\$PATH"
Or install system-wide into /usr/local/bin with sudo:
  curl -fsSL https://raw.githubusercontent.com/${REPO}/main/install.sh | sudo GTD_INSTALL_DIR=/usr/local/bin sh
EOF
fi
