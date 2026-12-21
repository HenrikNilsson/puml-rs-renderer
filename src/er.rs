//! Entity-Relationship (ER / IE) diagram parser and resvg-safe SVG renderer.

use std::fmt::Write as _;

use crate::layered::{self, Direction, LayoutConfig, LayoutEdge, LayoutNode};
use crate::svg::{
    clamp_finite, element_attrs, escape_xml, estimate_width, polyline_bounds, rect_bounds,
};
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
    let label_style = TextStyle {
        font_family: &theme.font_family,
        font_size: (theme.font_size - 2.0).max(1.0),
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

    // The label size is used for both the dummy node and the drawn background
    // rectangle, so text never sits underneath the relation line.
    let label_sizes: Vec<Option<(f64, f64)>> = relations
        .iter()
        .map(|rel| {
            if rel.label.is_empty() {
                None
            } else {
                Some((
                    estimate_width(&rel.label, &label_style, measure_width) + 12.0,
                    label_style.font_size as f64 + 8.0,
                ))
            }
        })
        .collect();

    let layout_nodes: Vec<LayoutNode> = widths
        .iter()
        .zip(heights.iter())
        .map(|(&width, &height)| LayoutNode { width, height })
        .collect();
    let layout_edges: Vec<LayoutEdge> = relations
        .iter()
        .zip(label_sizes.iter())
        .map(|(rel, label)| LayoutEdge {
            from: rel.from,
            to: rel.to,
            label: *label,
        })
        .collect();
    let direction = if source
        .lines()
        .any(|line| line.trim().eq_ignore_ascii_case("left to right direction"))
    {
        Direction::LeftToRight
    } else {
        Direction::TopToBottom
    };
    let result = layered::layout(
        &layout_nodes,
        &layout_edges,
        &LayoutConfig {
            direction,
            node_gap: gap_x,
            layer_gap: 56.0,
            margin: padding,
            sweeps: 8,
        },
    );

    let total_w = clamp_finite(result.width, 220.0, 1.0, f64::MAX).max(220.0);
    let total_h = clamp_finite(result.height + title_h, 1.0, 1.0, f64::MAX);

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

    for (i, (rel, route)) in relations.iter().zip(result.edges.iter()).enumerate() {
        let points: Vec<(f64, f64)> = route
            .points
            .iter()
            .map(|&(x, y)| {
                (
                    clamp_finite(x, 0.0, 0.0, total_w),
                    clamp_finite(y + title_h, 0.0, 0.0, total_h),
                )
            })
            .collect();
        let point_string = points
            .iter()
            .map(|(x, y)| format!("{x:.1},{y:.1}"))
            .collect::<Vec<_>>()
            .join(" ");
        let rel_id = format!("er-relation-{}", i + 1);
        let attrs = element_attrs(&rel_id, "relation", rel.source_line);
        let _ = writeln!(
            svg,
            r#"  <polyline points="{point_string}" fill="none" stroke="{accent}" stroke-width="1.5"{attrs}/>"#,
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
            bounds: Some(polyline_bounds(&points, 6.0)),
        });
        if let (Some((label_w, label_h)), Some((cx, cy))) =
            (label_sizes.get(i).copied().flatten(), route.label_center)
        {
            let cx = clamp_finite(cx, 0.0, 0.0, total_w);
            let cy = clamp_finite(cy + title_h, 0.0, 0.0, total_h);
            let lx = clamp_finite(cx - label_w / 2.0, 0.0, 0.0, total_w);
            let ly = clamp_finite(cy - label_h / 2.0, 0.0, 0.0, total_h);
            let _ = writeln!(
                svg,
                r#"  <rect x="{lx:.1}" y="{ly:.1}" width="{label_w:.1}" height="{label_h:.1}" fill="{bg}"/>"#,
                bg = escape_xml(&theme.background),
            );
            let _ = writeln!(
                svg,
                r#"  <text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" fill="{text}">{label}</text>"#,
                cy + label_style.font_size as f64 * 0.35,
                fs = label_style.font_size,
                text = escape_xml(&theme.text),
                label = escape_xml(&rel.label),
            );
        }
    }

    for (i, (ent, pos)) in entities.iter().zip(result.nodes.iter()).enumerate() {
        let x = clamp_finite(pos.x, 0.0, 0.0, total_w);
        let y = clamp_finite(pos.y + title_h, 0.0, 0.0, total_h);
        let w = widths.get(i).copied().unwrap_or(110.0);
        let h = heights.get(i).copied().unwrap_or(header_h + 30.0);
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
        let header_y = clamp_finite(y + header_h, 0.0, 0.0, total_h);
        let right = clamp_finite(x + w, 0.0, 0.0, total_w);
        let _ = writeln!(
            svg,
            r#"  <line x1="{x:.1}" y1="{header_y:.1}" x2="{right:.1}" y2="{header_y:.1}" stroke="{border}" stroke-width="1.1"/>"#,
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
            let text_y = clamp_finite(ay, 0.0, 0.0, total_h);
            let _ = writeln!(
                svg,
                r#"  <text x="{:.1}" y="{text_y:.1}" font-size="{fs:.1}" fill="{text}">{label}</text>"#,
                x + 12.0,
                fs = normal_style.font_size,
                text = escape_xml(&theme.text),
                label = escape_xml(attr),
            );
            ay = clamp_finite(ay + row_h, 0.0, 0.0, total_h);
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
