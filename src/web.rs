//! Site Web et API JSON du service.
use crate::compare::{self, match_nodes, Equivalence, Translator};
use crate::config::Config;
use crate::export;
use crate::ignore::{self, IgnoreRule};
use crate::servers::{self, Server, Store};
use crate::snapshot::{self, GraphKind, Snapshot};
use crate::vtom::VtomClient;
use anyhow::{Context, Result};
use axum::{
    extract::{Path, Query, Request, State},
    http::{header, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};
use tracing::{error, info, warn};

const INDEX_HTML: &str = include_str!("../static/index.html");

/// Paire de serveurs comparés
pub struct Pair {
    pub left_id: String,
    pub right_id: String,
    pub left: VtomClient,
    pub right: VtomClient,
}

pub struct AppState {
    cfg: Config,
    store: Mutex<Store>,
    pair: RwLock<Option<Arc<Pair>>>,
    /// Incrémenté à chaque changement de paire : une lecture lancée avant est écartée
    generation: AtomicU64,
    snaps: RwLock<Option<(Snapshot, Snapshot)>>,
    eqs: RwLock<Vec<Equivalence>>,
    ignore: RwLock<Vec<IgnoreRule>>,
    refresh_lock: Mutex<()>,
    last_error: RwLock<Option<String>>,
}

fn client(cfg: &Config, s: &Server) -> Result<VtomClient> {
    VtomClient::new(&s.to_cfg(), cfg.accept_invalid_certs, cfg.timeout_secs)
}

/// Paire courante, si elle est complète (deux serveurs distincts, existants, avec clé)
fn build_pair(cfg: &Config, store: &Store) -> Result<Option<Pair>> {
    let (Some(l), Some(r)) = (store.left.as_deref(), store.right.as_deref()) else { return Ok(None) };
    let (Some(ls), Some(rs)) = (store.get(l), store.get(r)) else { return Ok(None) };
    if !ls.has_key() || !rs.has_key() {
        return Ok(None);
    }
    Ok(Some(Pair { left_id: l.into(), right_id: r.into(), left: client(cfg, ls)?, right: client(cfg, rs)? }))
}

fn load_eqs(cfg: &Config, pair: Option<&Pair>) -> Result<Vec<Equivalence>> {
    let Some(p) = pair else { return Ok(vec![]) };
    let path = servers::eq_path(&cfg.data_dir, &p.left_id, &p.right_id);
    if !path.exists() {
        return Ok(vec![]);
    }
    let txt = std::fs::read_to_string(&path)?;
    serde_json::from_str(&txt).with_context(|| format!("analyse de {}", path.display()))
}

impl AppState {
    pub fn new(cfg: Config) -> Result<Self> {
        let store = Store::load(&cfg.data_dir)?;
        let pair = build_pair(&cfg, &store)?;
        let eqs = load_eqs(&cfg, pair.as_ref())?;
        let ign = ignore::load_or_seed(&cfg)?;
        Ok(Self {
            ignore: RwLock::new(ign),
            store: Mutex::new(store),
            pair: RwLock::new(pair.map(Arc::new)),
            generation: AtomicU64::new(0),
            cfg,
            snaps: RwLock::new(None),
            eqs: RwLock::new(eqs),
            refresh_lock: Mutex::new(()),
            last_error: RwLock::new(None),
        })
    }

    /// Paire courante
    pub async fn pair(&self) -> Option<Arc<Pair>> {
        self.pair.read().await.clone()
    }

    async fn need_pair(&self) -> Result<Arc<Pair>, ApiError> {
        self.pair().await.ok_or(ApiError(
            StatusCode::CONFLICT,
            "aucune paire de serveurs à comparer : choisir deux serveurs (avec clé API) dans l'onglet Serveurs".into(),
        ))
    }

    /// Remplace la paire comparée : photographie vidée, équivalences de la paire rechargées, lecture relancée
    async fn switch_pair(self: &Arc<Self>, pair: Option<Pair>) -> Result<()> {
        let eqs = load_eqs(&self.cfg, pair.as_ref())?;
        self.generation.fetch_add(1, Ordering::SeqCst);
        *self.pair.write().await = pair.map(Arc::new);
        *self.snaps.write().await = None;
        *self.eqs.write().await = eqs;
        *self.last_error.write().await = None;
        if self.pair().await.is_some() {
            let st = self.clone();
            tokio::spawn(async move {
                // Attend la fin d'une éventuelle lecture de l'ancienne paire
                drop(st.refresh_lock.lock().await);
                if let Err(e) = do_refresh(&st).await {
                    warn!("lecture de la nouvelle paire en échec : {e:#}");
                }
            });
        }
        Ok(())
    }
}

type St = State<Arc<AppState>>;

struct ApiError(StatusCode, String);
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}
fn err500(e: anyhow::Error) -> ApiError {
    ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"))
}

