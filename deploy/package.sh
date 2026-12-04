#!/bin/bash
# Construit les paquets installables de vtom_compare dans dist/ :
#   musl   vtom_compare-<version>-linux-x86_64.tar.gz            exécutable statique, tout Linux x86_64
#   glibc  vtom_compare-<version>-linux-x86_64-glibc2.28.tar.gz  exécutable lié à la glibc (>= 2.28),
#                                                                 avec sa table de symboles
# Chaque paquet contient l'exécutable, config.toml initial, le modèle de service systemd,
# l'installateur, le README, la licence et SHA256SUMS.
#
# Usage : deploy/package.sh [musl|glibc|tout]   (défaut : tout)
# Prérequis : Rust, build-essential ; musl : cible x86_64-unknown-linux-musl et musl-tools ;
#             glibc : zig et cargo-zigbuild (cargo install --locked cargo-zigbuild).
set -euo pipefail
cd "$(dirname "$0")/.."
[ -f "$HOME/.cargo/env" ] && source "$HOME/.cargo/env"
export PATH="$HOME/.local/bin:$PATH"   # zig installé dans le compte

WHAT=${1:-tout}
case "$WHAT" in musl|glibc|tout) ;; *) sed -n 2,12p "$0"; exit 2 ;; esac
VERSION=$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -n1)
GLIBC=2.28
mkdir -p dist

# paquet <nom> <exécutable>
paquet() {
  local NAME=$1 BIN=$2 OUT=dist/$1
  [ "$("$BIN" version)" = "vtom_compare $VERSION" ] || { echo "version de l'exécutable inattendue" >&2; exit 1; }
  rm -rf "$OUT" "$OUT.tar.gz" "$OUT.tar.gz.sha256"
  mkdir -p "$OUT"
  install -m 0755 "$BIN" "$OUT/vtom_compare"
  install -m 0755 deploy/installer.sh "$OUT/install.sh"
  install -m 0644 deploy/config.toml deploy/vtom_compare.service README.md LICENSE "$OUT/"
  (cd "$OUT" && sha256sum vtom_compare install.sh config.toml vtom_compare.service README.md LICENSE > SHA256SUMS)
  tar -C dist --owner=0 --group=0 -czf "$OUT.tar.gz" "$NAME"
  (cd dist && sha256sum "$NAME.tar.gz" > "$NAME.tar.gz.sha256")
  rm -rf "$OUT"
  echo "Paquet : $OUT.tar.gz ($(du -h "$OUT.tar.gz" | cut -f1))"
}

if [ "$WHAT" != glibc ]; then
  cargo build --release --target x86_64-unknown-linux-musl
  paquet "vtom_compare-$VERSION-linux-x86_64" target/x86_64-unknown-linux-musl/release/vtom_compare
fi

if [ "$WHAT" != musl ]; then
  command -v zig >/dev/null || { echo "zig introuvable (voir README, Construire le paquet)" >&2; exit 1; }
  # Sans strip dans le profil : zig retirerait aussi les symboles. On ne retire ensuite que le débogage.
  CARGO_PROFILE_RELEASE_STRIP=none cargo zigbuild --release --target "x86_64-unknown-linux-gnu.$GLIBC"
  TMP=$(mktemp -d); trap 'rm -rf "$TMP"' EXIT
  objcopy --strip-debug target/x86_64-unknown-linux-gnu/release/vtom_compare "$TMP/vtom_compare"
  MAX=$(objdump -T "$TMP/vtom_compare" | grep -oE 'GLIBC_[0-9.]+' | sort -uV | tail -n1)
  [ "$MAX" = "GLIBC_$GLIBC" ] || [ "$(printf '%s\n' "$MAX" "GLIBC_$GLIBC" | sort -V | tail -n1)" = "GLIBC_$GLIBC" ] \
    || { echo "l'exécutable demande $MAX, au-delà de la glibc $GLIBC visée" >&2; exit 1; }
  paquet "vtom_compare-$VERSION-linux-x86_64-glibc$GLIBC" "$TMP/vtom_compare"
fi
(cd dist && cat ./*"$VERSION"*.sha256)
