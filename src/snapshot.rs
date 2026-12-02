//! Photographie d'un référentiel VTOM : objets du domaine et graphes (positions des noeuds).
use crate::vtom::{seg, VtomClient};
use anyhow::Result;
use chrono::{DateTime, Local};
use futures::stream::{self, StreamExt};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// Types d'objets récupérés par une liste globale : (identifiant, libellé, chemin).
pub const GLOBAL_TYPES: &[(&str, &str, &str)] = &[
    ("environments", "Environnements", "/domain/5.0/environments"),
    ("applications", "Applications", "/domain/5.0/applications"),
    ("jobs", "Jobs", "/domain/5.0/jobs"),
    ("resources", "Ressources", "/domain/5.0/resources"),
    ("agents", "Agents", "/domain/5.0/agents"),
    ("submitUnits", "Unités de soumission", "/domain/5.0/submitUnits"),
    ("queues", "Queues", "/domain/5.0/queues"),
    ("dates", "Dates", "/domain/5.0/dates"),
    ("calendars", "Calendriers", "/domain/5.0/calendars"),
    ("holidays", "Jours fériés", "/domain/5.0/holidays"),
    ("holidaysGroups", "Groupes de jours fériés", "/domain/5.0/holidaysGroups"),
    ("instructions", "Consignes", "/domain/5.0/instructions"),
    ("contexts", "Contextes", "/domain/5.0/contexts"),
    ("alarms", "Alarmes", "/domain/5.0/alarms"),
    ("users", "Utilisateurs", "/domain/5.0/users"),
    ("views", "Vues", "/domain/5.0/views"),
    ("tokens", "Jetons", "/domain/5.0/tokens"),
    ("icons", "Icônes", "/domain/5.0/icons"),
    ("commandLists", "Listes de commandes OS400", "/domain/5.0/os400/commandlist"),
];

/// Sous-types de serveurs d'application (type "applicationServers", clé "soustype:nom").
pub const APP_SERVER_TYPES: &[&str] = &[
    "generic", "amazonWebServices", "azure", "databases", "docker", "dynamicsAx", "email",
    "filesTransfers", "kubernetes", "m3", "peopleSoft", "sapBo", "sapBw", "sapDs", "sapR3",
];

/// Types dont des objets peuvent aussi être rattachés à un environnement (clé "ENV/nom").
pub const ENV_SCOPED: &[(&str, &str)] = &[
    ("queues", "queues"),
    ("submitUnits", "submitUnits"),
    ("resources", "resources"),
];

/// Ordre et libellés de tous les types présentés dans le rapport.
pub fn type_labels() -> Vec<(&'static str, &'static str)> {
    let mut v: Vec<(&str, &str)> = GLOBAL_TYPES.iter().map(|(t, l, _)| (*t, *l)).collect();
    v.insert(3, ("links", "Liens entre jobs"));
    v.insert(4, ("variables", "Variables"));
    v.push(("applicationServers", "Serveurs d'application"));
    v
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GraphKind {
    Env,
    App,
    View,
}

impl GraphKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            GraphKind::Env => "env",
            GraphKind::App => "app",
            GraphKind::View => "view",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "env" => Some(GraphKind::Env),
            "app" => Some(GraphKind::App),
            "view" => Some(GraphKind::View),
            _ => None,
        }
    }
    /// Type d'objet portant l'équivalence du graphe lui-même.
    pub fn object_type(&self) -> &'static str {
        match self {
            GraphKind::Env => "environments",
            GraphKind::App => "applications",
            GraphKind::View => "views",
        }
    }
    /// Chemin API pour modifier un noeud de ce graphe.
    pub fn node_path(&self, key: &str, node_id: &str) -> String {
        match self {
            GraphKind::Env => format!("/graph/1.0/environments/{}/nodes/{}", seg(key), seg(node_id)),
            GraphKind::App => {
                let (e, a) = key.split_once('/').unwrap_or((key, ""));
                format!(
                    "/graph/1.0/environments/{}/applications/{}/nodes/{}",
                    seg(e),
                    seg(a),
                    seg(node_id)
                )
            }
            GraphKind::View => format!("/graph/1.0/views/{}/nodes/{}", seg(key), seg(node_id)),
        }
    }
    fn graph_path(&self, key: &str) -> String {
        match self {
            GraphKind::Env => format!("/graph/1.0/environments/{}", seg(key)),
            GraphKind::App => {
                let (e, a) = key.split_once('/').unwrap_or((key, ""));
                format!("/graph/1.0/environments/{}/applications/{}", seg(e), seg(a))
            }
            GraphKind::View => format!("/graph/1.0/views/{}", seg(key)),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    pub server: String,
    pub version: Value,
    pub fetched_at: DateTime<Local>,
    /// type -> clé -> objet
    pub objects: BTreeMap<String, BTreeMap<String, Value>>,
    /// (genre, clé) -> noeuds
    pub graphs: BTreeMap<(GraphKind, String), Vec<Value>>,
    pub errors: Vec<String>,
}

/// Clé d'un objet : ENV/APP/NOM selon les champs présents.
fn object_key(o: &Value) -> Option<String> {
    let name = o.get("name")?.as_str()?.to_string();
    let mut parts = vec![];
    if let Some(e) = o.get("environment").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        parts.push(e.to_string());
    }
    if let Some(a) = o.get("application").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        parts.push(a.to_string());
    }
    parts.push(name);
    Some(parts.join("/"))
}