pub async fn serve(state: Arc<AppState>) -> Result<()> {
    let app = Router::new()
        // no-cache : le navigateur revalide la page, un redéploiement est visible tout de suite
        .route("/", get(|| async { ([(axum::http::header::CACHE_CONTROL, "no-cache")], Html(INDEX_HTML)) }))
        .route("/api/status", get(status))
        .route("/api/refresh", post(refresh))
        .route("/api/report", get(report))
        .route("/api/export.xlsx", get(export_xlsx))
        .route("/api/object", get(object))
        .route("/api/equivalences", get(get_eqs).put(put_eqs))
        .route("/api/apply", post(apply))
        .route("/api/servers", get(list_servers).post(create_server))
        .route("/api/servers/test", post(test_server))
        .route("/api/servers/:id", put(update_server).delete(delete_server))
        .route("/api/pair", put(set_pair))
        .route("/api/env", put(set_env))
        .route("/api/ignore", get(get_ignore).put(put_ignore))
        .route("/api/fields", get(fields))
        .route("/api/keys", get(keys))
        .layer(middleware::from_fn_with_state(state.clone(), basic_auth))
        .with_state(state.clone());

    let listener = tokio::net::TcpListener::bind(&state.cfg.listen)
        .await
        .with_context(|| format!("écoute sur {}", state.cfg.listen))?;
    let names = state.pair().await.map(|p| format!("{} <-> {}", p.left.name, p.right.name));
    info!(
        "vtom_compare {} à l'écoute sur http://{} ({})",
        env!("CARGO_PKG_VERSION"),
        state.cfg.listen,
        names.as_deref().unwrap_or("aucune paire choisie")
    );

    // Première photographie en tâche de fond, pour que le site soit prêt.
    let st = state.clone();
    tokio::spawn(async move {
        if st.pair().await.is_some() {
            if let Err(e) = do_refresh(&st).await {
                warn!("photographie initiale en échec : {e:#}");
            }
        }
    });

    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            // Ctrl+C au premier plan, SIGTERM pour « stop » et systemctl stop
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("signal SIGTERM");
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            info!("arrêt demandé");
        })
        .await?;
    Ok(())
}

async fn basic_auth(State(st): St, req: Request, next: Next) -> Response {
    let Some(auth) = &st.cfg.web_auth else {
        return next.run(req).await;
    };
    let expected = base64::engine::general_purpose::STANDARD
        .encode(format!("{}:{}", auth.user, auth.password));
    let ok = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Basic "))
        .map(|h| h.trim() == expected)
        .unwrap_or(false);
    if ok {
        next.run(req).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Basic realm=\"vtom_compare\"")],
            "Authentification requise",
        )
            .into_response()
    }
}

async fn do_refresh(st: &AppState) -> Result<()> {
    let Ok(_guard) = st.refresh_lock.try_lock() else {
        anyhow::bail!("une actualisation est déjà en cours");
    };
    let Some(pair) = st.pair().await else {
        anyhow::bail!("aucune paire de serveurs à comparer");
    };
    let generation = st.generation.load(Ordering::SeqCst);
    info!("actualisation : lecture de {} et {}", pair.left.name, pair.right.name);
    let t0 = std::time::Instant::now();
    // Serveur comparé à lui-même : une seule lecture (l'API ne supporte pas deux lectures simultanées)
    let (l, r) = if pair.left_id == pair.right_id {
        let s = snapshot::fetch(&pair.left, st.cfg.concurrency, st.cfg.job_planning).await;
        let c = s.as_ref().map(|x| x.clone()).map_err(|e| anyhow::anyhow!("{e:#}"));
        (s, c)
    } else {
        tokio::join!(
            snapshot::fetch(&pair.left, st.cfg.concurrency, st.cfg.job_planning),
            snapshot::fetch(&pair.right, st.cfg.concurrency, st.cfg.job_planning)
        )
    };
    if st.generation.load(Ordering::SeqCst) != generation {
        info!("paire changée pendant la lecture : résultat écarté");
        return Ok(());
    }
    let res = match (l, r) {
        (Ok(l), Ok(r)) => {
            info!(
                "actualisation terminée en {:.1}s ({} erreurs de lecture)",
                t0.elapsed().as_secs_f32(),
                l.errors.len() + r.errors.len()
            );
            *st.snaps.write().await = Some((l, r));
            Ok(())
        }
        (Err(e), _) | (_, Err(e)) => Err(e),
    };
    *st.last_error.write().await = res.as_ref().err().map(|e| format!("{e:#}"));
    if let Err(e) = &res {
        error!("actualisation en échec : {e:#}");
    }
    res
}

