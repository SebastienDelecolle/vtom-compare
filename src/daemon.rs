//! Lancement en arrière-plan sans systemd : ./vtom_compare start | stop | restart | status.
//! Fichier PID et journal dans le répertoire des données (data/vtom_compare.pid, data/vtom_compare.log).
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub fn pid_path(data_dir: &Path) -> PathBuf {
    data_dir.join("vtom_compare.pid")
}

pub fn log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("vtom_compare.log")
}

/// PID du service en cours, d'après le fichier PID (None si absent ou processus disparu)
pub fn running_pid(data_dir: &Path) -> Option<u32> {
    let pid: u32 = std::fs::read_to_string(pid_path(data_dir)).ok()?.trim().parse().ok()?;
    alive(pid).then_some(pid)
}

fn alive(pid: u32) -> bool {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .map(|c| String::from_utf8_lossy(&c).contains("vtom_compare"))
        .unwrap_or(false)
}

/// Processus lancé par systemd (variable INVOCATION_ID dans son environnement)
fn under_systemd(pid: u32) -> bool {
    std::fs::read(format!("/proc/{pid}/environ"))
        .map(|e| e.split(|b| *b == 0).any(|v| v.starts_with(b"INVOCATION_ID=")))
        .unwrap_or(false)
}

/// Écrit le fichier PID du processus courant ; refuse si une autre instance tourne déjà.
pub fn write_pid(data_dir: &Path) -> Result<()> {
    if let Some(pid) = running_pid(data_dir) {
        if pid != std::process::id() {
            bail!("vtom_compare tourne déjà (PID {pid}) : « ./vtom_compare stop » pour l'arrêter");
        }
    }
    let p = pid_path(data_dir);
    std::fs::write(&p, format!("{}\n", std::process::id())).with_context(|| format!("écriture de {}", p.display()))
}

pub fn remove_pid(data_dir: &Path) {
    if std::fs::read_to_string(pid_path(data_dir)).ok().and_then(|s| s.trim().parse::<u32>().ok())
        == Some(std::process::id())
    {
        let _ = std::fs::remove_file(pid_path(data_dir));
    }
}

fn url(listen: &str) -> String {
    format!("http://{}", listen.replace("0.0.0.0", &local_ip()))
}

/// Adresse IP de la machine (route par défaut) ; aucun paquet n'est envoyé
fn local_ip() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("192.0.2.1:9").map(|_| s))
        .and_then(|s| s.local_addr())
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "localhost".into())
}

/// Relance le binaire en arrière-plan, détaché du terminal, sorties dans le journal.
pub fn start(cfg_path: &Path, data_dir: &Path, listen: &str) -> Result<()> {
    if let Some(pid) = running_pid(data_dir) {
        println!("vtom_compare tourne déjà (PID {pid}) : {}", url(listen));
        return Ok(());
    }
    let log = log_path(data_dir);
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .with_context(|| format!("ouverture de {}", log.display()))?;
    use std::os::unix::process::CommandExt;
    let mut child = std::process::Command::new(std::env::current_exe()?)
        .arg("--config")
        .arg(cfg_path)
        .arg("--data-dir")
        .arg(data_dir)
        .arg("run")
        .arg("--daemon-child")
        .stdin(std::process::Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out)
        .process_group(0) // hors du groupe du terminal : la fermeture de la session ne l'arrête pas
        .spawn()
        .context("lancement en arrière-plan")?;
    // Laisse le temps de lire la configuration et d'ouvrir le port
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(200));
        if let Some(st) = child.try_wait()? {
            let tail = std::fs::read_to_string(&log).unwrap_or_default();
            let tail: Vec<&str> = tail.lines().rev().take(5).collect();
            bail!(
                "échec du démarrage ({st}). Fin du journal {} :\n{}",
                log.display(),
                tail.into_iter().rev().collect::<Vec<_>>().join("\n")
            );
        }
    }
    println!("vtom_compare démarré (PID {}) : {}", child.id(), url(listen));
    println!("Journal : {}", log.display());
    Ok(())
}

pub fn stop(data_dir: &Path) -> Result<bool> {
    let Some(pid) = running_pid(data_dir) else {
        println!("vtom_compare n'est pas démarré");
        let _ = std::fs::remove_file(pid_path(data_dir));
        return Ok(false);
    };
    if under_systemd(pid) {
        bail!("vtom_compare (PID {pid}) est géré par systemd : l'arrêter avec « systemctl stop vtom_compare » (root)");
    }
    let st = std::process::Command::new("kill").arg("-TERM").arg(pid.to_string()).status()?;
    if !st.success() {
        bail!("impossible d'envoyer le signal d'arrêt au PID {pid} (autre utilisateur ?)");
    }
    let t0 = Instant::now();
    while alive(pid) {
        if t0.elapsed() > Duration::from_secs(15) {
            bail!("PID {pid} toujours actif après 15 s");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let _ = std::fs::remove_file(pid_path(data_dir));
    println!("vtom_compare arrêté (PID {pid})");
    Ok(true)
}

/// Code de sortie : 0 démarré, 3 arrêté (convention LSB)
pub fn status(data_dir: &Path, listen: &str) -> i32 {
    match running_pid(data_dir) {
        Some(pid) => {
            let how = if under_systemd(pid) { " par systemd" } else { "" };
            println!("vtom_compare démarré{how} (PID {pid}) : {}", url(listen));
            println!("Journal : {}", if how.is_empty() { log_path(data_dir).display().to_string() } else { "journalctl -u vtom_compare".into() });
            0
        }
        None => {
            println!("vtom_compare est arrêté");
            3
        }
    }
}
