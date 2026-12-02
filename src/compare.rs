//! Équivalences de noms et calcul des différences entre deux photographies.
use crate::snapshot::{type_labels, GraphKind, Snapshot};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Equivalence {
    /// Type d'objet : environments, applications, jobs, resources, queues, dates…
    #[serde(rename = "type")]
    pub obj_type: String,
    /// Clé côté gauche (ex : DEVELOPPEMENT, ou DEVELOPPEMENT/APP_1)
    pub left: String,
    /// Clé côté droit (ex : PRODUCTION)
    pub right: String,
    #[serde(default)]
    pub comment: String,
}

/// Traduit une clé du référentiel de gauche vers celui de droite.
pub struct Translator {
    map: HashMap<(String, String), String>,
    /// Clés de droite des équivalences (pour le périmètre d'un serveur comparé à lui-même)
    rights: HashSet<(String, String)>,
}

/// Champs de premier niveau qui désignent un autre objet : on les traduit avant comparaison.
const REF_FIELDS: &[(&str, &str)] = &[
    ("date", "dates"),
    ("queue", "queues"),
    ("submitUnit", "submitUnits"),
    ("calendar", "calendars"),
    ("agent", "agents"),
    ("resource", "resources"),
    ("context", "contexts"),
    ("holidaysGroup", "holidaysGroups"),
    ("view", "views"),
];

/// Champs qui composent la clé : déjà comparés via la clé.
const KEY_FIELDS: &[&str] = &["name", "environment", "application"];

fn scope_type(depth: usize) -> &'static str {
    match depth {
        1 => "environments",
        2 => "applications",
        _ => "jobs",
    }
}

impl Translator {
    pub fn new(eqs: &[Equivalence]) -> Self {
        let map = eqs
            .iter()
            .map(|e| ((e.obj_type.clone(), e.left.clone()), e.right.clone()))
            .collect();
        let rights = eqs.iter().map(|e| (e.obj_type.clone(), e.right.clone())).collect();
        Self { map, rights }
    }

    /// Un serveur comparé à lui-même : seuls comptent les objets couverts par une équivalence
    /// (l'objet lui-même ou un environnement / une application qui le contient), du côté voulu.
    pub fn in_scope(&self, right: bool, ty: &str, key: &str) -> bool {
        let hit = |t: &str, k: &str| {
            let k = (t.to_string(), k.to_string());
            if right { self.rights.contains(&k) } else { self.map.contains_key(&k) }
        };
        if hit(ty, key) {
            return true;
        }
        let path = key.split_once('#').map(|(p, _)| p).unwrap_or(key);
        if path != key && hit(scope_type(path.split('/').count()), path) {
            return true;
        }
        let parts: Vec<&str> = path.split('/').collect();
        (1..parts.len()).any(|n| hit(scope_type(n), &parts[..n].join("/")))
    }
}

/// L'objet appartient à l'environnement `env` : l'environnement lui-même, ou un objet dont la clé
/// commence par « ENV/ » (applications, jobs, liens, queues…) ou « ENV# » (variables).
pub fn in_env(ty: &str, key: &str, env: &str) -> bool {
    (ty == "environments" && key == env)
        || key.strip_prefix(env).is_some_and(|rest| rest.starts_with('/') || rest.starts_with('#'))
}

/// Champs (à tout niveau d'un objet) qui désignent un objet global, et son type.
const LINK_FIELDS: &[(&str, &str)] = &[
    ("date", "dates"),
    ("queue", "queues"),
    ("submitUnit", "submitUnits"),
    ("calendar", "calendars"),
    ("agent", "agents"),
    ("agents", "agents"),
    ("user", "users"),
    ("resource", "resources"),
    ("resources", "resources"),
    ("expectedResources", "resources"),
    ("context", "contexts"),
    ("contexts", "contexts"),
    ("instruction", "instructions"),
    ("instructions", "instructions"),
    ("alarm", "alarms"),
    ("alarms", "alarms"),
    ("view", "views"),
    ("views", "views"),
    ("holidaysGroup", "holidaysGroups"),
    ("holidaysGroups", "holidaysGroups"),
    ("icon", "icons"),
    ("token", "tokens"),
    ("tokens", "tokens"),
    ("commandList", "commandLists"),
];