async fn status(State(st): St) -> Json<Value> {
    let snaps = st.snaps.read().await;
    let fetched = snaps.as_ref().map(|(l, r)| {
        json!({
            "left": l.fetched_at.format("%d/%m/%Y %H:%M:%S").to_string(),
            "right": r.fetched_at.format("%d/%m/%Y %H:%M:%S").to_string(),
        })
    });
    let pair = st.pair().await;
    let env = st.store.lock().await.env.clone();
    let tr = Translator::new(&st.eqs.read().await);
    let env_right = env.as_deref().map(|e| tr.translate("environments", e));
    // Environnements du serveur de gauche, pour le choix du périmètre
    let envs: Vec<String> = snaps
        .as_ref()
        .and_then(|(l, _)| l.objects.get("environments"))
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    Json(json!({
        "env": env,
        "env_right": env_right,
        "envs": envs,
        "left": pair.as_ref().map(|p| p.left.name.clone()),
        "right": pair.as_ref().map(|p| p.right.name.clone()),
        "left_id": pair.as_ref().map(|p| p.left_id.clone()),
        "right_id": pair.as_ref().map(|p| p.right_id.clone()),
        "has_data": snaps.is_some(),
        "fetched": fetched,
        "refreshing": st.refresh_lock.try_lock().is_err(),
        "last_error": *st.last_error.read().await,
        "version": env!("CARGO_PKG_VERSION"),
        "types": snapshot::type_labels().iter().map(|(t, l)| json!({"type": t, "label": l})).collect::<Vec<_>>(),
    }))
}

async fn refresh(State(st): St) -> Result<Json<Value>, ApiError> {
    st.need_pair().await?;
    if st.refresh_lock.try_lock().is_err() {
        return Err(ApiError(StatusCode::CONFLICT, "une actualisation est déjà en cours".into()));
    }
    do_refresh(&st).await.map_err(err500)?;
    Ok(status(State(st)).await)
}

/// Rapport courant, avec l'environnement choisi (gauche, droite traduit).
async fn build_report(st: &AppState) -> Result<(compare::Report, Option<(String, String)>), ApiError> {
    let snaps = st.snaps.read().await;
    let Some((l, r)) = snaps.as_ref() else {
        return Err(ApiError(StatusCode::SERVICE_UNAVAILABLE, "aucune donnée : lancer une actualisation".into()));
    };
    let eqs = st.eqs.read().await;
    let ign = ignore::to_map(&st.ignore.read().await);
    let same = st.pair().await.is_some_and(|p| p.left_id == p.right_id);
    let env = st.store.lock().await.env.clone();
    let rep = compare::compare(l, r, &eqs, &ign, same, env.as_deref());
    let env = env.map(|e| {
        let right = Translator::new(&eqs).translate("environments", &e);
        (e, right)
    });
    Ok((rep, env))
}

async fn report(State(st): St) -> Result<Json<compare::Report>, ApiError> {
    Ok(Json(build_report(&st).await?.0))
}

