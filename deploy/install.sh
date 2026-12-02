#!/bin/bash
# Compile vtom_compare (binaire statique musl) et l'installe par SSH dans le répertoire DIR du serveur
# cible. Tout y appartient à vtom ; la configuration et data/ existants ne sont jamais écrasés.
#
# Usage : deploy/install.sh [hôte] [--daemon]
#   hôte      serveur cible (sinon HOST de deploy/install.local)
#   --daemon  pas de service systemd : le site est (re)lancé en arrière-plan par « ./vtom_compare start »
# deploy/install.local (facultatif, non versionné) : HOST=… et DIR=… (défaut /opt/vtom_compare)
# Accès SSH root par clé : la clé de la machine de compilation doit être autorisée sur la cible.
#
# Les commandes sous l'identité vtom passent par setpriv, sans session PAM : une session vtom
# (su, runuser…) déclencherait RemoveIPC à sa fermeture et casserait PostgreSQL de VTOM.
set -euo pipefail
HOST=
DIR=/opt/vtom_compare
LOCAL="$(dirname "$0")/install.local"
[ -f "$LOCAL" ] && source "$LOCAL"
MODE=systemd
for a in "$@"; do
  case "$a" in
    --daemon) MODE=daemon ;;
    -*) echo "option inconnue : $a" >&2; exit 2 ;;
    *) HOST=$a ;;
  esac
done
[ -n "$HOST" ] || { echo "hôte manquant : deploy/install.sh <hôte> [--daemon], ou HOST=… dans deploy/install.local" >&2; exit 2; }
SSH="ssh -o BatchMode=yes root@$HOST"
ASVTOM="cd $DIR && setpriv --reuid=vtom --regid=vtom --init-groups env HOME=/home/vtom ./vtom_compare"
cd "$(dirname "$0")/.."
source "$HOME/.cargo/env"
cargo build --release --target x86_64-unknown-linux-musl
BIN=target/x86_64-unknown-linux-musl/release/vtom_compare

# Exécutable à la racine, à côté de config.toml : on le lance depuis $DIR avec ./vtom_compare
$SSH "mkdir -p $DIR/data"
scp -q -o BatchMode=yes "$BIN" "root@$HOST:$DIR/vtom_compare.new"
if ! $SSH "test -f $DIR/config.toml"; then
  scp -q -o BatchMode=yes deploy/config.toml "root@$HOST:$DIR/config.toml"
  echo "Configuration initiale posée. Ajouter les serveurs VTOM (URL, clé API) depuis le site, onglet Serveurs."
fi

if [ "$MODE" = systemd ]; then
  # Modèle de service : @DIR@ remplacé par le répertoire d'installation
  sed "s#@DIR@#$DIR#g" deploy/vtom_compare.service | $SSH "cat > /etc/systemd/system/vtom_compare.service"
  $SSH "chmod 0755 $DIR/vtom_compare.new && mv $DIR/vtom_compare.new $DIR/vtom_compare && rm -rf $DIR/bin \
    && chmod 0644 /etc/systemd/system/vtom_compare.service \
    && chown -R vtom:vtom $DIR && chmod 0600 $DIR/config.toml \
    && systemctl daemon-reload && systemctl enable --quiet vtom_compare && systemctl restart vtom_compare \
    && systemctl --no-pager status vtom_compare | head -5"
else
  # Arrêt de l'ancienne version (si lancée par start), remplacement, relance en arrière-plan
  $SSH "if systemctl is-enabled --quiet vtom_compare 2>/dev/null; then echo 'service systemd présent : utiliser le mode par défaut' >&2; exit 1; fi \
    && chown -R vtom:vtom $DIR && chmod 0600 $DIR/config.toml \
    && { test ! -x $DIR/vtom_compare || ($ASVTOM stop) || true; } \
    && chmod 0755 $DIR/vtom_compare.new && mv $DIR/vtom_compare.new $DIR/vtom_compare && rm -rf $DIR/bin \
    && chown vtom:vtom $DIR/vtom_compare && $ASVTOM start"
fi
