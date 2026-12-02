//! Champs ignorés dans la comparaison, gérés depuis le site.
//! Stockés dans <data_dir>/ignore_fields.json ; au premier démarrage, repris de [ignore_fields] de la configuration.
use crate::config::Config;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IgnoreRule {
    /// Type d'objet (environments, jobs, dates…)
    #[serde(rename = "type")]
    pub obj_type: String,
    /// Chemin du champ ; ignore aussi tout ce qui est en dessous (planning ignore planning.*)
    pub field: String,
    #[serde(default)]
    pub comment: String,
}

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("ignore_fields.json")
}

pub fn load_or_seed(cfg: &Config) -> Result<Vec<IgnoreRule>> {
    let p = path(&cfg.data_dir);
    if p.exists() {
        let txt = std::fs::read_to_string(&p).with_context(|| format!("lecture de {}", p.display()))?;
        return serde_json::from_str(&txt).with_context(|| format!("analyse de {}", p.display()));
    }
    let mut rules: Vec<IgnoreRule> = cfg
        .ignore_fields
        .iter()
        .flat_map(|(t, fs)| {
            fs.iter().map(move |f| IgnoreRule {
                obj_type: t.clone(),
                field: f.clone(),
                comment: if t == "dates" && f == "value" {
                    "La date courante d'exploitation diffère normalement".into()
                } else {
                    String::new()
                },
            })
        })
        .collect();
    rules.sort_by(|a, b| (&a.obj_type, &a.field).cmp(&(&b.obj_type, &b.field)));
    save(&cfg.data_dir, &rules)?;
    tracing::info!("{} créé avec {} champ(s) repris de la configuration", p.display(), rules.len());
    Ok(rules)
}

pub fn save(data_dir: &Path, rules: &[IgnoreRule]) -> Result<()> {
    let p = path(data_dir);
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(rules)?)?;
    std::fs::rename(&tmp, &p).with_context(|| format!("écriture de {}", p.display()))?;
    Ok(())
}

pub fn to_map(rules: &[IgnoreRule]) -> HashMap<String, Vec<String>> {
    let mut m: HashMap<String, Vec<String>> = HashMap::new();
    for r in rules {
        m.entry(r.obj_type.clone()).or_default().push(r.field.clone());
    }
    m
}