/// Export Excel du rapport courant
async fn export_xlsx(State(st): St) -> Result<Response, ApiError> {
    let (rep, env) = build_report(&st).await?;
    let scope = env.as_ref().map(|(l, r)| export::EnvScope { left: l, right: r });
    let data = export::xlsx(&rep, scope).map_err(|e| err500(anyhow::anyhow!("export Excel : {e}")))?;
    let clean = |v: &Value| {
        v.get("name").and_then(|n| n.as_str()).unwrap_or("").chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect::<String>()
    };
    let mut fname = format!("vtom_compare_{}_{}", clean(&rep.left), clean(&rep.right));
    if let Some((e, _)) = &env {
        fname.push('_');
        fname.extend(e.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }));
    }
    fname.push_str(&chrono::Local::now().format("_%Y%m%d_%H%M").to_string());
    Ok((
        [
            (header::CONTENT_TYPE, "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{fname}.xlsx\"")),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        data,
    )
        .into_response())
}

#[derive(Deserialize)]
struct ObjQuery {
    side: String,
    #[serde(rename = "type")]
    obj_type: String,
    key: String,
}

async fn object(State(st): St, Query(q): Query<ObjQuery>) -> Result<Json<Value>, ApiError> {
    let snaps = st.snaps.read().await;
    let Some((l, r)) = snaps.as_ref() else {
        return Err(ApiError(StatusCode::SERVICE_UNAVAILABLE, "aucune donnée".into()));
    };
    let s = if q.side == "right" { r } else { l };
    s.objects
        .get(&q.obj_type)
        .and_then(|m| m.get(&q.key))
        .cloned()
        .map(Json)
        .ok_or(ApiError(StatusCode::NOT_FOUND, "objet introuvable".into()))
}

async fn get_eqs(State(st): St) -> Json<Vec<Equivalence>> {
    Json(st.eqs.read().await.clone())
}

async fn put_eqs(State(st): St, Json(mut list): Json<Vec<Equivalence>>) -> Result<Json<Vec<Equivalence>>, ApiError> {
    for e in list.iter_mut() {
        e.obj_type = e.obj_type.trim().to_string();
        e.left = e.left.trim().to_string();
        e.right = e.right.trim().to_string();
    }
    list.retain(|e| !e.obj_type.is_empty() && !e.left.is_empty() && !e.right.is_empty());
    let mut seen = std::collections::HashSet::new();
    for e in &list {
        if !seen.insert((e.obj_type.clone(), e.left.clone())) {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!("équivalence en double pour {} « {} »", e.obj_type, e.left),
            ));
        }
    }
    let pair = st.need_pair().await?;
    let path = servers::eq_path(&st.cfg.data_dir, &pair.left_id, &pair.right_id);
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| err500(e.into()))?;
    let tmp = path.with_extension("json.tmp");
    let txt = serde_json::to_string_pretty(&list).map_err(|e| err500(e.into()))?;
    std::fs::write(&tmp, txt).and_then(|_| std::fs::rename(&tmp, &path)).map_err(|e| err500(e.into()))?;
    info!("{} équivalence(s) enregistrée(s)", list.len());
    *st.eqs.write().await = list.clone();
    Ok(Json(list))
}

// ---------------------------------------------------------------------------
// Champs ignorés

/// Champs connus de chaque type d'objet, d'après la photographie courante
async fn fields(State(st): St) -> Json<Value> {
    let snaps = st.snaps.read().await;
    match snaps.as_ref() {
        Some((l, r)) => Json(json!(compare::field_catalog(l, r))),
        None => Json(json!({})),
    }
}

/// Clés de tous les objets de chaque côté, par type (suggestions de l'onglet Équivalences)
async fn keys(State(st): St) -> Json<Value> {
    let snaps = st.snaps.read().await;
    let side = |s: &Snapshot| -> Value {
        json!(s.objects.iter().map(|(t, m)| (t.clone(), m.keys().cloned().collect::<Vec<_>>())).collect::<BTreeMap<_, _>>())
    };
    match snaps.as_ref() {
        Some((l, r)) => Json(json!({ "left": side(l), "right": side(r) })),
        None => Json(json!({ "left": {}, "right": {} })),
    }
}

async fn get_ignore(State(st): St) -> Json<Vec<IgnoreRule>> {
    Json(st.ignore.read().await.clone())
}

