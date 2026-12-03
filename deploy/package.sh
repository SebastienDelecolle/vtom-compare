#!/bin/bash
# Construit le paquet installable de vtom_compare : dist/vtom_compare-<version>-linux-x86_64.tar.gz
# (exécutable statique musl, config.toml initial, modèle de service systemd, installateur, README, licence).
#
# Usage : deploy/package.sh
# Prérequis : Rust avec la cible x86_64-unknown-linux-musl, build-essential, musl-tools.
set -euo pipefail
cd "$(dirname "$0")/.."
[ -f "$HOME/.cargo/env" ] && source "$HOME/.cargo/env"

VERSION=$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -n1)
NAME=vtom_compare-$VERSION-linux-x86_64
OUT=dist/$NAME

cargo build --release --target x86_64-unknown-linux-musl
BIN=target/x86_64-unknown-linux-musl/release/vtom_compare
[ "$("$BIN" version)" = "vtom_compare $VERSION" ] || { echo "version de l'exécutable inattendue" >&2; exit 1; }

rm -rf "$OUT" "$OUT.tar.gz"
mkdir -p "$OUT"
install -m 0755 "$BIN" "$OUT/vtom_compare"
install -m 0755 deploy/installer.sh "$OUT/install.sh"
install -m 0644 deploy/config.toml deploy/vtom_compare.service README.md LICENSE "$OUT/"
(cd "$OUT" && sha256sum vtom_compare install.sh config.toml vtom_compare.service README.md LICENSE > SHA256SUMS)

tar -C dist --owner=0 --group=0 -czf "$OUT.tar.gz" "$NAME"
(cd dist && sha256sum "$NAME.tar.gz" > "$NAME.tar.gz.sha256")
rm -rf "$OUT"
echo "Paquet : $OUT.tar.gz ($(du -h "$OUT.tar.gz" | cut -f1))"
cat "dist/$NAME.tar.gz.sha256"
