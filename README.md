# vtom_compare

Service Web (Rust) qui compare deux référentiels Visual TOM, ou deux parties d'un même référentiel, via l'**API REST publique** (`X-API-KEY`), sans passer par le MCP. Exécutable unique et statique, lancé avec `./vtom_compare start` depuis son répertoire.

- Différences d'objets : environnements, applications, jobs (avec planning), liens, variables, ressources, agents, unités de soumission, queues, dates, calendriers, jours fériés, consignes, contextes, alarmes, utilisateurs, vues, jetons, icônes, serveurs d'application.
- Différences de position des noeuds et des légendes dans les graphes d'environnement (applications), d'application (jobs) et de vue.
- Application des positions d'un serveur vers l'autre (objet par objet, par sélection, par graphe ou en totalité), si l'objet existe des deux côtés.
- Équivalences de noms (ex : environnement `DEVELOPPEMENT` à gauche = `PRODUCTION` à droite), appliquées en cascade aux applications, jobs, variables et graphes.
- Choix d'un environnement à comparer (barre de périmètre en haut de page) : seul cet environnement est comparé, avec son contenu (applications, jobs, liens, variables, graphes) et les objets qui lui sont liés, face à son équivalent à droite (même nom ou équivalence). Objets liés : ceux que l'environnement, ses applications ou ses jobs désignent (date, queue, unité de soumission et ses agents, calendrier et ses jours fériés, utilisateur, ressources attendues ou citées en `{NOM}` dans un script ou un paramètre, contexte, consigne, alarme, vue…), en cascade, et les objets globaux qui citent l'environnement ou son contenu (alarmes, consignes…). Un objet lié d'un seul côté est comparé des deux. Sans choix, tous les environnements sont comparés.
- Comparaison d'un serveur avec lui-même : deux environnements (ou applications…) d'un même VTOM, reliés par une équivalence.
- Serveurs, équivalences et champs ignorés se gèrent depuis le site ; `config.toml` ne garde que des options techniques.

## Installation depuis le paquet

Deux paquets, au contenu et à l'installation identiques, ne diffèrent que par l'exécutable :

| Paquet | Exécutable | Fonctionne sur |
|---|---|---|
| `vtom_compare-<version>-linux-x86_64.tar.gz` | statique (musl), sans symboles | tout Linux x86_64, y compris Alpine |
| `vtom_compare-<version>-linux-x86_64-glibc2.28.tar.gz` | lié dynamiquement à la glibc, avec sa table de symboles | glibc ≥ 2.28 : RHEL / Rocky / Alma 8 et plus, Debian 10 et plus, Ubuntu 20.04 et plus |

Le paquet glibc ressemble à un programme Linux ordinaire : à préférer quand un outil de sécurité refuse l'exécutable statique. Il ne dépend que de la glibc (`libc`, `libm`, `libpthread`, `libdl`), pas d'OpenSSL. Sur une glibc trop ancienne, `install.sh` s'arrête sans rien modifier et renvoie vers le paquet statique.

Chaque paquet contient :

| Fichier | Rôle |
|---|---|
| `vtom_compare` | exécutable |
| `install.sh` | installation et mise à jour |
| `config.toml` | configuration initiale (posée seulement si absente) |
| `vtom_compare.service` | modèle de service systemd |
| `README.md`, `LICENSE` | ce document et la licence |
| `SHA256SUMS` | empreintes, contrôlées par `install.sh` |

En root, sur le serveur :

```bash
tar -xzf vtom_compare-1.0.0-linux-x86_64.tar.gz
cd vtom_compare-1.0.0-linux-x86_64
./install.sh /opt/vtom_compare              # avec service systemd (démarrage au boot)
./install.sh /opt/vtom_compare --daemon     # sans systemd : ./vtom_compare start|stop
```

| Option | Effet |
|---|---|
| `RÉPERTOIRE` | répertoire d'installation (défaut `/opt/vtom_compare`) |
| `--daemon` | pas de service systemd ; le site est lancé par `./vtom_compare start` |
| `--user COMPTE` | compte propriétaire qui fait tourner le site (défaut `vtom`, doit exister) |

`install.sh` arrête la version en place, remplace l'exécutable, pose `config.toml` s'il n'existe pas, met tout le répertoire au compte choisi (`config.toml` et `data/servers.json` en 0600), installe le service systemd (ou lance le site en arrière-plan) et affiche l'adresse du site. Au premier lancement, ajouter les serveurs VTOM depuis l'onglet **Serveurs**.

