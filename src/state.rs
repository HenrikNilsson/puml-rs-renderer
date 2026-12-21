//! State diagram parser and resvg-safe SVG renderer.

use std::fmt::Write as _;

use crate::layered::{self, Direction, LayoutConfig, LayoutEdge, LayoutNode};
use crate::svg::{
    clamp_finite, element_attrs, escape_xml, estimate_width, polyline_bounds, rect_bounds,
};
use crate::{DiagramTheme, MeasureWidthFn, RenderError, RenderWarning, RenderedElement, TextStyle};

#[derive(Debug, Clone, PartialEq, Eq)]
struct StateNode {
    id: String,
    label: String,
    is_endpoint: bool,
    source_line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Transition {
    from: usize,
    to: usize,
    label: String,
    source_line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StateDiagram {
    title: Option<String>,
    states: Vec<StateNode>,
    transitions: Vec<Transition>,
    warnings: Vec<RenderWarning>,
    left_to_right: bool,
}

pub(crate) fn looks_like_state_diagram(source: &str) -> bool {
    for raw in source.lines() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with('\'')
            || line.starts_with("@startuml")
            || line.starts_with("@enduml")
            || line.starts_with("title ")
        {
            continue;
        }
        if line.starts_with("state ") || line.contains("[*]") {
            return true;
        }
    }
    false
}

struct StateRenderOutput {
    svg: String,
    elements: Vec<RenderedElement>,
    view_box: Option<crate::SvgRect>,
}

pub(crate) fn render_with_report(
    source: &str,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> Result<crate::RenderReport, RenderError> {
    let diagram = parse_state_diagram(source)?;
    let warnings = diagram.warnings.clone();
    let out = render_state_svg(&diagram, theme, measure_width);
    Ok(crate::RenderReport {
        svg: out.svg,
        diagram_kind: crate::DiagramKind::State,
        warnings,
        elements: out.elements,
        view_box: out.view_box,
    })
}

fn get_or_add_state(
    states: &mut Vec<StateNode>,
    id: &str,
    label: Option<&str>,
    source_line: Option<usize>,
) -> usize {
    let id = id.trim().trim_matches('"');
    if let Some(idx) = states.iter().position(|s| s.id == id) {
        if states[idx].source_line.is_none() {
            states[idx].source_line = source_line;
        }
        idx
    } else {
        let idx = states.len();
        states.push(StateNode {
            id: id.to_string(),
            label: label.unwrap_or(id).to_string(),
            is_endpoint: id == "[*]",
            source_line,
        });
        idx
    }
}

fn parse_state_diagram(source: &str) -> Result<StateDiagram, RenderError> {
    let mut title: Option<String> = None;
    let mut states: Vec<StateNode> = Vec::new();
    let mut transitions: Vec<Transition> = Vec::new();
    let mut warnings: Vec<RenderWarning> = Vec::new();
    let mut left_to_right = false;

    for (line_no0, raw_line) in source.lines().enumerate() {
        let line_no = line_no0 + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('\'') {
            continue;
        }
        if line.starts_with("@startuml") || line.starts_with("@enduml") {
            continue;
        }
        if line.starts_with("skinparam ") || line.starts_with("hide ") {
            warnings.push(RenderWarning {
                message: "state diagram style lines are ignored".to_string(),
                source_line: Some(line_no),
            });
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

        if let Some(rest) = line.strip_prefix("state ") {
            let rest = rest.trim();
            // Composite states are flattened in Phase 3; strip only the
            // trailing brace so it never becomes part of the state name.
            let trimmed = rest.strip_suffix('{').unwrap_or(rest).trim();
            if let Some((label, id)) = trimmed.split_once(" as ") {
                get_or_add_state(
                    &mut states,
                    id.trim(),
                    Some(label.trim().trim_matches('"')),
                    Some(line_no),
                );
            } else {
                get_or_add_state(&mut states, trimmed, None, Some(line_no));
            }
            // Minimal support for composite-state syntax: ignore the opening brace.
            continue;
        }

        if line == "}" {
            // Minimal support for composite-state blocks.
            continue;
        }

        if let Some((lhs, rhs_label)) = line.split_once("-->") {
            let (rhs, label) = match rhs_label.split_once(':') {
                Some((r, l)) => (r.trim(), l.trim().to_string()),
                None => (rhs_label.trim(), String::new()),
            };
            let from = get_or_add_state(&mut states, lhs, None, Some(line_no));
            let to = get_or_add_state(&mut states, rhs, None, Some(line_no));
            transitions.push(Transition {
                from,
                to,
                label,
                source_line: Some(line_no),
            });
        } else {
            return Err(RenderError::Unsupported(line.to_string()));
        }
    }

    if states.is_empty() {
        return Err(RenderError::Empty);
    }

    Ok(StateDiagram {
        title,
        states,
        transitions,
        warnings,
        left_to_right,
    })
}

fn render_state_svg(
    diagram: &StateDiagram,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> StateRenderOutput {
    let padding = 24.0;
    let gap_x = 64.0;
    let box_h = 38.0;
    let endpoint_size = 24.0;
    let title_h = if diagram.title.is_some() { 32.0 } else { 0.0 };

    let bold_style = TextStyle {
        font_family: &theme.font_family,
        font_size: theme.font_size,
        font_weight: "600",
    };
    let label_style = TextStyle {
        font_family: &theme.font_family,
        font_size: (theme.font_size - 2.0).max(1.0),
        font_weight: "normal",
    };

    let widths: Vec<f64> = diagram
        .states
        .iter()
        .map(|state| {
            if state.is_endpoint {
                endpoint_size
            } else {
                estimate_width(&state.label, &bold_style, measure_width).max(60.0) + 28.0
            }
        })
        .collect();
    let heights: Vec<f64> = diagram
        .states
        .iter()
        .map(|state| {
            if state.is_endpoint {
                endpoint_size
            } else {
                box_h
            }
        })
        .collect();

    let label_sizes: Vec<Option<(f64, f64)>> = diagram
        .transitions
        .iter()
        .map(|tr| {
            if tr.label.is_empty() {
                None
            } else {
                Some((
                    estimate_width(&tr.label, &label_style, measure_width) + 12.0,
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
    let layout_edges: Vec<LayoutEdge> = diagram
        .transitions
        .iter()
        .zip(label_sizes.iter())
        .map(|(tr, label)| LayoutEdge {
            from: tr.from,
            to: tr.to,
            label: *label,
        })
        .collect();
    let result = layered::layout(
        &layout_nodes,
        &layout_edges,
        &LayoutConfig {
            direction: if diagram.left_to_right {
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
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{total_w:.1}" height="{total_h:.1}" viewBox="0 0 {total_w:.1} {total_h:.1}" font-family="{font}">"#,
        font = escape_xml(&theme.font_family),
    );
    let _ = writeln!(
        svg,
        r#"  <rect width="{total_w:.1}" height="{total_h:.1}" fill="{bg}" rx="6"/>"#,
        bg = escape_xml(&theme.background),
    );
    let _ = writeln!(
        svg,
        r#"  <defs><marker id="puml-state-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M 0 0 L 10 5 L 0 10 z" fill="{accent}"/></marker></defs>"#,
        accent = escape_xml(&theme.accent),
    );

    if let Some(title) = &diagram.title {
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" font-weight="700" fill="{text}">{label}</text>"#,
            total_w / 2.0,
            padding + theme.font_size as f64 * 0.8,
            fs = theme.font_size + 2.0,
            text = escape_xml(&theme.text),
            label = escape_xml(title),
        );
    }

    for (i, (tr, route)) in diagram
        .transitions
        .iter()
        .zip(result.edges.iter())
        .enumerate()
    {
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
        let tr_id = format!("transition-{}", i + 1);
        let attrs = element_attrs(&tr_id, "transition", tr.source_line);
        let _ = writeln!(
            svg,
            r#"  <polyline points="{point_string}" fill="none" stroke="{accent}" stroke-width="1.5" marker-end="url(#puml-state-arrow)"{attrs}/>"#,
            accent = escape_xml(&theme.accent),
        );
        elements.push(RenderedElement {
            id: tr_id,
            kind: "transition".to_string(),
            source_line: tr.source_line,
            label: if tr.label.is_empty() {
                None
            } else {
                Some(tr.label.clone())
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
                label = escape_xml(&tr.label),
            );
        }
    }

    for (i, (state, pos)) in diagram.states.iter().zip(result.nodes.iter()).enumerate() {
        let x = clamp_finite(pos.x, 0.0, 0.0, total_w);
        let y = clamp_finite(pos.y + title_h, 0.0, 0.0, total_h);
        let w = widths.get(i).copied().unwrap_or(endpoint_size);
        let h = heights.get(i).copied().unwrap_or(box_h);
        let state_id = format!("state-{}", i + 1);
        let attrs = element_attrs(&state_id, "state", state.source_line);

        if state.is_endpoint {
            let cx = clamp_finite(x + w / 2.0, 0.0, 0.0, total_w);
            let cy = clamp_finite(y + h / 2.0, 0.0, 0.0, total_h);
            let r = (w.min(h) / 2.0).max(1.0);
            let _ = writeln!(
                svg,
                r#"  <circle cx="{cx:.1}" cy="{cy:.1}" r="{r:.1}" fill="{text}"{attrs}/>"#,
                text = escape_xml(&theme.text),
            );
            elements.push(RenderedElement {
                id: state_id,
                kind: "state".to_string(),
                source_line: state.source_line,
                label: Some(state.label.clone()),
                bounds: Some(rect_bounds(cx - r, cy - r, r * 2.0, r * 2.0)),
            });
            continue;
        }

        let _ = writeln!(
            svg,
            r#"  <rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="10" fill="{surface}" stroke="{border}" stroke-width="1.5"{attrs}/>"#,
            surface = escape_xml(&theme.surface),
            border = escape_xml(&theme.border),
        );
        elements.push(RenderedElement {
            id: state_id,
            kind: "state".to_string(),
            source_line: state.source_line,
            label: Some(state.label.clone()),
            bounds: Some(rect_bounds(x, y, w, h)),
        });
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" font-weight="600" fill="{text}">{label}</text>"#,
            x + w / 2.0,
            y + h / 2.0 + 4.5,
            fs = theme.font_size,
            text = escape_xml(&theme.text),
            label = escape_xml(&state.label),
        );
    }

    svg.push_str("</svg>\n");
    StateRenderOutput {
        svg,
        elements,
        view_box: Some(rect_bounds(0.0, 0.0, total_w, total_h)),
    }
}
