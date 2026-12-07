#!/bin/sh
# Install or update termpost.
#
#   curl -fsSL https://raw.githubusercontent.com/matthewgson/termpost/main/install.sh | sh
#
# On Apple Silicon this downloads the latest release binary. On Intel Macs
# (or if the download fails) it builds from source with cargo instead.
# Installs to ~/.local/bin unless TERMPOST_DIR is set.

set -eu

REPO="matthewgson/termpost"
DIR="${TERMPOST_DIR:-$HOME/.local/bin}"

say() { printf '%s\n' "$*"; }
die() { printf 'termpost install: %s\n' "$*" >&2; exit 1; }

[ "$(uname -s)" = "Darwin" ] || die "termpost runs on macOS only (it uses Apple Mail and Calendar)."

from_source() {
    if ! command -v cargo >/dev/null 2>&1; then
        die "building from source needs Rust. Install it with
  curl https://sh.rustup.rs -sSf | sh
and the Xcode command line tools with
  xcode-select --install
then run this installer again."
    fi
    command -v swiftc >/dev/null 2>&1 || die "building needs the Xcode command line tools: run  xcode-select --install"
    say "Building termpost from source (takes a minute or two)..."
    ROOT=$(mktemp -d)
    cargo install --locked --git "https://github.com/$REPO" --root "$ROOT"
    mkdir -p "$DIR"
    mv -f "$ROOT/bin/termpost" "$DIR/termpost"
    rm -rf "$ROOT"
    BIN="$DIR/termpost"
}

BIN=""
if [ "$(uname -m)" = "arm64" ]; then
    TAG=$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n 1) || TAG=""
    if [ -n "$TAG" ]; then
        VER="${TAG#v}"
        URL="https://github.com/$REPO/releases/download/$TAG/termpost-$VER-arm64-apple-darwin.tar.gz"
        TMP=$(mktemp -d)
        trap 'rm -rf "$TMP"' EXIT
        say "Downloading termpost ${VER}..."
        if curl -fsSL "$URL" -o "$TMP/t.tar.gz" && tar -xzf "$TMP/t.tar.gz" -C "$TMP"; then
            mkdir -p "$DIR"
            mv -f "$TMP/termpost" "$DIR/termpost"
            chmod +x "$DIR/termpost"
            xattr -d com.apple.quarantine "$DIR/termpost" 2>/dev/null || true
            BIN="$DIR/termpost"
        else
            say "Download failed; building from source instead."
        fi
    fi
fi
[ -n "$BIN" ] || from_source

say ""
say "Installed $("$BIN" --version 2>/dev/null || echo termpost) to $BIN"

case ":$PATH:" in
    *":$DIR:"*) ;;
    *)
        say ""
        say "$DIR is not on your PATH. Add it with:"
        say "  echo 'export PATH=\"$DIR:\$PATH\"' >> ~/.zshrc && source ~/.zshrc"
        ;;
esac

say ""
say "Next:"
say "  termpost demo   try it on made-up mail first (no permissions needed)"
say "  termpost        open your own mail. macOS will ask for Full Disk Access"
say "                  for your terminal (System Settings > Privacy & Security),"
say "                  Calendars, and permission to control Mail."
say ""
say "Run the same command again any time to update."
