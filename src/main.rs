mod compare;
mod config;
mod daemon;
mod export;
mod ignore;
mod servers;
mod snapshot;
mod vtom;
mod web;

use anyhow::{Context, Result};
use std::path::PathBuf;
use std::sync::Arc;

/// Variable d'environnement donnant le fichier de configuration
const ENV_CONFIG: &str = "VTOM_COMPARE_CONFIG";
/// Variable d'environnement donnant le répertoire des données
const ENV_DATA_DIR: &str = "VTOM_COMPARE_DATA_DIR";

/// Aide : sur la sortie standard (code 0) si demandée ou sans commande, sur l'erreur (code 2) si les arguments sont faux
fn usage_to(ok: bool) -> ! {
    let txt = format!(
        "vtom_compare {} — comparaison de deux référentiels Visual TOM\n\n\
         Usage : ./vtom_compare COMMANDE [--config FICHIER] [--data-dir REP]\n\n\
         Commandes :\n\
         \x20 start             lance le site en arrière-plan (journal : <données>/vtom_compare.log)\n\
         \x20 stop              arrête le site lancé par start\n\
         \x20 restart           stop puis start\n\
         \x20 status            indique si le site tourne (code 0) ou non (code 3)\n\
         \x20 check             teste l'accès API aux deux serveurs comparés\n\
         \x20 run               lance le site au premier plan (Ctrl+C pour arrêter ; mode du service systemd)\n\
         \x20 version           affiche la version\n\
         \x20 help              affiche cette aide\n\n\
         Options :\n\
         \x20 --config FICHIER  configuration TOML. À défaut : ${ENV_CONFIG}, sinon le premier\n\
         \x20                   trouvé de <rep. du binaire>/config.toml, <rep. du binaire>/../config.toml,\n\
         \x20                   ./config.toml\n\
         \x20 --data-dir REP    répertoire des données. À défaut : ${ENV_DATA_DIR},\n\
         \x20                   sinon data_dir de la configuration, sinon <rep. de la configuration>/data.",
        env!("CARGO_PKG_VERSION")
    );
    if ok {
        println!("{txt}");
        std::process::exit(0)
    }
    eprintln!("{txt}");
    std::process::exit(2)
}

fn usage() -> ! {
    usage_to(false)
}

/// Variable d'environnement non vide
fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Fichier de configuration par défaut : à côté du binaire, sinon dans son répertoire parent, sinon répertoire courant
fn default_config() -> Result<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        candidates.push(dir.join("config.toml"));
        if let Some(parent) = dir.parent() {
            candidates.push(parent.join("config.toml"));
        }
    }
    candidates.push(PathBuf::from("config.toml"));
    match candidates.iter().find(|p| p.is_file()) {
        Some(p) => Ok(p.clone()),
        None => anyhow::bail!(
            "aucune configuration trouvée (essayé : {}) ; utiliser --config ou ${ENV_CONFIG}",
            candidates.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// Horodatage du journal en heure locale (le journal d'arrière-plan est lu par un humain)
struct LocalTime;
impl tracing_subscriber::fmt::time::FormatTime for LocalTime {
    fn format_time(&self, w: &mut tracing_subscriber::fmt::format::Writer<'_>) -> std::fmt::Result {
        write!(w, "{}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"))
    }
}

#[derive(PartialEq)]
enum Cmd {
    Run,
    Start,
    Stop,
    Restart,
    Status,
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut cfg_path: Option<PathBuf> = None;
    let mut data_dir: Option<PathBuf> = None;
    let mut check = false;
    let mut daemon_child = false;
    let mut cmd: Option<Cmd> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" | "-c" => cfg_path = Some(args.next().map(PathBuf::from).unwrap_or_else(|| usage())),
            "--data-dir" | "-d" => data_dir = Some(args.next().map(PathBuf::from).unwrap_or_else(|| usage())),
            "--check" | "check" => check = true,
            "help" | "--help" | "-h" => usage_to(true),
            "version" | "--version" | "-V" => {
                println!("vtom_compare {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0)
            }
            "--daemon-child" => daemon_child = true,
            "start" => cmd = Some(Cmd::Start),
            "stop" => cmd = Some(Cmd::Stop),
            "restart" => cmd = Some(Cmd::Restart),
            "status" => cmd = Some(Cmd::Status),
            "run" => cmd = Some(Cmd::Run),
            _ => usage(),
        }
    }
    // Sans commande : l'aide (le site se lance avec « start », ou « run » au premier plan)
    let cmd = match cmd {
        Some(c) => c,
        None if check => Cmd::Run,
        None => usage_to(true),
    };

    // Journal : sous systemd ou au premier plan, sans horodatage (journald / terminal) ;
    // en arrière-plan, horodaté, dans data/vtom_compare.log. Les commandes start/stop/status n'écrivent que le résultat.
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        if cmd == Cmd::Run { "vtom_compare=info" } else { "vtom_compare=warn" }.into()
    });
    let fmt = tracing_subscriber::fmt().with_env_filter(filter).with_target(false).with_ansi(false);
    if daemon_child {
        fmt.with_timer(LocalTime).init();
    } else {
        fmt.without_time().init();
    }

    let cfg_path = match cfg_path.or_else(|| env_path(ENV_CONFIG)) {
        Some(p) => p,
        None => default_config()?,
    };
    let mut cfg = config::Config::load(&cfg_path)?;
    if let Some(d) = data_dir.or_else(|| env_path(ENV_DATA_DIR)) {
        cfg.data_dir = d;
    }
    tracing::info!("configuration {}, données {}", cfg_path.display(), cfg.data_dir.display());
    std::fs::create_dir_all(&cfg.data_dir)
        .with_context(|| format!("création de {}", cfg.data_dir.display()))?;

    // Commandes de gestion du lancement en arrière-plan
    let abs = |p: &PathBuf| p.canonicalize().unwrap_or_else(|_| p.clone());
    match cmd {
        Cmd::Start => return daemon::start(&abs(&cfg_path), &abs(&cfg.data_dir), &cfg.listen),
        Cmd::Stop => return daemon::stop(&cfg.data_dir).map(|_| ()),
        Cmd::Restart => {
            daemon::stop(&cfg.data_dir)?;
            return daemon::start(&abs(&cfg_path), &abs(&cfg.data_dir), &cfg.listen);
        }
        Cmd::Status => std::process::exit(daemon::status(&cfg.data_dir, &cfg.listen)),
        Cmd::Run => {}
    }
    let data = cfg.data_dir.clone();
    let state = Arc::new(web::AppState::new(cfg)?);

    if check {
        let Some(pair) = state.pair().await else {
            println!("Aucune paire de serveurs complète (deux serveurs avec clé API) dans servers.json");
            std::process::exit(1);
        };
        let mut ok = true;
        for c in [&pair.left, &pair.right] {
            match c.version().await {
                Ok(v) => println!("{} : OK, version {v}", c.name),
                Err(e) => {
                    ok = false;
                    println!("{} : ERREUR {e:#}", c.name)
                }
            }
        }
        std::process::exit(if ok { 0 } else { 1 });
    }

    daemon::write_pid(&data)?;
    if daemon_child {
        // Détaché du terminal : un SIGHUP éventuel ne doit pas l'arrêter
        if let Ok(mut hup) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()) {
            tokio::spawn(async move { while hup.recv().await.is_some() {} });
        }
    }
    let res = web::serve(state).await;
    daemon::remove_pid(&data);
    tracing::info!("vtom_compare arrêté");
    res
}
