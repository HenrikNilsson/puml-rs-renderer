//! Entity-Relationship (ER / IE) diagram parser and resvg-safe SVG renderer.

use std::fmt::Write as _;

use crate::svg::{escape_xml, estimate_width};
use crate::{DiagramTheme, MeasureWidthFn, RenderError, TextStyle};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entity {
    name: String,
    attributes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ErRelation {
    from: usize,
    to: usize,
    label: String,
}

pub(crate) fn looks_like_er_diagram(source: &str) -> bool {
    for raw in source.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('\'') || line.starts_with("@startuml") {
            continue;
        }
        if line.starts_with("entity ")
            || line.contains("||--")
            || line.contains("}o--")
            || line.contains("}|--")
            || line.contains("--o{")
            || line.contains("--|{")
        {
            return true;
        }
    }
    false
}

fn get_or_add(entities: &mut Vec<Entity>, name: &str) -> usize {
    let name = name.trim().trim_matches('"');
    if let Some(idx) = entities.iter().position(|e| e.name == name) {
        idx
    } else {
        let idx = entities.len();
        entities.push(Entity {
            name: name.to_string(),
            attributes: Vec::new(),
        });
        idx
    }
}

pub(crate) fn render(
    source: &str,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn>,
) -> Result<String, RenderError> {
    let mut title: Option<String> = None;
    let mut entities: Vec<Entity> = Vec::new();
    let mut relations: Vec<ErRelation> = Vec::new();
    let mut current: Option<usize> = None;

    for raw in source.lines() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with('\'')
            || line.starts_with("@startuml")
            || line.starts_with("@enduml")
            || line.starts_with("skinparam ")
        {
            continue;
        }

        if let Some(idx) = current {
            if line == "}" {
                current = None;
            } else if line != "--" {
                entities[idx].attributes.push(line.to_string());
            }
            continue;
        }

        if let Some(rest) = line.strip_prefix("title ") {
            title = Some(rest.trim().to_string());
            continue;
        }

        if let Some(rest) = line.strip_prefix("entity ") {
            let opens = rest.ends_with('{');
            let name = rest.trim_end_matches('{').trim();
            let idx = get_or_add(&mut entities, name);
            if opens {
                current = Some(idx);
            }
            continue;
        }

        if let Some((lhs, rhs_label)) = split_er_relation(line) {
            let (rhs, label) = match rhs_label.split_once(':') {
                Some((r, l)) => (r.trim(), l.trim().to_string()),
                None => (rhs_label.trim(), String::new()),
            };
            let from = get_or_add(&mut entities, lhs);
            let to = get_or_add(&mut entities, rhs);
            relations.push(ErRelation { from, to, label });
        }
    }

    if entities.is_empty() {
        return Err(RenderError::Empty);
    }

    let padding = 24.0;
    let gap_x = 56.0;
    let header_h = 30.0;
    let row_h = 20.0;
    let title_h = if title.is_some() { 32.0 } else { 0.0 };

    let bold_style = TextStyle {
        font_family: &theme.font_family,
        font_size: theme.font_size,
        font_weight: "600",
    };
    let normal_style = TextStyle {
        font_family: &theme.font_family,
        font_size: theme.font_size - 1.5,
        font_weight: "normal",
    };

    let mut widths = Vec::with_capacity(entities.len());
    let mut heights = Vec::with_capacity(entities.len());
    for ent in &entities {
        let mut w = estimate_width(&ent.name, &bold_style, measure_width).max(110.0);
        for attr in &ent.attributes {
            w = w.max(estimate_width(attr, &normal_style, measure_width));
        }
        widths.push(w + 28.0);
        heights.push(header_h + (ent.attributes.len() as f64 * row_h + 12.0).max(18.0));
    }

    let mut xs = Vec::with_capacity(entities.len());
    let mut cursor_x = padding;
    let y = padding + title_h + 12.0;
    let mut max_h = 0.0_f64;
    for (&w, &h) in widths.iter().zip(heights.iter()) {
        xs.push(cursor_x);
        cursor_x += w + gap_x;
        max_h = max_h.max(h);
    }
    let total_w = (cursor_x - gap_x + padding).max(220.0);
    let total_h = y + max_h + padding;

    let mut svg = String::new();
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{total_w:.1}" height="{total_h:.1}" viewBox="0 0 {total_w:.1} {total_h:.1}" font-family="{font}">"#,
        font = escape_xml(&theme.font_family),
    );
    let _ = writeln!(
        svg,
        r#"  <rect width="{total_w:.1}" height="{total_h:.1}" fill="{bg}" rx="6"/>"#,
        bg = escape_xml(&theme.background),
    );

    if let Some(t) = &title {
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" font-weight="700" fill="{text}">{label}</text>"#,
            total_w / 2.0,
            padding + theme.font_size as f64 * 0.8,
            fs = theme.font_size + 2.0,
            text = escape_xml(&theme.text),
            label = escape_xml(t),
        );
    }

    for rel in &relations {
        let x1 = xs[rel.from] + widths[rel.from] / 2.0;
        let y1 = y + heights[rel.from] / 2.0;
        let x2 = xs[rel.to] + widths[rel.to] / 2.0;
        let y2 = y + heights[rel.to] / 2.0;
        let _ = writeln!(
            svg,
            r#"  <line x1="{x1:.1}" y1="{y1:.1}" x2="{x2:.1}" y2="{y2:.1}" stroke="{accent}" stroke-width="1.5"/>"#,
            accent = escape_xml(&theme.accent),
        );
        if !rel.label.is_empty() {
            let _ = writeln!(
                svg,
                r#"  <text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" fill="{text}">{label}</text>"#,
                (x1 + x2) / 2.0,
                (y1 + y2) / 2.0 - 6.0,
                fs = theme.font_size - 2.0,
                text = escape_xml(&theme.text),
                label = escape_xml(&rel.label),
            );
        }
    }

    for (((ent, &x), &w), &h) in entities
        .iter()
        .zip(xs.iter())
        .zip(widths.iter())
        .zip(heights.iter())
    {
        let _ = writeln!(
            svg,
            r#"  <rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="4" fill="{surface}" stroke="{border}" stroke-width="1.5"/>"#,
            surface = escape_xml(&theme.surface),
            border = escape_xml(&theme.border),
        );
        let _ = writeln!(
            svg,
            r#"  <line x1="{x:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="{border}" stroke-width="1.1"/>"#,
            y + header_h,
            x + w,
            y + header_h,
            border = escape_xml(&theme.border),
        );
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" font-weight="600" fill="{text}">{label}</text>"#,
            x + w / 2.0,
            y + header_h / 2.0 + 4.5,
            fs = theme.font_size,
            text = escape_xml(&theme.text),
            label = escape_xml(&ent.name),
        );
        let mut ay = y + header_h + 16.0;
        for attr in &ent.attributes {
            let _ = writeln!(
                svg,
                r#"  <text x="{:.1}" y="{ay:.1}" font-size="{fs:.1}" fill="{text}">{label}</text>"#,
                x + 12.0,
                fs = theme.font_size - 1.5,
                text = escape_xml(&theme.text),
                label = escape_xml(attr),
            );
            ay += row_h;
        }
    }

    svg.push_str("</svg>\n");
    Ok(svg)
}

fn split_er_relation(line: &str) -> Option<(&str, &str)> {
    for op in [
        "||--o{", "||--|{", "}o--||", "}|--||", "||--||", "}o--o{", "}|--|{", "--",
    ] {
        if let Some((lhs, rhs)) = line.split_once(op) {
            return Some((lhs.trim(), rhs.trim()));
        }
    }
    None
}
