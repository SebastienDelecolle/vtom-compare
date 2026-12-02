//! Client minimal de l'API REST publique Visual TOM (authentification X-API-KEY).
use crate::config::ServerConfig;
use anyhow::{anyhow, Context, Result};

use serde_json::Value;
use std::time::Duration;

#[derive(Clone)]
pub struct VtomClient {
    pub name: String,
    base: String,
    key: String,
    http: reqwest::Client,
}

/// Encode un segment de chemin (nom d'objet VTOM).
pub fn seg(s: &str) -> String {
    urlencoding::encode(s).into_owned()
}

impl VtomClient {
    pub fn new(cfg: &ServerConfig, insecure: bool, timeout: u64) -> Result<Self> {
        let http = reqwest::Client::builder()
            .danger_accept_invalid_certs(insecure)
            .timeout(Duration::from_secs(timeout))
            .build()?;
        Ok(Self {
            name: cfg.name.clone(),
            base: cfg.url.trim_end_matches('/').to_string(),
            key: cfg.api_key.trim().to_string(),
            http,
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    /// GET ; renvoie Ok(None) si l'objet n'existe pas (404).
    /// L'API VTOM 8.1.1b laisse parfois une requête sans réponse : on retente après expiration.
    pub async fn get_opt(&self, path: &str) -> Result<Option<Value>> {
        let mut attempt = 0;
        loop {
            match self.get_once(path).await {
                Err(e) if attempt < 2 && is_transient(&e) => {
                    attempt += 1;
                    tracing::warn!("{} : GET {} sans réponse, nouvelle tentative ({attempt}/2)", self.name, path);
                }
                r => return r,
            }
        }
    }

    async fn get_once(&self, path: &str) -> Result<Option<Value>> {
        let resp = self
            .http
            .get(self.url(path))
            .header("X-API-KEY", &self.key)
            .header("Accept", "application/json, text/plain;q=0.9, */*;q=0.8")
            .send()
            .await
            .with_context(|| format!("{} : GET {}", self.name, path))?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(anyhow!(
                "{} : GET {} -> HTTP {} {}",
                self.name,
                path,
                status.as_u16(),
                truncate(&body, 300)
            ));
        }
        if body.trim().is_empty() {
            return Ok(Some(Value::Null));
        }
        // Certains points d'accès (ex : version) répondent en texte brut.
        Ok(Some(serde_json::from_str(&body).unwrap_or_else(|_| Value::String(body.trim().to_string()))))
    }

    pub async fn get(&self, path: &str) -> Result<Value> {
        Ok(self.get_opt(path).await?.unwrap_or(Value::Null))
    }

    /// GET d'une liste ; une 404 donne une liste vide.
    pub async fn get_list(&self, path: &str) -> Result<Vec<Value>> {
        match self.get_opt(path).await? {
            Some(Value::Array(a)) => Ok(a),
            Some(Value::Null) | None => Ok(vec![]),
            Some(other) => Err(anyhow!(
                "{} : GET {} : liste attendue, reçu {}",
                self.name,
                path,
                truncate(&other.to_string(), 200)
            )),
        }
    }

    pub async fn put(&self, path: &str, body: &Value) -> Result<()> {
        let resp = self
            .http
            .put(self.url(path))
            .header("X-API-KEY", &self.key)
            .json(body)
            .send()
            .await
            .with_context(|| format!("{} : PUT {}", self.name, path))?;
        let status = resp.status();
        if !status.is_success() {
            let txt = resp.text().await.unwrap_or_default();
            return Err(anyhow!(
                "{} : PUT {} -> HTTP {} {}",
                self.name,
                path,
                status.as_u16(),
                truncate(&txt, 300)
            ));
        }
        Ok(())
    }

    pub async fn version(&self) -> Result<Value> {
        self.get("/server/1.0/version").await
    }
}

fn is_transient(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<reqwest::Error>()
            .map(|r| r.is_timeout() || r.is_connect())
            .unwrap_or(false)
    })
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}
