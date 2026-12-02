use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct ServerConfig {
    /// Accès à un serveur VTOM (construit depuis data/servers.json)
    /// Nom affiché (ex : VTOM1)
    pub name: String,
    /// URL de base de l'API publique, ex : https://serveur-vtom:30002/vtom/public
    pub url: String,
    /// Clé API VTOM (en-tête X-API-KEY)
    pub api_key: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct WebAuth {
    pub user: String,
    pub password: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    /// Adresse d'écoute du site Web
    #[serde(default = "default_listen")]
    pub listen: String,
    /// Répertoire des données (équivalences). Absent : <rép. de la configuration>/data ;
    /// relatif : par rapport au répertoire de la configuration
    #[serde(default)]
    pub data_dir: PathBuf,
    /// Accepter les certificats autosignés de l'API VTOM
    #[serde(default = "default_true")]
    pub accept_invalid_certs: bool,
    /// Nombre d'appels API simultanés par serveur
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
    /// Délai d'expiration d'un appel API, en secondes
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    /// Récupérer le planning de chaque job (un appel par job)
    #[serde(default = "default_true")]
    pub job_planning: bool,
    /// Authentification HTTP Basic du site (facultative)
    pub web_auth: Option<WebAuth>,
    /// Champs ignorés : ne sert qu'à créer data/ignore_fields.json au premier démarrage
    #[serde(default = "default_ignore")]
    pub ignore_fields: HashMap<String, Vec<String>>,
}

fn default_listen() -> String {
    "0.0.0.0:8090".into()
}
fn default_true() -> bool {
    true
}
fn default_concurrency() -> usize {
    1
}
fn default_timeout() -> u64 {
    20
}
fn default_ignore() -> HashMap<String, Vec<String>> {
    HashMap::from([("dates".to_string(), vec!["value".to_string()])])
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let txt = std::fs::read_to_string(path)
            .with_context(|| format!("lecture de {}", path.display()))?;
        let mut cfg: Config =
            toml::from_str(&txt).with_context(|| format!("analyse de {}", path.display()))?;
        let base = path
            .canonicalize()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        cfg.data_dir = if cfg.data_dir.as_os_str().is_empty() {
            base.join("data")
        } else if cfg.data_dir.is_relative() {
            base.join(&cfg.data_dir)
        } else {
            cfg.data_dir
        };
        if cfg.concurrency == 0 {
            bail!("concurrency doit être >= 1");
        }
        Ok(cfg)
    }
}
