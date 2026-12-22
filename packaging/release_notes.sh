#!/bin/sh
# Write SHA256SUMS.txt next to the packages in <dir> and print the release notes: what is new (from CHANGELOG.md), and
# the hashes of the packages and of the programs inside them. Usage: release_notes.sh <dir>
set -eu

version=$(tr -d '\r' < Cargo.toml | sed -n 's/^version = "\(.*\)"/\1/p' | head -n 1)
news=$(tr -d '\r' < CHANGELOG.md | awk -v v="## $version" '/^## /{on = ($0 == v); next} on')
[ -n "$news" ] || { echo "CHANGELOG.md has no section for $version" >&2; exit 1; }

cd "$1"
rm -f SHA256SUMS.txt
sha256sum *.zip *.tar.gz > SHA256SUMS.txt
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
for f in *.zip; do unzip -q "$f" -d "$stage"; done
for f in *.tar.gz; do tar -xzf "$f" -C "$stage"; done

glibc=$(objdump -T "$stage"/*/rappy-server | grep -o 'GLIBC_[0-9.]*' | sort -Vu | tail -n 1 | cut -d_ -f2)
# Ubuntu 22.04 has 2.35 and Debian 12 has 2.36: a newer one here would shut them out.
[ "$(printf '%s\n' "$glibc" 2.35 | sort -V | tail -n 1)" = 2.35 ] || { echo "the Linux program needs glibc $glibc, above 2.35" >&2; exit 1; }

cat <<EOF
## What is new
$news

## Downloads

| System | Download | Start with |
|---|---|---|
| Windows 10 / 11 (64-bit) | the .zip | WINDOWS.md inside |
| Linux (x86_64, glibc $glibc or newer, systemd) | the .tar.gz | LINUX.md inside |

No game data is included: you supply your own quests and game data.

## SHA-256 hashes

| File | SHA-256 |
|---|---|
EOF
while read -r hash file; do echo "| \`$file\` | \`$hash\` |"; done < SHA256SUMS.txt
(cd "$stage" && find . -type f \( -name 'rappy-server' -o -name '*.exe' \) | sort | while read -r f; do
  echo "| \`$(basename "$f")\` (inside) | \`$(sha256sum < "$f" | cut -d' ' -f1)\` |"
done)
cat <<'EOF'

Check a download against `SHA256SUMS.txt`:

- Windows: `Get-FileHash <file>`
- Linux: `sha256sum -c --ignore-missing SHA256SUMS.txt`

GitHub Actions built these files from this tag's source.
EOF