/// Noms désignés par la valeur d'un champ de lien : chaîne, liste de chaînes, ou objets (name / resource).
fn ref_names(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(x) if !x.is_empty() => out.push(x.clone()),
        Value::Array(a) => a.iter().for_each(|x| ref_names(x, out)),
        Value::Object(m) => {
            for k in ["name", "resource"] {
                if let Some(Value::String(x)) = m.get(k) {
                    out.push(x.clone());
                }
            }
        }
        _ => {}
    }
}

/// Ressources citées dans un texte sous la forme {NOM} (script, paramètres…).
fn text_tokens(t: &str, out: &mut Vec<String>) {
    let mut rest = t;
    while let Some(i) = rest.find('{') {
        rest = &rest[i + 1..];
        let Some(j) = rest.find('}') else { break };
        let tok = &rest[..j];
        if !tok.is_empty() && tok.chars().all(|c| c.is_alphanumeric() || "_-.".contains(c)) {
            out.push(tok.to_string());
        }
        rest = &rest[j + 1..];
    }
}

/// Références (type, nom) d'un objet vers d'autres objets.
fn refs_of(v: &Value, out: &mut Vec<(&'static str, String)>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                if let Some((_, ty)) = LINK_FIELDS.iter().find(|(f, _)| f == k) {
                    let mut names = vec![];
                    ref_names(x, &mut names);
                    out.extend(names.into_iter().map(|n| (*ty, n)));
                }
                refs_of(x, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| refs_of(x, out)),
        Value::String(t) => {
            let mut names = vec![];
            text_tokens(t, &mut names);
            out.extend(names.into_iter().map(|n| ("resources", n)));
        }
        _ => {}
    }
}

/// L'objet cite l'environnement ou l'un de ses objets (hors son propre nom) : alarme, consigne, vue…
fn mentions_env(v: &Value, env: &str, top: bool) -> bool {
    match v {
        Value::String(x) => in_env("environments", x, env) || in_env("", x, env),
        Value::Array(a) => a.iter().any(|x| mentions_env(x, env, false)),
        Value::Object(m) => m.iter().any(|(k, x)| !(top && k == "name") && mentions_env(x, env, false)),
        _ => false,
    }
}

/// Objets d'une photographie liés à l'environnement `env` : ceux qu'il contient, les objets globaux
/// qu'ils désignent (en cascade : unité de soumission → agents, calendrier → groupes de jours fériés
/// → jours fériés « GROUPE_… »), et les objets globaux qui citent l'environnement ou son contenu.
pub fn linked(snap: &Snapshot, env: &str) -> HashSet<(String, String)> {
    let mut set: HashSet<(String, String)> = HashSet::new();
    let mut todo: Vec<(String, String)> = vec![];
    let add = |set: &mut HashSet<(String, String)>, todo: &mut Vec<(String, String)>, ty: &str, key: &str| {
        let k = (ty.to_string(), key.to_string());
        if snap.objects.get(ty).is_some_and(|m| m.contains_key(key)) && set.insert(k.clone()) {
            todo.push(k);
        }
    };
    for (ty, m) in &snap.objects {
        for (key, v) in m {
            if in_env(ty, key, env) || (ty != "environments" && !key.contains('/') && mentions_env(v, env, true)) {
                add(&mut set, &mut todo, ty, key);
            }
        }
    }
    while let Some((ty, key)) = todo.pop() {
        let v = &snap.objects[&ty][&key];
        let mut refs = vec![];
        refs_of(v, &mut refs);
        for (rty, name) in refs {
            // Calendrier désigné avec son année (« Tous-les-jours/2026 ») ; objet propre à l'environnement (« ENV/q »)
            let base = name.split_once('/').map(|(b, _)| b.to_string());
            for cand in [Some(format!("{env}/{name}")), Some(name.clone()), base].into_iter().flatten() {
                if snap.objects.get(rty).is_some_and(|m| m.contains_key(&cand)) {
                    add(&mut set, &mut todo, rty, &cand);
                    break;
                }
            }
        }
        if ty == "holidaysGroups" {
            let pre = format!("{key}_");
            let days: Vec<String> =
                snap.objects.get("holidays").map(|m| m.keys().filter(|k| k.starts_with(&pre)).cloned().collect()).unwrap_or_default();
            for d in days {
                add(&mut set, &mut todo, "holidays", &d);
            }
        }
    }
    set
}

