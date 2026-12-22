//! Component, Deployment, Use Case, and Object diagram renderer.

use std::fmt::Write as _;

use crate::layered::{self, Direction, LayoutConfig, LayoutEdge, LayoutNode};
use crate::svg::{
    clamp_finite, element_attrs, escape_xml, estimate_width, polyline_bounds, rect_bounds,
};
use crate::{DiagramTheme, MeasureWidthFn, RenderError, RenderWarning, RenderedElement, TextStyle};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Box,
    Oval,
    Cylinder,
}

#[derive(Debug, Clone)]
struct Node {
    id: String,
    label: String,
    shape: Shape,
    source_line: Option<usize>,
}

#[derive(Debug, Clone)]
struct Edge {
    from: usize,
    to: usize,
    label: String,
    source_line: Option<usize>,
}

struct ComponentRenderOutput {
    svg: String,
    elements: Vec<RenderedElement>,
    view_box: Option<crate::SvgRect>,
}

pub(crate) fn looks_like_component_or_usecase(source: &str) -> bool {
    for raw in source.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('\'') || line.starts_with("@startuml") {
            continue;
        }
        if line.starts_with("component ")
            || line.starts_with("node ")
            || line.starts_with("cloud ")
            || line.starts_with("queue ")
            || line.starts_with("frame ")
            || line.starts_with("package ")
            || line.starts_with("folder ")
            || line.starts_with("artifact ")
            || line.starts_with("usecase ")
            || line.starts_with("object ")
            || line.starts_with("database ")
            || line.starts_with("actor ")
            || (line.starts_with('[') && line.contains(']'))
            || (line.starts_with('(') && line.contains(')'))
        {
            return true;
        }
    }
    false
}

