#!/bin/sh
# Builds static programs that run on every distribution, and packs them with
# install.sh into dist/. Needs: rustup target add x86_64-unknown-linux-musl
set -eu
cd "$(dirname "$0")/.."
target=x86_64-unknown-linux-musl
# No version in the name, so that the link to the latest release never changes.
name=hidedgpu-x86_64-linux
cargo build --release --locked --target $target
mkdir -p "dist/$name/bin"
cp target/$target/release/hidedgpu target/$target/release/hidedgpu-helper "dist/$name/bin/"
cp -r install.sh uninstall.sh README.md LICENSE data shell contrib docs "dist/$name/"
tar -C dist --owner=0 --group=0 -czf "dist/$name.tar.gz" "$name"
(cd dist && sha256sum "$name.tar.gz" >"$name.tar.gz.sha256")
echo "dist/$name.tar.gz"