/// Périmètre d'un environnement choisi à gauche (traduit à droite par les équivalences) : objets liés
/// de chaque côté ; un objet lié d'un seul côté est gardé des deux, pour faire apparaître l'écart.
pub struct EnvFilter {
    left_set: HashSet<(String, String)>,
    right_set: HashSet<(String, String)>,
    /// Objets liés à gauche, traduits en clés de droite
    left_as_right: HashSet<(String, String)>,
}

impl EnvFilter {
    pub fn new(env: &str, tr: &Translator, l: &Snapshot, r: &Snapshot) -> Self {
        let right = tr.translate("environments", env);
        let left_set = linked(l, env);
        let right_set = linked(r, &right);
        let left_as_right = left_set.iter().map(|(t, k)| (t.clone(), tr.translate(t, k))).collect();
        Self { left_set, right_set, left_as_right }
    }
    fn keep(&self, right: bool, tr: &Translator, ty: &str, key: &str) -> bool {
        let k = (ty.to_string(), key.to_string());
        if right {
            self.right_set.contains(&k) || self.left_as_right.contains(&k)
        } else {
            self.left_set.contains(&k) || self.right_set.contains(&(ty.to_string(), tr.translate(ty, key)))
        }
    }
}

impl Translator {
    pub fn translate(&self, ty: &str, key: &str) -> String {
        if let Some(r) = self.map.get(&(ty.to_string(), key.to_string())) {
            return r.clone();
        }
        // Variables : "CHEMIN#NOM" — on traduit le chemin du porteur.
        if let Some((path, var)) = key.split_once('#') {
            let depth = path.split('/').count();
            return format!("{}#{}", self.translate(scope_type(depth), path), var);
        }
        // Serveurs d'application "soustype:nom" et objets globaux : pas de parent.
        match key.rsplit_once('/') {
            Some((parent, last)) => {
                let depth = parent.split('/').count();
                format!("{}/{}", self.translate(scope_type(depth), parent), last)
            }
            None => key.to_string(),
        }
    }
}

#[derive(Serialize)]
pub struct FieldDiff {
    pub field: String,
    pub left: Value,
    pub right: Value,
}

#[derive(Serialize)]
pub struct ObjDiff {
    pub left_key: String,
    pub right_key: String,
    pub diffs: Vec<FieldDiff>,
}

#[derive(Serialize)]
pub struct TypeReport {
    #[serde(rename = "type")]
    pub obj_type: String,
    pub label: String,
    pub left_count: usize,
    pub right_count: usize,
    pub identical: usize,
    /// Clés des objets identiques (gauche, droite), pour la recherche
    pub identical_keys: Vec<(String, String)>,
    pub only_left: Vec<String>,
    pub only_right: Vec<String>,
    pub different: Vec<ObjDiff>,
}