async fn put_ignore(State(st): St, Json(mut list): Json<Vec<IgnoreRule>>) -> Result<Json<Vec<IgnoreRule>>, ApiError> {
    let types: std::collections::HashSet<&str> = snapshot::type_labels().iter().map(|(t, _)| *t).collect();
    for r in list.iter_mut() {
        r.obj_type = r.obj_type.trim().to_string();
        r.field = r.field.trim().trim_matches('.').to_string();
        r.comment = r.comment.trim().to_string();
    }
    list.retain(|r| !r.field.is_empty());
    let mut seen = std::collections::HashSet::new();
    for r in &list {
        if !types.contains(r.obj_type.as_str()) {
            return Err(ApiError(StatusCode::BAD_REQUEST, format!("type d'objet inconnu : {}", r.obj_type)));
        }
        if !seen.insert((r.obj_type.clone(), r.field.clone())) {
            return Err(ApiError(StatusCode::BAD_REQUEST, format!("champ en double : {} {}", r.obj_type, r.field)));
        }
    }
    list.sort_by(|a, b| (&a.obj_type, &a.field).cmp(&(&b.obj_type, &b.field)));
    ignore::save(&st.cfg.data_dir, &list).map_err(err500)?;
    info!("{} champ(s) ignoré(s) enregistré(s)", list.len());
    *st.ignore.write().await = list.clone();
    Ok(Json(list))
}

#[derive(Deserialize)]
struct ApplyGraph {
    kind: String,
    left_key: String,
    right_key: String,
    /// Noeuds ciblés (ident du rapport) ; absent = tous les noeuds déplacés du graphe.
    idents: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct ApplyReq {
    /// "l2r" : positions de gauche appliquées à droite ; "r2l" : l'inverse.
    direction: String,
    graphs: Vec<ApplyGraph>,
}

struct Op {
    kind: GraphKind,
    dst_key: String,
    node_id: String,
    path: String,
    body: Value,
    label: String,
}

async fn apply(State(st): St, Json(req): Json<ApplyReq>) -> Result<Json<Value>, ApiError> {
    let l2r = match req.direction.as_str() {
        "l2r" => true,
        "r2l" => false,
        _ => return Err(ApiError(StatusCode::BAD_REQUEST, "direction attendue : l2r ou r2l".into())),
    };
    let pair = st.need_pair().await?;
    // 1. Préparation des modifications à partir de la photographie courante.
    let mut ops = vec![];
    let mut skipped = vec![];
    {
        let snaps = st.snaps.read().await;
        let Some((l, r)) = snaps.as_ref() else {
            return Err(ApiError(StatusCode::SERVICE_UNAVAILABLE, "aucune donnée".into()));
        };
        let tr = Translator::new(&st.eqs.read().await);
        for g in &req.graphs {
            let Some(kind) = GraphKind::parse(&g.kind) else {
                skipped.push(format!("genre de graphe inconnu : {}", g.kind));
                continue;
            };
            let (Some(ln), Some(rn)) = (
                l.graphs.get(&(kind, g.left_key.clone())),
                r.graphs.get(&(kind, g.right_key.clone())),
            ) else {
                skipped.push(format!("graphe {} {} / {} absent d'un côté", kind.as_str(), g.left_key, g.right_key));
                continue;
            };
            for p in match_nodes(ln, rn, &tr) {
                if let Some(ids) = &g.idents {
                    if !ids.contains(&p.ident) {
                        continue;
                    }
                }
                let (Some(li), Some(ri)) = (p.left, p.right) else {
                    if g.idents.is_some() {
                        skipped.push(format!("{} : objet absent de l'autre serveur", p.ident));
                    }
                    continue;
                };
                let (src, dst, dst_key) = if l2r {
                    (&ln[li], &rn[ri], &g.right_key)
                } else {
                    (&rn[ri], &ln[li], &g.left_key)
                };
                let same = ["x", "y", "z"].iter().all(|k| src.get(*k) == dst.get(*k));
                if same {
                    continue;
                }
                let mut body = dst.clone();
                if let Value::Object(m) = &mut body {
                    m.remove("name");
                    for k in ["x", "y", "z"] {
                        m.insert(k.into(), src.get(k).cloned().unwrap_or(json!(0)));
                    }
                }
                let node_id = dst.get("id").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                ops.push(Op {
                    kind,
                    dst_key: dst_key.clone(),
                    path: kind.node_path(dst_key, &node_id),
                    node_id,
                    body,
                    label: p.ident.clone(),
                });
            }
        }
    }

    // 2. Écriture sur le serveur cible.
    let target = if l2r { &pair.right } else { &pair.left };
    let mut applied = vec![];
    let mut errors = vec![];
    for op in ops {
        match target.put(&op.path, &op.body).await {
            Ok(()) => {
                info!("{} : position appliquée à {} ({} {})", target.name, op.label, op.kind.as_str(), op.dst_key);
                applied.push(op);
            }
            Err(e) => {
                warn!("{e:#}");
                errors.push(format!("{} : {e:#}", op.label));
            }
        }
    }

    // 3. Mise à jour de la photographie du serveur cible.
    if !applied.is_empty() {
        let mut snaps = st.snaps.write().await;
        if let Some((l, r)) = snaps.as_mut() {
            // Même serveur des deux côtés : les deux photographies sont mises à jour
            let same = pair.left_id == pair.right_id;
            let targets: Vec<&mut Snapshot> = if same { vec![l, r] } else if l2r { vec![r] } else { vec![l] };
            for snap in targets {
            for op in &applied {
                if let Some(nodes) = snap.graphs.get_mut(&(op.kind, op.dst_key.clone())) {
                    for n in nodes.iter_mut() {
                        if n.get("id").and_then(|v| v.as_str()) == Some(op.node_id.as_str()) {
                            for k in ["x", "y", "z"] {
                                n[k] = op.body[k].clone();
                            }
                        }
                    }
                }
            }
            }
        }
    }

    Ok(Json(json!({
        "target": target.name,
        "applied": applied.iter().map(|o| &o.label).collect::<Vec<_>>(),
        "skipped": skipped,
        "errors": errors,
    })))
}

// ---------------------------------------------------------------------------
// Serveurs VTOM et paire comparée (les clés API ne sont jamais renvoyées)

fn server_json(s: &Server) -> Value {
    json!({ "id": s.id, "name": s.name, "url": s.url, "has_key": s.has_key() })
}

fn bad(e: anyhow::Error) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"))
}

