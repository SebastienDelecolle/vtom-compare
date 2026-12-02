//! Export du rapport de comparaison au format Excel (.xlsx).
use crate::compare::{in_env, Report};
use crate::snapshot::GraphKind;
use rust_xlsxwriter::{Color, Format, FormatBorder, Workbook, Worksheet, XlsxError};
use serde_json::Value;

/// Limite d'Excel pour le contenu d'une cellule
const MAX_CELL: usize = 32_000;

/// Périmètre d'environnement : (env gauche, env droite traduit)
pub struct EnvScope<'a> {
    pub left: &'a str,
    pub right: &'a str,
}

struct Styles {
    head: Format,
    title: Format,
    label: Format,
    wrap: Format,
    diff: Format,
    only_l: Format,
    only_r: Format,
    same: Format,
}

impl Styles {
    fn new() -> Self {
        let fill = |c: u32| Format::new().set_background_color(Color::RGB(c)).set_text_wrap().set_align(rust_xlsxwriter::FormatAlign::Top);
        Styles {
            head: Format::new()
                .set_bold()
                .set_font_color(Color::White)
                .set_background_color(Color::RGB(0x2F4F6F))
                .set_border_bottom(FormatBorder::Thin),
            title: Format::new().set_bold().set_font_size(14),
            label: Format::new().set_bold(),
            wrap: Format::new().set_text_wrap().set_align(rust_xlsxwriter::FormatAlign::Top),
            diff: fill(0xFFF2CC),
            only_l: fill(0xFCE4D6),
            only_r: fill(0xDDEBF7),
            same: fill(0xE2EFDA),
        }
    }
}

fn cell(v: &Value) -> String {
    let s = match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    };
    if s.chars().count() > MAX_CELL {
        format!("{}…", s.chars().take(MAX_CELL).collect::<String>())
    } else {
        s
    }
}

fn header(ws: &mut Worksheet, st: &Styles, row: u32, cols: &[(&str, f64)]) -> Result<(), XlsxError> {
    for (i, (name, w)) in cols.iter().enumerate() {
        ws.write_string_with_format(row, i as u16, *name, &st.head)?;
        ws.set_column_width(i as u16, *w)?;
    }
    ws.set_freeze_panes(row + 1, 0)?;
    Ok(())
}