#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
pub struct Pos {
    pub x: i64,
    pub y: i64,
    pub z: i64,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum NodeStatus {
    Same,
    Moved,
    OnlyLeft,
    OnlyRight,
}

#[derive(Serialize)]
pub struct NodeReport {
    /// Identifiant stable de la paire (pour l'application ciblée)
    pub ident: String,
    pub node_type: String,
    pub label: String,
    pub left_name: Option<String>,
    pub right_name: Option<String>,
    pub left: Option<Pos>,
    pub right: Option<Pos>,
    pub status: NodeStatus,
    pub label_differs: bool,
}

#[derive(Serialize)]
pub struct GraphReport {
    pub kind: GraphKind,
    pub left_key: Option<String>,
    pub right_key: Option<String>,
    pub moved: usize,
    pub only_left: usize,
    pub only_right: usize,
    pub nodes: Vec<NodeReport>,
}

#[derive(Serialize)]
pub struct Report {
    pub left: Value,
    pub right: Value,
    pub objects: Vec<TypeReport>,
    pub graphs: Vec<GraphReport>,
    pub errors: Vec<String>,
}

fn pos(n: &Value) -> Pos {
    let g = |k: &str| n.get(k).and_then(|v| v.as_i64()).unwrap_or(0);
    Pos { x: g("x"), y: g("y"), z: g("z") }
}

fn s(n: &Value, k: &str) -> String {
    n.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string()
}

fn norm_label(l: &str) -> String {
    l.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Libellé lisible d'une légende (sans balises HTML).
pub fn plain_label(l: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in l.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    let t = norm_label(&out);
    if t.chars().count() > 80 {
        format!("{}…", t.chars().take(80).collect::<String>())
    } else {
        t
    }
}

fn node_obj_type(t: &str) -> Option<&'static str> {
    match t {
        "app" => Some("applications"),
        "job" => Some("jobs"),
        _ => None,
    }
}

/// Paire de noeuds appariés (index dans chaque liste).
pub struct NodePair {
    pub ident: String,
    pub left: Option<usize>,
    pub right: Option<usize>,
}

/// Apparie les noeuds : objets (app, job) par nom traduit, légendes par id puis par texte.
pub fn match_nodes(left: &[Value], right: &[Value], tr: &Translator) -> Vec<NodePair> {
    let mut pairs = vec![];
    let mut used_r: HashSet<usize> = HashSet::new();
    let mut r_by_name: HashMap<(String, String), usize> = HashMap::new();
    let mut r_by_id: HashMap<String, usize> = HashMap::new();
    for (i, n) in right.iter().enumerate() {
        let t = s(n, "type");
        if node_obj_type(&t).is_some() && !s(n, "name").is_empty() {
            r_by_name.insert((t, s(n, "name")), i);
        } else {
            r_by_id.insert(s(n, "id"), i);
        }
    }
    let mut pending_free: Vec<usize> = vec![];
    for (i, n) in left.iter().enumerate() {
        let t = s(n, "type");
        if let Some(ot) = node_obj_type(&t).filter(|_| !s(n, "name").is_empty()) {
            let rn = tr.translate(ot, &s(n, "name"));
            let ri = r_by_name.get(&(t.clone(), rn)).copied().filter(|r| !used_r.contains(r));
            if let Some(r) = ri {
                used_r.insert(r);
            }
            pairs.push(NodePair { ident: format!("{t}:{}", s(n, "name")), left: Some(i), right: ri });
        } else if let Some(&r) = r_by_id.get(&s(n, "id")).filter(|r| !used_r.contains(r)) {
            used_r.insert(r);
            pairs.push(NodePair { ident: format!("{t}:{}", s(n, "id")), left: Some(i), right: Some(r) });
        } else {
            pending_free.push(i);
        }
    }
    // Légendes sans id commun : même type et même texte.
    for i in pending_free {
        let n = &left[i];
        let t = s(n, "type");
        let lab = norm_label(&s(n, "label"));
        let ri = right.iter().enumerate().find_map(|(r, m)| {
            (!used_r.contains(&r)
                && node_obj_type(&s(m, "type")).is_none()
                && s(m, "type") == t
                && norm_label(&s(m, "label")) == lab)
                .then_some(r)
        });
        if let Some(r) = ri {
            used_r.insert(r);
        }
        pairs.push(NodePair { ident: format!("{t}:{}", s(n, "id")), left: Some(i), right: ri });
    }
    for (r, n) in right.iter().enumerate() {
        if !used_r.contains(&r) {
            let t = s(n, "type");
            let id = if node_obj_type(&t).is_some() && !s(n, "name").is_empty() {
                s(n, "name")
            } else {
                s(n, "id")
            };
            pairs.push(NodePair { ident: format!("R|{t}:{id}"), left: None, right: Some(r) });
        }
    }
    pairs
}

fn graph_report(kind: GraphKind, lk: Option<String>, rk: Option<String>, l: &[Value], r: &[Value], tr: &Translator) -> GraphReport {
    let mut nodes = vec![];
    for p in match_nodes(l, r, tr) {
        let ln = p.left.map(|i| &l[i]);
        let rn = p.right.map(|i| &r[i]);
        let any = ln.or(rn).unwrap();
        let lp = ln.map(pos);
        let rp = rn.map(pos);
        let status = match (lp, rp) {
            (Some(a), Some(b)) if a == b => NodeStatus::Same,
            (Some(_), Some(_)) => NodeStatus::Moved,
            (Some(_), None) => NodeStatus::OnlyLeft,
            _ => NodeStatus::OnlyRight,
        };
        let label_differs = match (ln, rn) {
            (Some(a), Some(b)) => norm_label(&s(a, "label")) != norm_label(&s(b, "label")),
            _ => false,
        };
        let t = s(any, "type");
        let label = if node_obj_type(&t).is_some() { s(any, "label") } else { plain_label(&s(any, "label")) };
        nodes.push(NodeReport {
            ident: p.ident,
            node_type: t,
            label,
            left_name: ln.map(|n| s(n, "name")).filter(|x| !x.is_empty()),
            right_name: rn.map(|n| s(n, "name")).filter(|x| !x.is_empty()),
            left: lp,
            right: rp,
            status,
            label_differs,
        });
    }
    let count = |st: NodeStatus| nodes.iter().filter(|n| n.status == st).count();
    GraphReport {
        kind,
        left_key: lk,
        right_key: rk,
        moved: count(NodeStatus::Moved),
        only_left: count(NodeStatus::OnlyLeft),
        only_right: count(NodeStatus::OnlyRight),
        nodes,
    }
}

/// Aplatit un JSON en chemins pointés. Les tableaux d'objets nommés sont indexés par nom.
fn flatten(v: &Value, prefix: &str, out: &mut BTreeMap<String, Value>) {
    match v {
        Value::Object(m) => {
            if m.is_empty() && !prefix.is_empty() {
                out.insert(prefix.to_string(), json!({}));
            }
            for (k, x) in m {
                let p = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                flatten(x, &p, out);
            }
        }
        Value::Array(a) => {
            if a.is_empty() {
                out.insert(prefix.to_string(), json!([]));
                return;
            }
            let named = a.iter().all(|x| x.get("name").and_then(|n| n.as_str()).is_some());
            for (i, x) in a.iter().enumerate() {
                let p = if named {
                    format!("{prefix}[{}]", x["name"].as_str().unwrap())
                } else if x.is_object() || x.is_array() {
                    format!("{prefix}[{i}]")
                } else {
                    // Tableau de scalaires : comparé comme un tout, trié.
                    let mut items: Vec<String> = a.iter().map(|y| y.to_string()).collect();
                    items.sort();
                    out.insert(prefix.to_string(), Value::String(items.join(", ")));
                    return;
                };
                flatten(x, &p, out);
            }
        }
        _ => {
            out.insert(prefix.to_string(), v.clone());
        }
    }
}

fn ignored(field: &str, ignore: &[String]) -> bool {
    let top = field.split(['.', '[']).next().unwrap_or(field);
    KEY_FIELDS.contains(&top)
        || ignore.iter().any(|i| field == i || field.starts_with(&format!("{i}.")) || field.starts_with(&format!("{i}[")))
}

fn diff_objects(l: &Value, r: &Value, ignore: &[String], tr: &Translator) -> Vec<FieldDiff> {
    let mut l = l.clone();
    if let Value::Object(m) = &mut l {
        for (f, ty) in REF_FIELDS {
            if let Some(Value::String(v)) = m.get_mut(*f) {
                *v = tr.translate(ty, v);
            }
        }
    }
    let (mut fl, mut fr) = (BTreeMap::new(), BTreeMap::new());
    flatten(&l, "", &mut fl);
    flatten(r, "", &mut fr);
    let keys: std::collections::BTreeSet<&String> = fl.keys().chain(fr.keys()).collect();
    keys.into_iter()
        .filter(|k| !ignored(k, ignore))
        .filter_map(|k| {
            let a = fl.get(k).cloned().unwrap_or(Value::Null);
            let b = fr.get(k).cloned().unwrap_or(Value::Null);
            (a != b).then(|| FieldDiff { field: k.clone(), left: a, right: b })
        })
        .collect()
}

fn summary(s: &Snapshot) -> Value {
    json!({
        "name": s.server,
        "version": s.version,
        "fetched_at": s.fetched_at.format("%d/%m/%Y %H:%M:%S").to_string(),
        "errors": s.errors.len(),
    })
}

/// `same_server` : les deux côtés sont le même serveur ; seuls les objets couverts par les
/// équivalences sont comparés (sinon chaque objet serait comparé à lui-même).
pub fn compare(
    l: &Snapshot,
    r: &Snapshot,
    eqs: &[Equivalence],
    ignore: &HashMap<String, Vec<String>>,
    same_server: bool,
    env: Option<&str>,
) -> Report {
    let tr = Translator::new(eqs);
    let ef = env.map(|e| EnvFilter::new(e, &tr, l, r));
    // Côté gauche ou droit : objet retenu par le périmètre (même serveur) et par l'environnement choisi
    let keep = |right: bool, ty: &str, key: &str| {
        (!same_server || tr.in_scope(right, ty, key)) && ef.as_ref().is_none_or(|f| f.keep(right, &tr, ty, key))
    };
    let empty = BTreeMap::new();
    let mut objects = vec![];
    for (ty, label) in type_labels() {
        let lall = l.objects.get(ty).unwrap_or(&empty);
        let rall = r.objects.get(ty).unwrap_or(&empty);
        let lm: BTreeMap<&String, &Value> = lall.iter().filter(|(k, _)| keep(false, ty, k)).collect();
        let rm: BTreeMap<&String, &Value> = rall.iter().filter(|(k, _)| keep(true, ty, k)).collect();
        let ign = ignore.get(ty).cloned().unwrap_or_default();
        let mut seen_r = HashSet::new();
        let mut rep = TypeReport {
            obj_type: ty.into(),
            label: label.into(),
            left_count: lm.len(),
            right_count: rm.len(),
            identical: 0,
            identical_keys: vec![],
            only_left: vec![],
            only_right: vec![],
            different: vec![],
        };
        for (lk, lv) in &lm {
            let (lk, lv) = (*lk, *lv);
            let rk = tr.translate(ty, lk);
            match rm.get(&rk) {
                Some(rv) => {
                    seen_r.insert(rk.clone());
                    let d = diff_objects(lv, rv, &ign, &tr);
                    if d.is_empty() {
                        rep.identical += 1;
                        rep.identical_keys.push((lk.clone(), rk));
                    } else {
                        rep.different.push(ObjDiff { left_key: lk.clone(), right_key: rk, diffs: d });
                    }
                }
                None => rep.only_left.push(lk.clone()),
            }
        }
        rep.only_right = rm.keys().filter(|k| !seen_r.contains(**k)).map(|k| (*k).clone()).collect();
        objects.push(rep);
    }

    let mut graphs = vec![];
    let mut seen_r = HashSet::new();
    for ((kind, lk), ln) in &l.graphs {
        if !keep(false, kind.object_type(), lk) {
            continue;
        }
        let rk = tr.translate(kind.object_type(), lk);
        match r.graphs.get(&(*kind, rk.clone())) {
            Some(rn) => {
                seen_r.insert((*kind, rk.clone()));
                graphs.push(graph_report(*kind, Some(lk.clone()), Some(rk), ln, rn, &tr));
            }
            None => graphs.push(graph_report(*kind, Some(lk.clone()), None, ln, &[], &tr)),
        }
    }
    for ((kind, rk), rn) in &r.graphs {
        if !keep(true, kind.object_type(), rk) {
            continue;
        }
        if !seen_r.contains(&(*kind, rk.clone())) {
            graphs.push(graph_report(*kind, None, Some(rk.clone()), &[], rn, &tr));
        }
    }

    let mut errors: Vec<String> = l.errors.iter().map(|e| format!("[{}] {e}", l.server)).collect();
    errors.extend(r.errors.iter().map(|e| format!("[{}] {e}", r.server)));
    Report { left: summary(l), right: summary(r), objects, graphs, errors }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eq(t: &str, l: &str, r: &str) -> Equivalence {
        Equivalence { obj_type: t.into(), left: l.into(), right: r.into(), comment: String::new() }
    }

    #[test]
    fn translate_cascade() {
        let tr = Translator::new(&[
            eq("environments", "DEVELOPPEMENT", "PRODUCTION"),
            eq("applications", "DEVELOPPEMENT/APP_X", "PRODUCTION/APP_Y"),
            eq("queues", "q_dev", "q_prod"),
        ]);
        assert_eq!(tr.translate("environments", "DEVELOPPEMENT"), "PRODUCTION");
        assert_eq!(tr.translate("applications", "DEVELOPPEMENT/APP_1"), "PRODUCTION/APP_1");
        assert_eq!(tr.translate("jobs", "DEVELOPPEMENT/APP_1/J"), "PRODUCTION/APP_1/J");
        assert_eq!(tr.translate("jobs", "DEVELOPPEMENT/APP_X/J"), "PRODUCTION/APP_Y/J");
        assert_eq!(tr.translate("variables", "DEVELOPPEMENT/APP_X#V"), "PRODUCTION/APP_Y#V");
        assert_eq!(tr.translate("variables", "DEVELOPPEMENT#V"), "PRODUCTION#V");
        assert_eq!(tr.translate("queues", "DEVELOPPEMENT/q"), "PRODUCTION/q");
        assert_eq!(tr.translate("queues", "q_dev"), "q_prod");
        assert_eq!(tr.translate("agents", "a"), "a");
    }

    #[test]
    fn diff_with_reference_translation() {
        let tr = Translator::new(&[eq("dates", "D_DEV", "D_PROD")]);
        let l = json!({"name":"E","date":"D_DEV","queue":"q1","x":{"a":1}});
        let r = json!({"name":"E","date":"D_PROD","queue":"q2","x":{"a":1}});
        let d = diff_objects(&l, &r, &[], &tr);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].field, "queue");
    }

    #[test]
    fn node_matching() {
        let tr = Translator::new(&[eq("environments", "DEV", "PROD")]);
        let l = vec![
            json!({"id":"G1","type":"app","name":"DEV/A","label":"A","x":1,"y":2,"z":0}),
            json!({"id":"C1","type":"com","label":"<p>Note</p>","x":5,"y":5,"z":1}),
            json!({"id":"C9","type":"com","label":"  autre   légende ","x":7,"y":7,"z":1}),
        ];
        let r = vec![
            json!({"id":"X","type":"app","name":"PROD/A","label":"A","x":3,"y":2,"z":0}),
            json!({"id":"C1","type":"com","label":"<p>Note</p>","x":5,"y":5,"z":1}),
            json!({"id":"C2","type":"com","label":"autre légende","x":0,"y":0,"z":1}),
            json!({"id":"G2","type":"app","name":"PROD/B","label":"B","x":0,"y":0,"z":0}),
        ];
        let g = graph_report(GraphKind::Env, Some("DEV".into()), Some("PROD".into()), &l, &r, &tr);
        assert_eq!(g.moved, 2);
        assert_eq!(g.only_right, 1);
        assert_eq!(g.only_left, 0);
        assert!(g.nodes.iter().any(|n| n.ident == "com:C1" && n.status == NodeStatus::Same));
    }
}

