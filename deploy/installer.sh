#!/bin/bash
# Installe ou met à jour vtom_compare à partir de ce paquet, sur la machine où il est lancé.
# Aucune compilation ni accès réseau : l'exécutable est statique (Linux x86_64).
#
# Usage (en root) : ./install.sh [RÉPERTOIRE] [--daemon] [--user COMPTE]
#   RÉPERTOIRE      répertoire d'installation (défaut : /opt/vtom_compare)
#   --daemon        sans service systemd : le site est géré par « ./vtom_compare start|stop »
#   --user COMPTE   compte propriétaire qui fait tourner le site (défaut : vtom, doit exister)
#
# Mise à jour : relancer la même commande avec le nouveau paquet. La configuration (config.toml)
# et les données (data/ : serveurs et clés API, équivalences, champs ignorés) ne sont jamais écrasées.
#
# Les commandes sous l'identité du compte passent par setpriv, sans session PAM : sur un serveur VTOM
# avec RemoveIPC=yes, fermer une session vtom (su, runuser…) casserait le PostgreSQL de VTOM.
set -euo pipefail

SRC=$(cd "$(dirname "$0")" && pwd)
DIR=/opt/vtom_compare
MODE=systemd
USR=vtom
while [ $# -gt 0 ]; do
  case "$1" in
    --daemon) MODE=daemon ;;
    --user) USR=${2:?--user demande un compte}; shift ;;
    -h|--help) sed -n 2,13p "$0"; exit 0 ;;
    -*) echo "option inconnue : $1" >&2; exit 2 ;;
    *) DIR=$1 ;;
  esac
  shift
done
case "$DIR" in /*) ;; *) echo "le répertoire doit être un chemin absolu : $DIR" >&2; exit 2 ;; esac

[ "$(id -u)" -eq 0 ] || { echo "à lancer en root" >&2; exit 1; }
id "$USR" >/dev/null 2>&1 || { echo "le compte $USR n'existe pas (option --user)" >&2; exit 1; }
[ "$(uname -m)" = x86_64 ] || { echo "paquet prévu pour Linux x86_64, machine : $(uname -m)" >&2; exit 1; }
GRP=$(id -gn "$USR")
UNIT=/etc/systemd/system/vtom_compare.service

echo "== Contrôle du paquet"
(cd "$SRC" && sha256sum -c --quiet SHA256SUMS) || { echo "paquet altéré (SHA256SUMS)" >&2; exit 1; }
if ! NEW=$("$SRC/vtom_compare" version 2>&1); then
  echo "l'exécutable de ce paquet ne peut pas tourner sur cette machine :" >&2
  echo "   $NEW" >&2
  echo "   paquet glibc : il faut une glibc >= 2.28 ($(ldd --version 2>/dev/null | head -n1 || echo 'glibc absente'))." >&2
  echo "   Prendre le paquet statique vtom_compare-<version>-linux-x86_64.tar.gz." >&2
  exit 1
fi
OLD=$([ -x "$DIR/vtom_compare" ] && "$DIR/vtom_compare" version 2>/dev/null || true)
echo "   $NEW -> $DIR ($MODE, compte $USR)${OLD:+ ; version en place : $OLD}"

as_user() { (cd "$DIR" && setpriv --reuid="$USR" --regid="$GRP" --init-groups env HOME="$(getent passwd "$USR" | cut -d: -f6)" ./vtom_compare "$@"); }

if [ "$MODE" = daemon ] && systemctl is-enabled --quiet vtom_compare 2>/dev/null; then
  echo "un service systemd vtom_compare est installé : relancer sans --daemon" >&2; exit 1
fi

echo "== Arrêt de la version en place"
if [ -f "$UNIT" ]; then
  systemctl stop vtom_compare 2>/dev/null || true; echo "   service arrêté"
elif [ -x "$DIR/vtom_compare" ]; then
  as_user stop 2>/dev/null && echo "   site arrêté" || echo "   aucun site lancé"
else
  echo "   nouvelle installation"
fi

echo "== Fichiers"
install -d -m 0755 -o "$USR" -g "$GRP" "$DIR"
install -d -m 0750 -o "$USR" -g "$GRP" "$DIR/data"
install -m 0755 -o "$USR" -g "$GRP" "$SRC/vtom_compare" "$DIR/vtom_compare.new"
mv -f "$DIR/vtom_compare.new" "$DIR/vtom_compare"
echo "   exécutable remplacé"
if [ -f "$DIR/config.toml" ]; then
  echo "   config.toml conservé"
else
  install -m 0600 -o "$USR" -g "$GRP" "$SRC/config.toml" "$DIR/config.toml"
  echo "   config.toml initial posé"
fi
chown -R "$USR:$GRP" "$DIR/data"; chmod 0600 "$DIR/config.toml"
[ -f "$DIR/data/servers.json" ] && chmod 0600 "$DIR/data/servers.json"
rm -rf "$DIR/bin"   # ancienne disposition (exécutable dans bin/)

echo "== Démarrage"
if [ "$MODE" = systemd ]; then
  sed -e "s#@DIR@#$DIR#g" -e "s#^User=.*#User=$USR#" -e "s#^Group=.*#Group=$GRP#" \
    "$SRC/vtom_compare.service" > "$UNIT"
  chmod 0644 "$UNIT"
  systemctl daemon-reload
  systemctl enable --quiet vtom_compare
  systemctl restart vtom_compare
  sleep 2
  systemctl is-active --quiet vtom_compare || { echo "le service ne démarre pas : journalctl -u vtom_compare" >&2; exit 1; }
  echo "   service vtom_compare actif (démarrage au boot)"
else
  as_user start
fi

LISTEN=$(grep -E '^\s*listen\s*=' "$DIR/config.toml" | sed -E 's/.*"(.*)".*/\1/' || true)
PORT=${LISTEN##*:}
echo "== Terminé : http://$(hostname -I | awk '{print $1}'):${PORT:-8090}"
[ -f "$DIR/data/servers.json" ] || echo "   Ajouter les serveurs VTOM (URL, clé API) depuis le site, onglet Serveurs."
