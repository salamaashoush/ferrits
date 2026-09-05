#!/bin/sh
# Installs tsllvm from its GitHub releases.
#
#   curl -fsSL https://tsllvm.dev/install.sh | sh
#   curl -fsSL https://tsllvm.dev/install.sh | sh -s -- --version v0.1.0
#
# POSIX sh rather than bash, because the smallest container image a person
# pipes this into does not have bash. Everything it does is: work out the
# platform, fetch one tarball, check its digest, and put one binary on the
# path.
set -eu

REPO="salamaashoush/tsllvm"
VERSION="latest"
INSTALL_DIR="${TSLLVM_INSTALL:-$HOME/.tsllvm}"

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

# Both are quiet about a 404: this script says which target and tag was missed,
# which is more use than the transport's own wording.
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

name="tsllvm-$target"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

say "Fetching $name ($VERSION)"
fetch "$base/$name.tar.gz" "$tmp/$name.tar.gz" \
  || err "no build for $target at $VERSION; see https://github.com/$REPO/releases"

# The digest is published beside the tarball. A release without one is a
# release built before this script, so a missing digest is skipped rather than
# treated as a failure; a digest that is present and wrong is fatal.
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
mv "$tmp/$name/tsllvm" "$INSTALL_DIR/bin/tsllvm"
chmod +x "$INSTALL_DIR/bin/tsllvm"

say ""
say "tsllvm installed to $INSTALL_DIR/bin/tsllvm"
"$INSTALL_DIR/bin/tsllvm" --version || true

# The compiler emits LLVM IR and hands it to clang, which also compiles the C
# runtime it links in, so clang is a real dependency of building a program and
# not of installing the compiler. Saying so here beats a linker error later.
if ! command -v clang >/dev/null 2>&1; then
  say ""
  say "Note: clang was not found on PATH. tsllvm compiles through it, so"
  say "building a program needs one:"
  say "  Debian, Ubuntu   sudo apt install clang"
  say "  Fedora           sudo dnf install clang"
  say "  Arch             sudo pacman -S clang"
  say "  macOS            xcode-select --install"
  say "Set TSLLVM_CLANG to point at one somewhere else."
fi

case ":$PATH:" in
  *":$INSTALL_DIR/bin:"*) ;;
  *)
    say ""
    say "Add it to your PATH:"
    say "  export PATH=\"$INSTALL_DIR/bin:\$PATH\""
    ;;
esac

say ""
say "Then: tsllvm build app.ts --release -o app"