/// Champs connus par type d'objet (pour choisir un champ à ignorer) : chemins présents dans les
/// objets des deux serveurs, coupés avant le premier élément de tableau, avec tous leurs parents
/// (ignorer « planning » ignore tout le planning).
pub fn field_catalog(l: &Snapshot, r: &Snapshot) -> BTreeMap<String, Vec<String>> {
    let mut cat: BTreeMap<String, std::collections::BTreeSet<String>> = BTreeMap::new();
    for snap in [l, r] {
        for (ty, objs) in &snap.objects {
            let set = cat.entry(ty.clone()).or_default();
            for v in objs.values() {
                let mut flat = BTreeMap::new();
                flatten(v, "", &mut flat);
                for path in flat.keys() {
                    let base = path.split('[').next().unwrap_or(path);
                    let mut acc = String::new();
                    for seg in base.split('.') {
                        if !acc.is_empty() {
                            acc.push('.');
                        }
                        acc.push_str(seg);
                        if !acc.is_empty() && !ignored(&acc, &[]) {
                            set.insert(acc.clone());
                        }
                    }
                }
            }
        }
    }
    cat.into_iter().map(|(k, v)| (k, v.into_iter().collect())).collect()
}

#[cfg(test)]
mod scope_tests {
    use super::*;
    #[test]
    fn perimetre_meme_serveur() {
        let tr = Translator::new(&[Equivalence {
            obj_type: "environments".into(),
            left: "DEV".into(),
            right: "PROD".into(),
            comment: String::new(),
        }]);
        assert!(tr.in_scope(false, "environments", "DEV"));
        assert!(tr.in_scope(false, "jobs", "DEV/APP/JOB"));
        assert!(tr.in_scope(false, "variables", "DEV/APP#V"));
        assert!(!tr.in_scope(false, "jobs", "PROD/APP/JOB"));
        assert!(tr.in_scope(true, "applications", "PROD/APP"));
        assert!(!tr.in_scope(true, "applications", "DEV/APP"));
        assert!(!tr.in_scope(false, "queues", "Q1"));
    }

