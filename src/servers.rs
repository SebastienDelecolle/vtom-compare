//! Liste des serveurs VTOM configurables depuis le site, et paire comparée.
//! Stockée dans <data_dir>/servers.json (droits 0600 : contient les clés API).
use crate::config::ServerConfig;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub api_key: String,
}

impl Server {
    pub fn to_cfg(&self) -> ServerConfig {
        ServerConfig { name: self.name.clone(), url: self.url.clone(), api_key: self.api_key.clone() }
    }
    pub fn has_key(&self) -> bool {
        !self.api_key.trim().is_empty() && !self.api_key.contains("A_RENSEIGNER")
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Store {
    pub servers: Vec<Server>,
    /// Identifiants des serveurs comparés (gauche = référence)
    pub left: Option<String>,
    pub right: Option<String>,
    /// Environnement comparé (nom côté gauche) ; absent : tous les environnements
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
}

pub fn store_path(data_dir: &Path) -> PathBuf {
    data_dir.join("servers.json")
}

/// Fichier d'équivalences propre à une paire de serveurs
pub fn eq_path(data_dir: &Path, left: &str, right: &str) -> PathBuf {
    data_dir.join("equivalences").join(format!("{left}__{right}.json"))
}

impl Store {
    /// Charge servers.json ; absent : liste vide (les serveurs s'ajoutent depuis le site)
    pub fn load(data_dir: &Path) -> Result<Self> {
        let path = store_path(data_dir);
        if !path.exists() {
            tracing::info!("{} absent : aucun serveur, à ajouter depuis l'onglet Serveurs", path.display());
            return Ok(Store::default());
        }
        let txt = std::fs::read_to_string(&path).with_context(|| format!("lecture de {}", path.display()))?;
        serde_json::from_str(&txt).with_context(|| format!("analyse de {}", path.display()))
    }

    pub fn save(&self, data_dir: &Path) -> Result<()> {
        let path = store_path(data_dir);
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&tmp, &path).with_context(|| format!("écriture de {}", path.display()))?;
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Server> {
        self.servers.iter().find(|s| s.id == id)
    }

    pub fn new_id(&self) -> String {
        let n = self
            .servers
            .iter()
            .filter_map(|s| s.id.strip_prefix('s').and_then(|n| n.parse::<u32>().ok()))
            .max()
            .unwrap_or(0);
        format!("s{}", n + 1)
    }

    /// Contrôle d'un serveur avant enregistrement (nom unique, URL http(s))
    pub fn validate(&self, s: &Server) -> Result<()> {
        if s.name.trim().is_empty() {
            bail!("le nom est obligatoire");
        }
        if !(s.url.starts_with("http://") || s.url.starts_with("https://")) {
            bail!("l'URL doit commencer par http:// ou https://");
        }
        if self.servers.iter().any(|o| o.id != s.id && o.name.eq_ignore_ascii_case(s.name.trim())) {
            bail!("un serveur porte déjà le nom « {} »", s.name.trim());
        }
        Ok(())
    }
}