**Mise à jour** : même commande avec le nouveau paquet. `config.toml` et `data/` (serveurs et clés API, équivalences, champs ignorés) ne sont jamais écrasés. `./vtom_compare version` donne la version installée.

Les commandes sous le compte du site passent par `setpriv`, sans session : voir la remarque sur `RemoveIPC` plus bas.

### Construire le paquet

Sur la machine de compilation (prérequis ci-dessous) :

```bash
deploy/package.sh            # les deux paquets
deploy/package.sh musl       # paquet statique seul
deploy/package.sh glibc      # paquet glibc seul
```

Les paquets et leurs empreintes (`.tar.gz.sha256`) sont écrits dans `dist/` (non versionné). La version est celle de `Cargo.toml` : l'augmenter avant de construire une nouvelle version.

Le paquet glibc est compilé avec [`cargo-zigbuild`](https://github.com/rust-cross/cargo-zigbuild), qui vise la glibc 2.28 quelle que soit celle de la machine de compilation. `package.sh` vérifie que l'exécutable ne demande pas de version plus récente. Prérequis supplémentaires : [zig](https://ziglang.org/download/) dans le `PATH` (ou dans `~/.local/bin`) et `cargo install --locked cargo-zigbuild`. Le profil de compilation retire les symboles (`strip = true`) ; pour ce paquet, `package.sh` le désactive et ne retire ensuite que les informations de débogage (`objcopy --strip-debug`).

## Compilation

Prérequis : Rust (rustup) avec la cible `x86_64-unknown-linux-musl`, et les paquets `build-essential`, `musl-tools`.

```bash
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
```

L'exécutable est `target/x86_64-unknown-linux-musl/release/vtom_compare`. Il est statique (musl, TLS rustls, page Web intégrée) : il tourne sur tout Linux x86_64 sans dépendance.

## Installation manuelle

Sans le paquet : copier l'exécutable et `deploy/config.toml` dans un même répertoire (ex : `/opt/vtom_compare`), puis lancer `./vtom_compare start` depuis ce répertoire.

| Élément | Emplacement (relatif au répertoire d'installation) |
|---|---|
| Exécutable | `vtom_compare`, à côté de `config.toml` |
| Configuration | `config.toml` (0600) : options techniques, toutes en commentaire avec leur valeur par défaut |
| Champs ignorés | `data/ignore_fields.json` |
| Serveurs et clés API | `data/servers.json` (0600) |
| Équivalences | `data/equivalences/<gauche>__<droite>.json` |
| Service systemd (facultatif) | `deploy/vtom_compare.service` : seul `data/` est accessible en écriture |

Le site écoute par défaut sur le port 8090 (`listen` dans `config.toml`).

### Résolution des chemins

| Chemin | Ordre de résolution |
|---|---|
| Configuration | `--config FICHIER`, puis `$VTOM_COMPARE_CONFIG`, puis le premier existant de `<rép. du binaire>/config.toml`, `<rép. du binaire>/../config.toml`, `./config.toml` |
| Données | `--data-dir REP`, puis `$VTOM_COMPARE_DATA_DIR`, puis `data_dir` de la configuration (relatif = par rapport au répertoire de la configuration), puis `<rép. de la configuration>/data` |

Le chemin retenu est écrit au démarrage dans le journal. Une disposition avec l'exécutable dans `bin/` reste reconnue (`bin/../config.toml`).

### Déploiement par SSH

`deploy/install.sh` compile, puis installe par SSH (accès root par clé) sans écraser la configuration ni `data/`. Tout le répertoire d'installation appartient au compte `vtom`.

```bash
deploy/install.sh <hôte>            # avec service systemd
deploy/install.sh <hôte> --daemon   # sans systemd : relance par ./vtom_compare stop / start
```

Le répertoire cible vaut `/opt/vtom_compare` par défaut. L'hôte et le répertoire peuvent être fixés dans `deploy/install.local` (non versionné) :

```bash
HOST=serveur-vtom.example
DIR=/opt/vtom_compare
```

## Lancer et arrêter le site

Depuis le répertoire d'installation, en tant que `vtom` :

| Commande | Effet |
|---|---|
| `./vtom_compare start` | lance le site en arrière-plan (détaché du terminal, il survit à la fermeture de la session) et affiche son adresse |
| `./vtom_compare stop` | l'arrête proprement |
| `./vtom_compare restart` | arrêt puis relance |
| `./vtom_compare status` | indique s'il tourne, son PID et son adresse (code 0), ou qu'il est arrêté (code 3) |
| `./vtom_compare check` | teste l'accès API aux deux serveurs comparés |
| `./vtom_compare run` | le lance au premier plan (Ctrl+C pour arrêter) ; c'est ce que fait le service systemd |
| `./vtom_compare version` | affiche la version |
| `./vtom_compare` ou `help` | affiche l'aide |

En arrière-plan, le PID est dans `data/vtom_compare.pid` et le journal (heure locale) dans `data/vtom_compare.log`. Une seule instance à la fois : `start` signale celle qui tourne déjà. Un site lancé par systemd se gère avec `systemctl start|stop|status vtom_compare` (root) ; `status` le reconnaît et `stop` renvoie vers systemctl. Journal du service : `journalctl -u vtom_compare -f`.

> Sur un serveur VTOM où systemd-logind a `RemoveIPC=yes`, fermer une session `vtom` (connexion, `su vtom`) efface la mémoire partagée du PostgreSQL de VTOM. Préférer systemd, ou lancer en root sans session : `setpriv --reuid=vtom --regid=vtom --init-groups ./vtom_compare start`.

Si le site est installé dans l'arborescence de VTOM, le sortir avant une mise à jour de VTOM.

## Serveurs comparés

L'onglet **Serveurs** du site gère la liste des serveurs VTOM (nom, URL de l'API publique, clé API ; ajout, modification, test de connexion, suppression).

- Stockage : `data/servers.json` (droits 0600). Les clés API ne sont jamais renvoyées au navigateur ; à la modification, une clé laissée vide est conservée.
- La paire comparée (gauche = référence, droite) se choisit dans la barre de périmètre en haut de page. Changer de paire vide la photographie et relance la lecture.
- **Un serveur peut être comparé à lui-même** (même serveur à gauche et à droite), par exemple pour comparer deux environnements d'un même VTOM. Seuls les objets couverts par une équivalence sont alors comparés : avec l'équivalence d'environnement `DEV` ⇄ `PROD`, l'environnement `DEV` (gauche) est comparé à `PROD` (droite), avec leurs applications, jobs, variables et graphes ; le reste du serveur est laissé de côté. Le serveur n'est lu qu'une fois. Un bandeau le rappelle en haut des pages, et propose d'ajouter une équivalence s'il n'y en a pas.
- Équivalences propres à chaque paire : `data/equivalences/<gauche>__<droite>.json`.
- Premier démarrage sans `servers.json` : liste vide, les serveurs s'ajoutent depuis l'onglet Serveurs.
- Un serveur de la paire courante ne peut pas être supprimé.

Le site permet d'enregistrer des clés API : activer `[web_auth]` dans `config.toml` si le site est accessible au-delà des administrateurs.

## Utilisation du site

La charte s'inspire de l'interface Visual TOM : barre latérale bleu marine (recherche et navigation), fil d'Ariane suivi de la barre de périmètre, cases à cocher et fenêtres de confirmation propres au site, thème clair par défaut (Clair / Sombre / Auto en bas à droite, mémorisé dans le navigateur).

**Navigation** : l'onglet et le graphe ouvert figurent dans l'adresse (`#objects`, `#graphs/app|ENV/APP|ENV2/APP`…). Les boutons Précédent / Suivant du navigateur parcourent les écrans du site, et l'adresse d'un graphe peut être rechargée, partagée ou mise en favori.

**Barre de périmètre** (en haut de page)

- **Paire comparée** : un menu pour choisir le serveur de gauche et celui de droite (le même serveur peut être choisi des deux côtés), ⇄ pour inverser ; le changement ne s'applique qu'avec « Comparer », car il relance la lecture.
- **Environnement** : tous les environnements, ou un seul, avec son équivalent à droite ; s'applique immédiatement, sans relire les serveurs.
- **Actualiser** : relit les deux serveurs.
- **⤓ Excel** : exporte la comparaison du périmètre courant (paire et environnement) dans un classeur `.xlsx` : *Synthèse* (comptes par type), *Objets* (un objet par ligne avec son état, filtrable ; colonne *Périmètre* contenu/lié si un environnement est choisi), *Différences* (un champ par ligne, valeurs gauche/droite), *Graphes* (noeuds déplacés ou présents d'un seul côté) et *Erreurs* le cas échéant.

**Barre latérale** : recherche de tout objet ou graphe, quel que soit son état (identique, différent, présent d'un seul côté) ; un clic ouvre l'objet ou le graphe.

| Onglet | Contenu |
|---|---|
| Synthèse | Par type : nombre d'objets sur chaque serveur, de différents et de présents d'un seul côté ; par genre de graphe : noeuds déplacés ou présents d'un seul côté. Avec un environnement choisi : son contenu, puis les objets qui lui sont liés, nommés un par un avec leur état. |
| Objets | Par type, un tableau : une ligne par objet avec son état (différent, seulement à gauche, seulement à droite ; identique lors d'une recherche) et les champs en écart. Une ligne « différent » se déplie en tableau champ par champ, avec un bouton **Ignorer** par champ ; un objet présent d'un seul côté propose « Associer à… » pour déclarer une équivalence. Les champs portent un libellé en français ; le chemin JSON n'apparaît qu'en info-bulle. |
| Coordonnées graphiques | Arborescence environnement › ses applications, avec le nombre de noeuds déplacés ou présents d'un seul côté. Un graphe présent d'un seul côté est listé mais ne s'ouvre pas (rien à comparer). Dans le graphe d'un environnement, un clic sur une application ouvre son graphe (jobs, légendes) ; « ‹ Environnement » et le fil d'Ariane y ramènent. |
| Équivalences | Correspondances de noms entre les deux serveurs, propres à la paire comparée ; les listes proposent tous les objets de chaque côté |
| Champs ignorés | Champs exclus de la comparaison, par type d'objet, avec un commentaire. « + Ajouter » fait choisir le type d'objet, puis le champ dans une liste : tous les champs présents dans les objets de ce type sur les deux serveurs, en arbre (libellé en français, chemin en petit), avec une recherche ; un champ absent de la liste peut être saisi par son chemin. Ignorer un champ ignore aussi ce qu'il contient (ex. tout le planning d'un job). Stockés dans `data/ignore_fields.json`, communs à toutes les paires. |
| Serveurs | Liste des serveurs VTOM (voir ci-dessus) |

**Appliquer des positions** (détail d'un graphe) : le schéma superpose les deux serveurs (cadre plein à gauche, pointillé à droite, trait = déplacement). Il est à échelle fixe, comme dans VTOM (1 unité = 1 pixel, zone minimale 900 × 260 centrée) : les objets gardent la même taille quel que soit leur nombre, et seul un graphe plus large que la page est réduit. Les boutons d'une ligne appliquent la position de cet objet **sans confirmation** ; « Sélection … » (cases cochées ; la case d'en-tête coche ou décoche tout et affiche un tiret quand la sélection est partielle) et « Tout appliquer … » demandent une confirmation qui liste les objets concernés.

## Appariement

- Objets : par clé `ENV`, `ENV/APP`, `ENV/APP/JOB`, `PORTEUR#VARIABLE`, ou `NOM` pour les objets globaux, après traduction par les équivalences.
- Noeuds de graphe : applications et jobs par nom ; légendes par identifiant de noeud, puis par texte identique.
- Champs ignorés : clés (`name`, `environment`, `application`) et les champs de l'onglet Champs ignorés. Au premier démarrage, `data/ignore_fields.json` reprend une éventuelle section `[ignore_fields]` de `config.toml` (sinon `dates.value`).

## API JSON

`GET /api/status`, `POST /api/refresh`, `GET /api/report`, `GET /api/export.xlsx`, `GET|PUT /api/equivalences`, `POST /api/apply`, `GET|POST /api/servers`, `PUT|DELETE /api/servers/{id}`, `POST /api/servers/test`, `PUT /api/pair`, `PUT /api/env`, `GET|PUT /api/ignore`, `GET /api/fields` (champs connus par type), `GET /api/keys` (objets de chaque côté)
(`{"direction":"l2r"|"r2l","graphs":[{"kind":"env|app|view","left_key":"…","right_key":"…","idents":[…]}]}`).

## Limite de l'API VTOM 8.1.1b

Dès 2 appels simultanés sur un même serveur, l'API laisse des requêtes sans réponse. D'où `concurrency = 1` et 2 nouvelles tentatives par lecture après `timeout_secs` (20 s). Les deux serveurs sont lus en parallèle l'un de l'autre.

## Licence

Apache 2.0 : voir [LICENSE](LICENSE).