    #[test]
    fn filtre_environnement() {
        assert!(in_env("environments", "DEV", "DEV"));
        assert!(in_env("applications", "DEV/APP", "DEV"));
        assert!(in_env("jobs", "DEV/APP/JOB", "DEV"));
        assert!(in_env("variables", "DEV#V", "DEV"));
        assert!(in_env("queues", "DEV/q", "DEV"));
        assert!(!in_env("environments", "DEV2", "DEV"));
        assert!(!in_env("applications", "DEV2/APP", "DEV"));
        assert!(!in_env("agents", "DEV", "DEV"));
        assert!(!in_env("queues", "q", "DEV"));
        let tr = Translator::new(&[Equivalence {
            obj_type: "environments".into(),
            left: "DEV".into(),
            right: "PROD".into(),
            comment: String::new(),
        }]);
        let snap = |env: &str, queue: &str| {
            let mut s = Snapshot {
                server: "t".into(),
                version: Value::Null,
                fetched_at: chrono::Local::now(),
                objects: BTreeMap::new(),
                graphs: BTreeMap::new(),
                errors: vec![],
            };
            let mut put = |ty: &str, k: &str, v: Value| {
                s.objects.entry(ty.into()).or_default().insert(k.into(), v);
            };
            put("environments", env, json!({"name": env, "queue": queue, "submitUnit": "SU", "calendar": "CAL/2026"}));
            put("environments", "AUTRE", json!({"name": "AUTRE", "queue": "q_autre"}));
            put("jobs", &format!("{env}/APP/J"), json!({"name": "J", "jobTypeParameters": {"parameters": ["{RES_1}"]},
                "expectedResources": [{"name": "RES_2"}]}));
            put("queues", queue, json!({"name": queue}));
            put("queues", "q_autre", json!({"name": "q_autre"}));
            put("submitUnits", "SU", json!({"name": "SU", "agents": ["AG"]}));
            put("agents", "AG", json!({"name": "AG"}));
            put("agents", "AG2", json!({"name": "AG2"}));
            put("calendars", "CAL", json!({"name": "CAL", "holidaysGroups": ["FR"]}));
            put("holidaysGroups", "FR", json!({"name": "FR"}));
            put("holidays", "FR_NOEL", json!({"name": "FR_NOEL"}));
            put("holidays", "BE_NOEL", json!({"name": "BE_NOEL"}));
            put("resources", "RES_1", json!({"name": "RES_1"}));
            put("resources", "RES_2", json!({"name": "RES_2"}));
            put("alarms", "AL", json!({"name": "AL", "filter": {"objects": [format!("{env}/APP")]}}));
            put("alarms", "AL2", json!({"name": "AL2", "filter": {"objects": ["AUTRE/X"]}}));
            s
        };
        let (l, r) = (snap("DEV", "q_dev"), snap("PROD", "q_prod"));
        let ls = linked(&l, "DEV");
        for k in [("queues", "q_dev"), ("submitUnits", "SU"), ("agents", "AG"), ("calendars", "CAL"), ("holidaysGroups", "FR"),
            ("holidays", "FR_NOEL"), ("resources", "RES_1"), ("resources", "RES_2"), ("alarms", "AL"), ("jobs", "DEV/APP/J")] {
            assert!(ls.contains(&(k.0.to_string(), k.1.to_string())), "{k:?} attendu");
        }
        for k in [("queues", "q_autre"), ("agents", "AG2"), ("holidays", "BE_NOEL"), ("alarms", "AL2"), ("environments", "AUTRE")] {
            assert!(!ls.contains(&(k.0.to_string(), k.1.to_string())), "{k:?} en trop");
        }
        let f = EnvFilter::new("DEV", &tr, &l, &r);
        assert!(f.keep(true, &tr, "jobs", "PROD/APP/J"));
        assert!(!f.keep(true, &tr, "jobs", "DEV/APP/J"));
        // Queue utilisée d'un seul côté : gardée des deux côtés (écart visible)
        assert!(f.keep(false, &tr, "queues", "q_prod") && f.keep(true, &tr, "queues", "q_dev"));
        assert!(!f.keep(false, &tr, "queues", "q_autre"));
    }
}
