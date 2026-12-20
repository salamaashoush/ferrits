#!/bin/sh
# Installs ferrits (self-contained compiler + prebuilt modular sysroot) from GitHub Releases.
#
#   curl -fsSL https://raw.githubusercontent.com/salamaashoush/ferrits/main/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/salamaashoush/ferrits/main/install.sh | sh -s -- --version v0.1.0
#
# POSIX sh rather than bash so minimal containers work out of the box.
# Installs a rustc-style toolchain tree under ~/.ferrits (bin/ferrits + lib/ferrits/)
# with embedded LLVM, LLD, and prebuilt runtime archives — no clang required.
set -eu

REPO="salamaashoush/ferrits"
VERSION="latest"
INSTALL_DIR="${FERRITS_INSTALL:-$HOME/.ferrits}"

say() { printf '%s\n' "$*"; }
err() { printf 'install: %s\n' "$*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || err "$1 is required and was not found"; }

while [ $# -gt 0 ]; do
  case "$1" in
    --version) VERSION="${2:-}"; [ -n "$VERSION" ] || err "--version needs a tag"; shift 2 ;;
    --dir) INSTALL_DIR="${2:-}"; [ -n "$INSTALL_DIR" ] || err "--dir needs a path"; shift 2 ;;
    -h|--help)
      say "usage: install.sh [--version <tag>] [--dir <path>]"
      exit 0 ;;
    *) err "unknown option $1" ;;
  esac
done

need uname
need mkdir
need tar

if command -v curl >/dev/null 2>&1; then
  fetch() { curl -fsSL "$1" -o "$2" 2>/dev/null; }
  fetch_stdout() { curl -fsSL "$1" 2>/dev/null; }
elif command -v wget >/dev/null 2>&1; then
  fetch() { wget -qO "$2" "$1" 2>/dev/null; }
  fetch_stdout() { wget -qO- "$1" 2>/dev/null; }
else
  err "curl or wget is required"
fi

os=$(uname -s)
arch=$(uname -m)
case "$os" in
  Linux) os=unknown-linux-gnu ;;
  Darwin) os=apple-darwin ;;
  *) err "unsupported operating system: $os" ;;
esac
case "$arch" in
  x86_64|amd64) arch=x86_64 ;;
  arm64|aarch64) arch=aarch64 ;;
  *) err "unsupported architecture: $arch" ;;
esac
target="${arch}-${os}"

if [ "$VERSION" = latest ]; then
  base="https://github.com/$REPO/releases/latest/download"
else
  base="https://github.com/$REPO/releases/download/$VERSION"
fi

name="ferrits-$target"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

say "Fetching $name ($VERSION)"
fetch "$base/$name.tar.gz" "$tmp/$name.tar.gz" \
  || err "no build for $target at $VERSION; see https://github.com/$REPO/releases"

if fetch_stdout "$base/$name.tar.gz.sha256" > "$tmp/want" 2>/dev/null && [ -s "$tmp/want" ]; then
  if command -v shasum >/dev/null 2>&1; then
    got=$(shasum -a 256 "$tmp/$name.tar.gz" | awk '{print $1}')
  elif command -v sha256sum >/dev/null 2>&1; then
    got=$(sha256sum "$tmp/$name.tar.gz" | awk '{print $1}')
  else
    got=""
  fi
  if [ -n "$got" ]; then
    want=$(tr -d ' \n' < "$tmp/want")
    [ "$got" = "$want" ] || err "checksum mismatch for $name.tar.gz"
    say "Checksum verified"
  fi
fi

tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
mkdir -p "$INSTALL_DIR/bin"

if [ -f "$tmp/$name/bin/ferrits" ]; then
  mv "$tmp/$name/bin/ferrits" "$INSTALL_DIR/bin/ferrits"
else
  mv "$tmp/$name/ferrits" "$INSTALL_DIR/bin/ferrits"
fi
chmod +x "$INSTALL_DIR/bin/ferrits"

if [ -d "$tmp/$name/lib/ferrits" ]; then
  rm -rf "$INSTALL_DIR/lib/ferrits"
  mkdir -p "$INSTALL_DIR/lib"
  mv "$tmp/$name/lib/ferrits" "$INSTALL_DIR/lib/ferrits"
fi

say ""
say "ferrits installed to $INSTALL_DIR/bin/ferrits"
"$INSTALL_DIR/bin/ferrits" --version || true

case ":$PATH:" in
  *":$INSTALL_DIR/bin:"*) ;;
  *)
    say ""
    say "Add it to your PATH:"
    say "  export PATH=\"$INSTALL_DIR/bin:\$PATH\""
    ;;
esac

say ""
say "Then: ferrits build app.ts --release -o app"
