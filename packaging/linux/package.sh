#!/bin/sh
# Build a Linux release archive: dist/rappy-server-<version>-linux-<arch>.tar.gz with the program, install.sh, the
# systemd service, the example config, LINUX.md, README and licences. No game data: quests and map files stay
# operator-supplied. Run from anywhere on Linux; CARGO_TARGET_DIR is honoured.
set -eu

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"
cargo build --release --locked -p rappy-server --bin rappy-server
target=${CARGO_TARGET_DIR:-$root/target}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
name="rappy-server-$version-linux-$(uname -m)"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

mkdir "$stage/$name"
cp "$target/release/rappy-server" packaging/linux/install.sh packaging/linux/rappy-server.service \
  packaging/linux/LINUX.md README.md LICENSE "$stage/$name/"
cp config/rappy.example.toml "$stage/$name/"
cp -r LICENSES "$stage/$name/"
python3 packaging/third_party_licenses.py "$(rustc -vV | sed -n 's/^host: //p')" "$stage/$name/LICENSES/third-party.txt"
chmod 0755 "$stage/$name/rappy-server" "$stage/$name/install.sh"

mkdir -p dist
tar -C "$stage" -czf "dist/$name.tar.gz" "$name"
echo "dist/$name.tar.gz"
