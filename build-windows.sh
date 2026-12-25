#!/bin/sh
# Builds the two files to attach to a release, in dist/. Folder names from this
# computer are kept out of the exe.
set -e
cd "$(dirname "$0")"
RUSTFLAGS="--remap-path-prefix=$PWD=audiomixr --remap-path-prefix=$HOME=~" \
    cargo build --release --locked --target x86_64-pc-windows-gnu
mkdir -p dist
rm -f dist/audiomixr.exe
cp target/x86_64-pc-windows-gnu/release/audiomixr.exe dist/AudioMixr.exe
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sha256=$(shasum -a 256 dist/AudioMixr.exe | cut -d' ' -f1)
printf '{"version":"%s","sha256":"%s"}\n' "$version" "$sha256" > dist/latest.json
cat dist/latest.json