/// Génère le classeur : Synthèse, Objets, Différences, Graphes (et Erreurs s'il y en a).
pub fn xlsx(rep: &Report, env: Option<EnvScope>) -> Result<Vec<u8>, XlsxError> {
    let st = Styles::new();
    let mut wb = Workbook::new();
    let name = |v: &Value| v.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
    let (ln, rn) = (name(&rep.left), name(&rep.right));
    // Périmètre d'un objet quand un environnement est choisi : contenu ou objet lié
    let scope = |ty: &str, lk: Option<&str>, rk: Option<&str>| -> &'static str {
        match &env {
            Some(e) if lk.is_some_and(|k| in_env(ty, k, e.left)) || rk.is_some_and(|k| in_env(ty, k, e.right)) => "Contenu",
            Some(_) => "Lié",
            None => "",
        }
    };

    // --- Synthèse
    {
        let ws = wb.add_worksheet().set_name("Synthèse")?;
        ws.write_string_with_format(0, 0, "Comparaison Visual TOM", &st.title)?;
        let info = [
            ("Serveur de gauche", format!("{ln} ({})", cell(&rep.left["version"]))),
            ("Données gauche du", cell(&rep.left["fetched_at"])),
            ("Serveur de droite", format!("{rn} ({})", cell(&rep.right["version"]))),
            ("Données droite du", cell(&rep.right["fetched_at"])),
            (
                "Environnement",
                match &env {
                    Some(e) if e.left == e.right => e.left.to_string(),
                    Some(e) => format!("{} → {}", e.left, e.right),
                    None => "Tous les environnements".into(),
                },
            ),
            ("Exporté le", chrono::Local::now().format("%d/%m/%Y %H:%M:%S").to_string()),
        ];
        for (i, (k, v)) in info.iter().enumerate() {
            ws.write_string_with_format(2 + i as u32, 0, *k, &st.label)?;
            ws.write_string(2 + i as u32, 1, v)?;
        }
        let r0 = 3 + info.len() as u32;
        let cols = [
            ("Type d'objet", 28.0),
            (ln.as_str(), 14.0),
            (rn.as_str(), 14.0),
            ("Identiques", 12.0),
            ("Différents", 12.0),
            ("Seulement gauche", 17.0),
            ("Seulement droite", 17.0),
        ];
        header(ws, &st, r0, &cols)?;
        ws.set_freeze_panes(0, 0)?;
        let mut r = r0 + 1;
        for t in &rep.objects {
            ws.write_string(r, 0, &t.label)?;
            for (c, n) in [t.left_count, t.right_count, t.identical, t.different.len(), t.only_left.len(), t.only_right.len()]
                .into_iter()
                .enumerate()
            {
                ws.write_number(r, 1 + c as u16, n as f64)?;
            }
            r += 1;
        }
        let g = |k: GraphKind| rep.graphs.iter().filter(|g| g.kind == k && (g.moved + g.only_left + g.only_right) > 0).count();
        r += 1;
        ws.write_string_with_format(r, 0, "Graphes avec écarts", &st.label)?;
        ws.write_string(r, 1, format!("{} environnement(s), {} application(s), {} vue(s)", g(GraphKind::Env), g(GraphKind::App), g(GraphKind::View)))?;
        if !rep.errors.is_empty() {
            ws.write_string_with_format(r + 1, 0, "Erreurs", &st.label)?;
            ws.write_number(r + 1, 1, rep.errors.len() as f64)?;
        }
    }

    // --- Objets : un objet par ligne avec son état
    {
        let ws = wb.add_worksheet().set_name("Objets")?;
        let mut cols = vec![("Type", 22.0), (ln.as_str(), 40.0), (rn.as_str(), 40.0), ("État", 22.0), ("Champs en écart", 50.0)];
        if env.is_some() {
            cols.push(("Périmètre", 12.0));
        }
        header(ws, &st, 0, &cols)?;
        let mut r = 1;
        let mut row = |ws: &mut Worksheet, (ty, label): (&str, &str), lk: Option<&str>, rk: Option<&str>, state: &str, fields: String, f: &Format| -> Result<(), XlsxError> {
            ws.write_string_with_format(r, 0, label, f)?;
            ws.write_string_with_format(r, 1, lk.unwrap_or(""), f)?;
            ws.write_string_with_format(r, 2, rk.unwrap_or(""), f)?;
            ws.write_string_with_format(r, 3, state, f)?;
            ws.write_string_with_format(r, 4, fields, f)?;
            if env.is_some() {
                ws.write_string_with_format(r, 5, scope(ty, lk, rk), f)?;
            }
            r += 1;
            Ok(())
        };
        for t in &rep.objects {
            let tl = (t.obj_type.as_str(), t.label.as_str());
            for d in &t.different {
                let fields = d.diffs.iter().map(|f| f.field.as_str()).collect::<Vec<_>>().join(", ");
                row(ws, tl, Some(&d.left_key), Some(&d.right_key), "Différent", fields, &st.diff)?;
            }
            for k in &t.only_left {
                row(ws, tl, Some(k), None, &format!("Seulement {ln}"), String::new(), &st.only_l)?;
            }
            for k in &t.only_right {
                row(ws, tl, None, Some(k), &format!("Seulement {rn}"), String::new(), &st.only_r)?;
            }
            for (lk, rk) in &t.identical_keys {
                row(ws, tl, Some(lk), Some(rk), "Identique", String::new(), &st.same)?;
            }
        }
        if r > 1 {
            ws.autofilter(0, 0, r - 1, cols.len() as u16 - 1)?;
        }
    }

    // --- Différences : un champ par ligne
    {
        let ws = wb.add_worksheet().set_name("Différences")?;
        let cols = [("Type", 22.0), (ln.as_str(), 34.0), (rn.as_str(), 34.0), ("Champ", 26.0), ("Valeur gauche", 50.0), ("Valeur droite", 50.0)];
        header(ws, &st, 0, &cols)?;
        let mut r = 1;
        for t in &rep.objects {
            for d in &t.different {
                for f in &d.diffs {
                    let vals = [t.label.clone(), d.left_key.clone(), d.right_key.clone(), f.field.clone(), cell(&f.left), cell(&f.right)];
                    for (c, v) in vals.iter().enumerate() {
                        ws.write_string_with_format(r, c as u16, v, &st.wrap)?;
                    }
                    r += 1;
                }
            }
        }
        if r > 1 {
            ws.autofilter(0, 0, r - 1, cols.len() as u16 - 1)?;
        }
    }

    // --- Graphes : noeuds déplacés ou présents d'un seul côté
    {
        let ws = wb.add_worksheet().set_name("Graphes")?;
        let cols = [
            ("Graphe", 14.0),
            (ln.as_str(), 30.0),
            (rn.as_str(), 30.0),
            ("Type de noeud", 14.0),
            ("Noeud", 34.0),
            ("État", 20.0),
            ("Position gauche", 18.0),
            ("Position droite", 18.0),
        ];
        header(ws, &st, 0, &cols)?;
        let mut r = 1;
        for g in &rep.graphs {
            let kind = match g.kind {
                GraphKind::Env => "Environnement",
                GraphKind::App => "Application",
                GraphKind::View => "Vue",
            };
            for n in &g.nodes {
                use crate::compare::NodeStatus::*;
                let (state, f) = match n.status {
                    Same if !n.label_differs => continue,
                    Same => ("Légende différente".to_string(), &st.diff),
                    Moved => ("Déplacé".to_string(), &st.diff),
                    OnlyLeft => (format!("Seulement {ln}"), &st.only_l),
                    OnlyRight => (format!("Seulement {rn}"), &st.only_r),
                };
                let p = |p: &Option<crate::compare::Pos>| p.map(|p| format!("{}, {}", p.x, p.y)).unwrap_or_default();
                let node = n.left_name.clone().or(n.right_name.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| n.label.clone());
                let vals = [
                    kind.to_string(),
                    g.left_key.clone().unwrap_or_default(),
                    g.right_key.clone().unwrap_or_default(),
                    n.node_type.clone(),
                    node,
                    state,
                    p(&n.left),
                    p(&n.right),
                ];
                for (c, v) in vals.iter().enumerate() {
                    ws.write_string_with_format(r, c as u16, v, f)?;
                }
                r += 1;
            }
        }
        if r > 1 {
            ws.autofilter(0, 0, r - 1, cols.len() as u16 - 1)?;
        }
    }

    // --- Erreurs de collecte
    if !rep.errors.is_empty() {
        let ws = wb.add_worksheet().set_name("Erreurs")?;
        header(ws, &st, 0, &[("Erreur", 120.0)])?;
        for (i, e) in rep.errors.iter().enumerate() {
            ws.write_string_with_format(1 + i as u32, 0, e, &st.wrap)?;
        }
    }

    wb.save_to_buffer()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::*;
    use serde_json::json;

    #[test]
    fn classeur_excel() {
        let rep = Report {
            left: json!({"name": "VTOM1", "version": "7.1", "fetched_at": "02/12/2026 10:00:00"}),
            right: json!({"name": "VTOM2", "version": "7.1", "fetched_at": "02/12/2026 10:00:01"}),
            objects: vec![TypeReport {
                obj_type: "jobs".into(),
                label: "Jobs".into(),
                left_count: 3,
                right_count: 3,
                identical: 1,
                identical_keys: vec![("PROD/APP/J1".into(), "PROD/APP/J1".into())],
                only_left: vec!["PROD/APP/J2".into()],
                only_right: vec!["PROD/APP/J3".into()],
                different: vec![ObjDiff {
                    left_key: "PROD/APP/J4".into(),
                    right_key: "PROD/APP/J4".into(),
                    diffs: vec![FieldDiff { field: "script".into(), left: json!("a.sh"), right: json!({"x": [1, 2]}) }],
                }],
            }],
            graphs: vec![],
            errors: vec!["erreur de test".into()],
        };
        let data = xlsx(&rep, Some(EnvScope { left: "PROD", right: "PROD" })).unwrap();
        assert_eq!(&data[..2], b"PK");
        if let Ok(p) = std::env::var("XLSX_OUT") {
            std::fs::write(p, &data).unwrap();
        }
    }
}
