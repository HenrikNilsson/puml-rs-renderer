//! Entity-Relationship (ER / IE) diagram parser and resvg-safe SVG renderer.

use std::fmt::Write as _;

use crate::svg::{element_attrs, escape_xml, estimate_width, line_bounds, rect_bounds};
use crate::{DiagramTheme, MeasureWidthFn, RenderError, RenderWarning, RenderedElement, TextStyle};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entity {
    name: String,
    attributes: Vec<String>,
    source_line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ErRelation {
    from: usize,
    to: usize,
    label: String,
    source_line: Option<usize>,
}

struct ErRenderOutput {
    svg: String,
    elements: Vec<RenderedElement>,
    view_box: Option<crate::SvgRect>,
}

pub(crate) fn looks_like_er_diagram(source: &str) -> bool {
    let mut has_entity = false;
    let mut has_er_relation = false;

    for raw in source.lines() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with('\'')
            || line.starts_with("@startuml")
            || line.starts_with("@enduml")
            || line.starts_with("title ")
            || line.starts_with("skinparam ")
            || line.starts_with("hide ")
        {
            continue;
        }

        if line.starts_with("entity ") {
            has_entity = true;
        }

        if line.contains("||--")
            || line.contains("}o--")
            || line.contains("}|--")
            || line.contains("}o..")
            || line.contains("}|..")
            || line.contains("..o{")
            || line.contains("..|{")
            || line.contains("--o{")
            || line.contains("--|{")
            || line.contains("o{--")
            || line.contains("|{--")
        {
            has_er_relation = true;
        }
    }

    // `entity` alone is ambiguous (sequence participants can be entities).
    // Require ER cardinality/relation syntax to classify as ER.
    has_er_relation && (has_entity || true)
}

fn get_or_add(entities: &mut Vec<Entity>, name: &str, source_line: Option<usize>) -> usize {
    let name = name.trim().trim_matches('"');
    if let Some(idx) = entities.iter().position(|e| e.name == name) {
        if entities[idx].source_line.is_none() {
            entities[idx].source_line = source_line;
        }
        idx
    } else {
        let idx = entities.len();
        entities.push(Entity {
            name: name.to_string(),
            attributes: Vec::new(),
            source_line,
        });
        idx
    }
}

pub(crate) fn render_with_report(
    source: &str,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> Result<crate::RenderReport, RenderError> {
    let (out, warnings) = render_internal(source, theme, measure_width)?;
    Ok(crate::RenderReport {
        svg: out.svg,
        diagram_kind: crate::DiagramKind::Er,
        warnings,
        elements: out.elements,
        view_box: out.view_box,
    })
}

fn render_internal(
    source: &str,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> Result<(ErRenderOutput, Vec<RenderWarning>), RenderError> {
    let mut title: Option<String> = None;
    let mut entities: Vec<Entity> = Vec::new();
    let mut relations: Vec<ErRelation> = Vec::new();
    let mut current: Option<usize> = None;
    let mut warnings: Vec<RenderWarning> = Vec::new();

    for (line_no0, raw) in source.lines().enumerate() {
        let line_no = line_no0 + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('\'') {
            continue;
        }
        if line.starts_with("@startuml") || line.starts_with("@enduml") {
            continue;
        }
        if line.starts_with("skinparam ") || line.starts_with("hide ") {
            warnings.push(RenderWarning {
                message: "ER diagram style lines are ignored".to_string(),
                source_line: Some(line_no),
            });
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
            let idx = get_or_add(&mut entities, name, Some(line_no));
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
            let from = get_or_add(&mut entities, lhs, Some(line_no));
            let to = get_or_add(&mut entities, rhs, Some(line_no));
            relations.push(ErRelation {
                from,
                to,
                label,
                source_line: Some(line_no),
            });
            continue;
        }

        warnings.push(RenderWarning {
            message: "ER diagram line was ignored".to_string(),
            source_line: Some(line_no),
        });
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
    let mut elements = Vec::new();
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

    for (i, rel) in relations.iter().enumerate() {
        let x1 = xs[rel.from] + widths[rel.from] / 2.0;
        let y1 = y + heights[rel.from] / 2.0;
        let x2 = xs[rel.to] + widths[rel.to] / 2.0;
        let y2 = y + heights[rel.to] / 2.0;
        let rel_id = format!("er-relation-{}", i + 1);
        let attrs = element_attrs(&rel_id, "relation", rel.source_line);
        let _ = writeln!(
            svg,
            r#"  <line x1="{x1:.1}" y1="{y1:.1}" x2="{x2:.1}" y2="{y2:.1}" stroke="{accent}" stroke-width="1.5"{attrs}/>"#,
            accent = escape_xml(&theme.accent),
        );
        elements.push(RenderedElement {
            id: rel_id,
            kind: "relation".to_string(),
            source_line: rel.source_line,
            label: if rel.label.is_empty() {
                None
            } else {
                Some(rel.label.clone())
            },
            bounds: Some(line_bounds(x1, y1, x2, y2, 6.0)),
        });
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

    for (i, (((ent, &x), &w), &h)) in entities
        .iter()
        .zip(xs.iter())
        .zip(widths.iter())
        .zip(heights.iter())
        .enumerate()
    {
        let entity_id = format!("entity-{}", i + 1);
        let attrs = element_attrs(&entity_id, "entity", ent.source_line);
        let _ = writeln!(
            svg,
            r#"  <rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="4" fill="{surface}" stroke="{border}" stroke-width="1.5"{attrs}/>"#,
            surface = escape_xml(&theme.surface),
            border = escape_xml(&theme.border),
        );
        elements.push(RenderedElement {
            id: entity_id,
            kind: "entity".to_string(),
            source_line: ent.source_line,
            label: Some(ent.name.clone()),
            bounds: Some(rect_bounds(x, y, w, h)),
        });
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
    Ok((
        ErRenderOutput {
            svg,
            elements,
            view_box: Some(rect_bounds(0.0, 0.0, total_w, total_h)),
        },
        warnings,
    ))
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
