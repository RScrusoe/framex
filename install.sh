#!/bin/sh
# Installs the latest framex release binary. Usage:
#   curl -fsSL https://raw.githubusercontent.com/RScrusoe/framex/main/install.sh | sh
# Set FRAMEX_INSTALL_DIR to choose the folder (default: ~/.local/bin).
set -eu

repository="RScrusoe/framex"
install_dir="${FRAMEX_INSTALL_DIR:-$HOME/.local/bin}"

case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) target="aarch64-apple-darwin" ;;
  Darwin-x86_64) target="x86_64-apple-darwin" ;;
  Linux-x86_64) target="x86_64-unknown-linux-gnu" ;;
  Linux-aarch64 | Linux-arm64) target="aarch64-unknown-linux-gnu" ;;
  *)
    echo "framex: no prebuilt binary for $(uname -s) $(uname -m)." >&2
    echo "Build from source instead: cargo install --git https://github.com/$repository" >&2
    exit 1
    ;;
esac

url="https://github.com/$repository/releases/latest/download/framex-$target.tar.gz"
work_dir="$(mktemp -d)"
trap 'rm -rf "$work_dir"' EXIT

echo "framex: downloading $url"
curl -fsSL "$url" -o "$work_dir/framex.tar.gz"
tar -xzf "$work_dir/framex.tar.gz" -C "$work_dir"
mkdir -p "$install_dir"
mv "$work_dir/framex-$target/framex" "$install_dir/framex"
chmod +x "$install_dir/framex"
echo "framex: installed $("$install_dir/framex" --version) to $install_dir/framex"

case ":$PATH:" in
  *":$install_dir:"*) ;;
  *) echo "framex: add $install_dir to your PATH, e.g. export PATH=\"$install_dir:\$PATH\"" >&2 ;;
esac
if ! command -v ffmpeg >/dev/null 2>&1; then
  echo "framex: ffmpeg is required; install it (macOS: brew install ffmpeg, Debian/Ubuntu: sudo apt install ffmpeg)" >&2
fi