fn in_pair(store: &Store, id: &str) -> bool {
    store.left.as_deref() == Some(id) || store.right.as_deref() == Some(id)
}

async fn list_servers(State(st): St) -> Json<Value> {
    let store = st.store.lock().await;
    Json(json!({
        "servers": store.servers.iter().map(server_json).collect::<Vec<_>>(),
        "left": store.left,
        "right": store.right,
    }))
}

#[derive(Deserialize)]
struct ServerReq {
    name: String,
    url: String,
    /// Absent ou vide en modification : clé conservée
    #[serde(default)]
    api_key: Option<String>,
}

fn clean(name: &str, url: &str) -> (String, String) {
    (name.trim().to_string(), url.trim().trim_end_matches('/').to_string())
}

async fn create_server(State(st): St, Json(req): Json<ServerReq>) -> Result<Json<Value>, ApiError> {
    let mut store = st.store.lock().await;
    let (name, url) = clean(&req.name, &req.url);
    let s = Server { id: store.new_id(), name, url, api_key: req.api_key.unwrap_or_default().trim().to_string() };
    store.validate(&s).map_err(bad)?;
    store.servers.push(s.clone());
    store.save(&st.cfg.data_dir).map_err(err500)?;
    info!("serveur ajouté : {} ({})", s.name, s.url);
    Ok(Json(server_json(&s)))
}

async fn update_server(
    State(st): St,
    Path(id): Path<String>,
    Json(req): Json<ServerReq>,
) -> Result<Json<Value>, ApiError> {
    let mut store = st.store.lock().await;
    let Some(old) = store.get(&id).cloned() else {
        return Err(ApiError(StatusCode::NOT_FOUND, "serveur introuvable".into()));
    };
    let (name, url) = clean(&req.name, &req.url);
    let key = req
        .api_key
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
        .unwrap_or_else(|| old.api_key.clone());
    let s = Server { id: id.clone(), name, url, api_key: key };
    store.validate(&s).map_err(bad)?;
    *store.servers.iter_mut().find(|x| x.id == id).unwrap() = s.clone();
    store.save(&st.cfg.data_dir).map_err(err500)?;
    info!("serveur modifié : {} ({})", s.name, s.url);
    // Serveur de la paire courante : paire reconstruite, et relue si l'accès a changé
    if in_pair(&store, &id) {
        let pair = build_pair(&st.cfg, &store).map_err(err500)?;
        drop(store);
        if old.url != s.url || old.api_key != s.api_key || st.pair().await.is_none() {
            st.switch_pair(pair).await.map_err(err500)?;
        } else {
            *st.pair.write().await = pair.map(Arc::new);
        }
    }
    Ok(Json(server_json(&s)))
}