fn get_or_add(
    nodes: &mut Vec<Node>,
    id: &str,
    label: Option<&str>,
    shape: Shape,
    source_line: Option<usize>,
) -> usize {
    let id = id
        .trim()
        .trim_matches('"')
        .trim_matches(['[', ']', '(', ')']);
    if let Some(idx) = nodes.iter().position(|n| n.id == id) {
        if nodes[idx].source_line.is_none() {
            nodes[idx].source_line = source_line;
        }
        idx
    } else {
        let idx = nodes.len();
        nodes.push(Node {
            id: id.to_string(),
            label: label.unwrap_or(id).to_string(),
            shape,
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
        diagram_kind: crate::DiagramKind::Component,
        warnings,
        elements: out.elements,
        view_box: out.view_box,
    })
}

fn render_internal(
    source: &str,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> Result<(ComponentRenderOutput, Vec<RenderWarning>), RenderError> {
    let mut title: Option<String> = None;
    let mut nodes: Vec<Node> = Vec::new();
    let mut edges: Vec<Edge> = Vec::new();
    let mut warnings: Vec<RenderWarning> = Vec::new();
    let mut left_to_right = false;

    for (line_no0, raw) in source.lines().enumerate() {
        let line_no = line_no0 + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('\'') {
            continue;
        }
        if line.starts_with("@startuml") || line.starts_with("@enduml") {
            continue;
        }
        if line.starts_with("skinparam ") {
            warnings.push(RenderWarning {
                message: "skinparam lines are ignored by the built-in renderer".to_string(),
                source_line: Some(line_no),
            });
            continue;
        }
        if line == "{" || line == "}" {
            continue;
        }

        if line.eq_ignore_ascii_case("left to right direction") {
            left_to_right = true;
            continue;
        }
        if line.eq_ignore_ascii_case("top to bottom direction") {
            left_to_right = false;
            continue;
        }

        if let Some(rest) = line.strip_prefix("title ") {
            title = Some(rest.trim().to_string());
            continue;
        }

        if let Some((kw_shape, rest)) = strip_node_keyword(line) {
            let cleaned = rest.trim_end_matches('{').trim();
            if let Some((label, id)) = cleaned.split_once(" as ") {
                get_or_add(
                    &mut nodes,
                    id,
                    Some(
                        label
                            .trim()
                            .trim_matches('"')
                            .trim_matches(['[', ']', '(', ')']),
                    ),
                    kw_shape,
                    Some(line_no),
                );
            } else {
                get_or_add(&mut nodes, cleaned, None, kw_shape, Some(line_no));
            }
            continue;
        }

        if let Some((lhs, rhs_label)) = split_edge(line) {
            let (rhs, label) = match rhs_label.split_once(':') {
                Some((r, l)) => (r.trim(), l.trim().to_string()),
                None => (rhs_label.trim(), String::new()),
            };
            let ls = if lhs.starts_with('(') {
                Shape::Oval
            } else {
                Shape::Box
            };
            let rs = if rhs.starts_with('(') {
                Shape::Oval
            } else {
                Shape::Box
            };
            let from = get_or_add(&mut nodes, lhs, None, ls, Some(line_no));
            let to = get_or_add(&mut nodes, rhs, None, rs, Some(line_no));
            edges.push(Edge {
                from,
                to,
                label,
                source_line: Some(line_no),
            });
            continue;
        }

        warnings.push(RenderWarning {
            message: "component diagram line was ignored".to_string(),
            source_line: Some(line_no),
        });
    }

    if nodes.is_empty() {
        return Err(RenderError::Empty);
    }

    let padding = 24.0;
    let gap_x = 56.0;
    let box_h = 40.0;
    let title_h = if title.is_some() { 32.0 } else { 0.0 };

    let style = TextStyle {
        font_family: &theme.font_family,
        font_size: theme.font_size,
        font_weight: "600",
    };
    let label_style = TextStyle {
        font_family: &theme.font_family,
        font_size: (theme.font_size - 2.0).max(1.0),
        font_weight: "normal",
    };

    let widths: Vec<f64> = nodes
        .iter()
        .map(|n| estimate_width(&n.label, &style, measure_width).max(72.0) + 32.0)
        .collect();
    let heights: Vec<f64> = nodes.iter().map(|_| box_h).collect();

    let label_sizes: Vec<Option<(f64, f64)>> = edges
        .iter()
        .map(|edge| {
            if edge.label.is_empty() {
                None
            } else {
                Some((
                    estimate_width(&edge.label, &label_style, measure_width) + 12.0,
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
    let layout_edges: Vec<LayoutEdge> = edges
        .iter()
        .zip(label_sizes.iter())
        .map(|(edge, label)| LayoutEdge {
            from: edge.from,
            to: edge.to,
            label: *label,
        })
        .collect();
    let result = layered::layout(
        &layout_nodes,
        &layout_edges,
        &LayoutConfig {
            direction: if left_to_right {
                Direction::LeftToRight
            } else {
                Direction::TopToBottom
            },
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
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{total_w:.1}" height="{total_h:.1}" viewBox="0 0 {total_w:.1} {total_h:.1}" preserveAspectRatio="xMinYMin meet">"#,
    );
    let _ = writeln!(
        svg,
        r#"  <rect width="{total_w:.1}" height="{total_h:.1}" fill="{bg}" rx="6"/>"#,
        bg = escape_xml(&theme.background),
    );
    let _ = writeln!(
        svg,
        r#"  <defs><marker id="puml-comp-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M 0 0 L 10 5 L 0 10 z" fill="{accent}"/></marker></defs>"#,
        accent = escape_xml(&theme.accent),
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

    for (i, (edge, route)) in edges.iter().zip(result.edges.iter()).enumerate() {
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
        let edge_id = format!("edge-{}", i + 1);
        let attrs = element_attrs(&edge_id, "edge", edge.source_line);
        let _ = writeln!(
            svg,
            r#"  <polyline points="{point_string}" fill="none" stroke="{accent}" stroke-width="1.4" marker-end="url(#puml-comp-arrow)"{attrs}/>"#,
            accent = escape_xml(&theme.accent),
        );
        elements.push(RenderedElement {
            id: edge_id,
            kind: "edge".to_string(),
            source_line: edge.source_line,
            label: if edge.label.is_empty() {
                None
            } else {
                Some(edge.label.clone())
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
                label = escape_xml(&edge.label),
            );
        }
    }

    for (i, (node, pos)) in nodes.iter().zip(result.nodes.iter()).enumerate() {
        let x = clamp_finite(pos.x, 0.0, 0.0, total_w);
        let y = clamp_finite(pos.y + title_h, 0.0, 0.0, total_h);
        let w = widths.get(i).copied().unwrap_or(104.0);
        let h = heights.get(i).copied().unwrap_or(box_h);
        let cx = clamp_finite(x + w / 2.0, 0.0, 0.0, total_w);
        let cy = clamp_finite(y + h / 2.0, 0.0, 0.0, total_h);
        let node_id = format!("node-{}", i + 1);
        let attrs = element_attrs(&node_id, "node", node.source_line);
        match node.shape {
            Shape::Oval => {
                let rx = (w / 2.0).max(1.0);
                let ry = (h / 2.0).max(1.0);
                let _ = writeln!(
                    svg,
                    r#"  <ellipse cx="{cx:.1}" cy="{cy:.1}" rx="{rx:.1}" ry="{ry:.1}" fill="{surface}" stroke="{border}" stroke-width="1.5"{attrs}/>"#,
                    surface = escape_xml(&theme.surface),
                    border = escape_xml(&theme.border),
                );
            }
            Shape::Cylinder | Shape::Box => {
                let rx = if node.shape == Shape::Cylinder { 10 } else { 4 };
                let _ = writeln!(
                    svg,
                    r#"  <rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="{rx}" fill="{surface}" stroke="{border}" stroke-width="1.5"{attrs}/>"#,
                    surface = escape_xml(&theme.surface),
                    border = escape_xml(&theme.border),
                );
            }
        }
        elements.push(RenderedElement {
            id: node_id,
            kind: "node".to_string(),
            source_line: node.source_line,
            label: Some(node.label.clone()),
            bounds: Some(rect_bounds(x, y, w, h)),
        });
        let _ = writeln!(
            svg,
            r#"  <text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" font-weight="600" fill="{text}">{label}</text>"#,
            cy + 4.5,
            fs = theme.font_size,
            text = escape_xml(&theme.text),
            label = escape_xml(&node.label),
        );
    }

    svg.push_str("</svg>\n");
    Ok((
        ComponentRenderOutput {
            svg,
            elements,
            view_box: Some(rect_bounds(0.0, 0.0, total_w, total_h)),
        },
        warnings,
    ))
}

fn strip_node_keyword(line: &str) -> Option<(Shape, &str)> {
    for (kw, shape) in [
        ("component ", Shape::Box),
        ("node ", Shape::Box),
        ("cloud ", Shape::Oval),
        ("queue ", Shape::Box),
        ("frame ", Shape::Box),
        ("package ", Shape::Box),
        ("folder ", Shape::Box),
        ("artifact ", Shape::Box),
        ("object ", Shape::Box),
        ("usecase ", Shape::Oval),
        ("database ", Shape::Cylinder),
        ("actor ", Shape::Oval),
    ] {
        if let Some(rest) = line.strip_prefix(kw) {
            return Some((shape, rest.trim()));
        }
    }
    None
}

fn split_edge(line: &str) -> Option<(&str, &str)> {
    for op in ["-->", "->", "..>", "--"] {
        if let Some((lhs, rhs)) = line.split_once(op) {
            return Some((lhs.trim(), rhs.trim()));
        }
    }
    None
}