/// Les variables sont renvoyées soit en liste, soit en objet ({"variables": [...]} ou {NOM: valeur}).
fn variables_list(v: Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a,
        Value::Object(m) => {
            if let Some(Value::Array(a)) = m.values().find(|x| x.is_array()).cloned() {
                return a;
            }
            m.into_iter()
                .map(|(k, v)| match v {
                    Value::Object(mut o) => {
                        o.entry("name").or_insert(Value::String(k));
                        Value::Object(o)
                    }
                    other => serde_json::json!({ "name": k, "value": other }),
                })
                .collect()
        }
        _ => vec![],
    }
}

enum Task {
    Global(&'static str, &'static str),
    AppServers(&'static str),
    EnvScoped(String, &'static str, &'static str),
    Variables(String, String),
    Links(String),
    JobPlanning(String, String),
    Graph(GraphKind, String),
}

enum Fetched {
    Objects(&'static str, Vec<(String, Value)>),
    JobPlanning(String, Value),
    Graph(GraphKind, String, Vec<Value>),
}

async fn run_task(c: &VtomClient, t: Task) -> Result<Fetched> {
    Ok(match t {
        Task::Global(ty, path) => {
            let list = c.get_list(path).await?;
            Fetched::Objects(
                ty,
                list.into_iter().filter_map(|o| object_key(&o).map(|k| (k, o))).collect(),
            )
        }
        Task::AppServers(sub) => {
            let list = c.get_list(&format!("/domain/5.0/applicationServers/{sub}")).await?;
            Fetched::Objects(
                "applicationServers",
                list.into_iter()
                    .filter_map(|o| {
                        let n = o.get("name")?.as_str()?.to_string();
                        Some((format!("{sub}:{n}"), o))
                    })
                    .collect(),
            )
        }
        Task::EnvScoped(env, ty, sub) => {
            let list = c
                .get_list(&format!("/domain/5.0/environments/{}/{sub}", seg(&env)))
                .await?;
            Fetched::Objects(
                ty,
                list.into_iter()
                    .filter_map(|o| {
                        let n = o.get("name")?.as_str()?.to_string();
                        Some((format!("{env}/{n}"), o))
                    })
                    .collect(),
            )
        }
        Task::Variables(scope, path) => {
            let list = variables_list(c.get(&path).await?);
            Fetched::Objects(
                "variables",
                list.into_iter()
                    .filter_map(|o| {
                        let n = o.get("name")?.as_str()?.to_string();
                        Some((format!("{scope}#{n}"), o))
                    })
                    .collect(),
            )
        }
        Task::Links(app_key) => {
            let (e, a) = app_key.split_once('/').unwrap_or((&app_key, ""));
            let mut list = c
                .get_list(&format!(
                    "/domain/5.0/environments/{}/applications/{}/links",
                    seg(e),
                    seg(a)
                ))
                .await?;
            if list.is_empty() {
                Fetched::Objects("links", vec![])
            } else {
                list.sort_by_key(|v| v.to_string());
                Fetched::Objects("links", vec![(app_key, Value::Array(list))])
            }
        }
        Task::JobPlanning(job_key, path) => Fetched::JobPlanning(job_key, c.get(&path).await?),
        Task::Graph(kind, key) => {
            let g = c.get(&kind.graph_path(&key)).await?;
            let nodes = g.get("nodes").and_then(|n| n.as_array()).cloned().unwrap_or_default();
            Fetched::Graph(kind, key, nodes)
        }
    })
}

async fn run_batch(c: &VtomClient, tasks: Vec<Task>, conc: usize, snap: &mut Snapshot) {
    let results: Vec<_> = stream::iter(tasks)
        .map(|t| run_task(c, t))
        .buffer_unordered(conc)
        .collect()
        .await;
    for r in results {
        match r {
            Ok(Fetched::Objects(ty, items)) => {
                let m = snap.objects.entry(ty.to_string()).or_default();
                for (k, v) in items {
                    m.insert(k, v);
                }
            }
            Ok(Fetched::JobPlanning(job_key, planning)) => {
                if let Some(Value::Object(job)) =
                    snap.objects.get_mut("jobs").and_then(|m| m.get_mut(&job_key))
                {
                    if !planning.is_null() {
                        job.insert("planning".into(), planning);
                    }
                }
            }
            Ok(Fetched::Graph(kind, key, nodes)) => {
                snap.graphs.insert((kind, key), nodes);
            }
            Err(e) => snap.errors.push(format!("{e:#}")),
        }
    }
}

pub async fn fetch(c: &VtomClient, conc: usize, job_planning: bool) -> Result<Snapshot> {
    let version = c.version().await?;
    let mut snap = Snapshot {
        server: c.name.clone(),
        version,
        fetched_at: Local::now(),
        objects: BTreeMap::new(),
        graphs: BTreeMap::new(),
        errors: vec![],
    };
    for (t, _, _) in GLOBAL_TYPES {
        snap.objects.insert(t.to_string(), BTreeMap::new());
    }
    for t in ["links", "variables", "applicationServers"] {
        snap.objects.insert(t.to_string(), BTreeMap::new());
    }

    // 1. Listes globales
    let mut tasks: Vec<Task> = GLOBAL_TYPES.iter().map(|(t, _, p)| Task::Global(t, p)).collect();
    tasks.extend(APP_SERVER_TYPES.iter().map(|s| Task::AppServers(s)));
    run_batch(c, tasks, conc, &mut snap).await;

    // 2. Détails par environnement, application, job et vue
    let mut tasks = vec![];
    let envs: Vec<String> = snap.objects["environments"].keys().cloned().collect();
    for e in &envs {
        tasks.push(Task::Graph(GraphKind::Env, e.clone()));
        tasks.push(Task::Variables(
            e.clone(),
            format!("/domain/5.0/environments/{}/variables", seg(e)),
        ));
        for (ty, sub) in ENV_SCOPED {
            tasks.push(Task::EnvScoped(e.clone(), ty, sub));
        }
    }
    let apps: Vec<String> = snap.objects["applications"].keys().cloned().collect();
    for k in &apps {
        let (e, a) = k.split_once('/').unwrap_or((k, ""));
        tasks.push(Task::Graph(GraphKind::App, k.clone()));
        tasks.push(Task::Links(k.clone()));
        tasks.push(Task::Variables(
            k.clone(),
            format!(
                "/domain/5.0/environments/{}/applications/{}/variables",
                seg(e),
                seg(a)
            ),
        ));
    }
    let jobs: Vec<String> = snap.objects["jobs"].keys().cloned().collect();
    for k in &jobs {
        let parts: Vec<&str> = k.splitn(3, '/').collect();
        if parts.len() != 3 {
            continue;
        }
        let base = format!(
            "/domain/5.0/environments/{}/applications/{}/jobs/{}",
            seg(parts[0]),
            seg(parts[1]),
            seg(parts[2])
        );
        tasks.push(Task::Variables(k.clone(), format!("{base}/variables")));
        if job_planning {
            tasks.push(Task::JobPlanning(k.clone(), format!("{base}/planning")));
        }
    }
    let views: Vec<String> = snap.objects["views"].keys().cloned().collect();
    for v in &views {
        tasks.push(Task::Graph(GraphKind::View, v.clone()));
    }
    run_batch(c, tasks, conc, &mut snap).await;

    // Les objets rattachés à un environnement sont parfois aussi renvoyés par la liste
    // globale avec un champ "environment" : la clé ENV/nom les dédoublonne déjà.
    Ok(snap)
}