async fn delete_server(State(st): St, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let mut store = st.store.lock().await;
    if in_pair(&store, &id) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "serveur en cours de comparaison : choisir une autre paire avant de le supprimer".into(),
        ));
    }
    let Some(s) = store.get(&id).cloned() else {
        return Err(ApiError(StatusCode::NOT_FOUND, "serveur introuvable".into()));
    };
    store.servers.retain(|x| x.id != id);
    store.save(&st.cfg.data_dir).map_err(err500)?;
    info!("serveur supprimé : {}", s.name);
    Ok(Json(json!({ "deleted": id })))
}

#[derive(Deserialize)]
struct TestReq {
    /// Serveur enregistré dont on reprend les valeurs non fournies (dont la clé)
    id: Option<String>,
    name: Option<String>,
    url: Option<String>,
    api_key: Option<String>,
}

async fn test_server(State(st): St, Json(req): Json<TestReq>) -> Result<Json<Value>, ApiError> {
    let base = {
        let store = st.store.lock().await;
        req.id.as_deref().and_then(|id| store.get(id).cloned())
    };
    let pick = |v: Option<String>, d: Option<String>| v.map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).or(d);
    let s = Server {
        id: String::new(),
        name: pick(req.name, base.as_ref().map(|b| b.name.clone())).unwrap_or_else(|| "test".into()),
        url: pick(req.url, base.as_ref().map(|b| b.url.clone())).unwrap_or_default(),
        api_key: pick(req.api_key, base.as_ref().map(|b| b.api_key.clone())).unwrap_or_default(),
    };
    if !s.url.starts_with("http") {
        return Err(ApiError(StatusCode::BAD_REQUEST, "URL attendue (https://…:30002/vtom/public)".into()));
    }
    if !s.has_key() {
        return Err(ApiError(StatusCode::BAD_REQUEST, "clé API manquante".into()));
    }
    let c = client(&st.cfg, &s).map_err(err500)?;
    match c.version().await {
        Ok(v) => Ok(Json(json!({ "ok": true, "version": v }))),
        Err(e) => Ok(Json(json!({ "ok": false, "error": format!("{e:#}") }))),
    }
}

#[derive(Deserialize)]
struct PairReq {
    left: String,
    right: String,
}

async fn set_pair(State(st): St, Json(req): Json<PairReq>) -> Result<Json<Value>, ApiError> {
    let mut store = st.store.lock().await;
    for id in [&req.left, &req.right] {
        match store.get(id) {
            None => return Err(ApiError(StatusCode::BAD_REQUEST, format!("serveur inconnu : {id}"))),
            Some(s) if !s.has_key() => {
                return Err(ApiError(StatusCode::BAD_REQUEST, format!("clé API manquante pour {}", s.name)))
            }
            _ => {}
        }
    }
    // Les environnements sont propres au serveur de gauche : choix effacé s'il change
    if store.left.as_deref() != Some(req.left.as_str()) {
        store.env = None;
    }
    store.left = Some(req.left.clone());
    store.right = Some(req.right.clone());
    store.save(&st.cfg.data_dir).map_err(err500)?;
    let pair = build_pair(&st.cfg, &store).map_err(err500)?;
    info!("paire comparée : {} <-> {}", store.get(&req.left).unwrap().name, store.get(&req.right).unwrap().name);
    drop(store);
    st.switch_pair(pair).await.map_err(err500)?;
    Ok(status(State(st)).await)
}

#[derive(Deserialize)]
struct EnvReq {
    /// Nom de l'environnement côté gauche ; absent ou vide : tous les environnements
    env: Option<String>,
}

/// Choix de l'environnement comparé : appliqué au rapport, sans relire les serveurs
async fn set_env(State(st): St, Json(req): Json<EnvReq>) -> Result<Json<Value>, ApiError> {
    st.need_pair().await?;
    let env = req.env.map(|e| e.trim().to_string()).filter(|e| !e.is_empty());
    let mut store = st.store.lock().await;
    store.env = env.clone();
    store.save(&st.cfg.data_dir).map_err(err500)?;
    drop(store);
    info!("environnement comparé : {}", env.as_deref().unwrap_or("tous"));
    Ok(status(State(st)).await)
}
