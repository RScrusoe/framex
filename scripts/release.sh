#!/bin/sh
# Builds release archives for every platform from a Mac, into dist/.
# Needs: rustup targets (see below), zig and cargo-zigbuild (brew install zig cargo-zigbuild).
# Publish: gh release create vX.Y.Z dist/* --title vX.Y.Z --notes "..."
set -eu
cd "$(dirname "$0")/.."

mac_targets="aarch64-apple-darwin x86_64-apple-darwin"
# Linux pins glibc 2.17 so the binary runs on old distros too.
linux_targets="x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu"
windows_target="x86_64-pc-windows-gnu"
bundled_docs="README.md AGENT_GUIDE.md LICENSE-MIT LICENSE-APACHE THIRD_PARTY_LICENSES.md"

rm -rf dist && mkdir dist

package() {
  target="$1"
  binary="$2"
  folder="dist/framex-$target"
  mkdir "$folder"
  cp "target/$target/release/$binary" "$folder/"
  # shellcheck disable=SC2086 # word splitting of the doc list is intended
  cp $bundled_docs "$folder/"
  case "$binary" in
    *.exe) (cd dist && zip -qr "framex-$target.zip" "framex-$target") ;;
    *) tar -czf "dist/framex-$target.tar.gz" -C dist "framex-$target" ;;
  esac
  rm -rf "$folder"
}

for target in $mac_targets; do
  cargo build --release --target "$target"
  package "$target" framex
done
for target in $linux_targets; do
  cargo zigbuild --release --target "$target.2.17"
  package "$target" framex
done
cargo zigbuild --release --target "$windows_target"
package "$windows_target" framex.exe

(cd dist && shasum -a 256 framex-* > SHA256SUMS)
ls -l dist
