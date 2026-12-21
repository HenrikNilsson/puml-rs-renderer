//! State diagram parser and resvg-safe SVG renderer.

use std::fmt::Write as _;

use crate::svg::{element_attrs, escape_xml, estimate_width, line_bounds, rect_bounds};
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

        if let Some(rest) = line.strip_prefix("title ") {
            title = Some(rest.trim().to_string());
            continue;
        }

        if let Some(rest) = line.strip_prefix("state ") {
            let trimmed = rest.trim().trim_end_matches('{').trim();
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
    let title_h = if diagram.title.is_some() { 32.0 } else { 0.0 };

    let bold_style = TextStyle {
        font_family: &theme.font_family,
        font_size: theme.font_size,
        font_weight: "600",
    };

    let mut widths = Vec::with_capacity(diagram.states.len());
    for state in &diagram.states {
        if state.is_endpoint {
            widths.push(24.0);
        } else {
            let w = estimate_width(&state.label, &bold_style, measure_width).max(60.0) + 28.0;
            widths.push(w);
        }
    }

    let mut centers = Vec::with_capacity(diagram.states.len());
    let mut cursor_x = padding;
    for w in &widths {
        centers.push(cursor_x + w / 2.0);
        cursor_x += w + gap_x;
    }

    let total_w = (cursor_x - gap_x + padding).max(220.0);
    let cy = padding + title_h + 24.0 + box_h / 2.0;
    let total_h = cy + box_h / 2.0 + 36.0 + padding;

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

    // Transitions
    for (i, tr) in diagram.transitions.iter().enumerate() {
        let x1 = centers[tr.from];
        let x2 = centers[tr.to];
        let (sx, ex) = if tr.to > tr.from {
            (x1 + widths[tr.from] / 2.0, x2 - widths[tr.to] / 2.0)
        } else {
            (x1 - widths[tr.from] / 2.0, x2 + widths[tr.to] / 2.0)
        };
        let tr_id = format!("transition-{}", i + 1);
        let attrs = element_attrs(&tr_id, "transition", tr.source_line);
        let _ = writeln!(
            svg,
            r#"  <line x1="{sx:.1}" y1="{cy:.1}" x2="{ex:.1}" y2="{cy:.1}" stroke="{accent}" stroke-width="1.5" marker-end="url(#puml-state-arrow)"{attrs}/>"#,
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
            bounds: Some(line_bounds(sx, cy, ex, cy, 6.0)),
        });
        if !tr.label.is_empty() {
            let mid = (sx + ex) / 2.0;
            let _ = writeln!(
                svg,
                r#"  <text x="{mid:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" fill="{text}">{label}</text>"#,
                cy - 8.0,
                fs = theme.font_size - 2.0,
                text = escape_xml(&theme.text),
                label = escape_xml(&tr.label),
            );
        }
    }

    // State nodes
    for (i, ((state, &w), &cx)) in diagram
        .states
        .iter()
        .zip(widths.iter())
        .zip(centers.iter())
        .enumerate()
    {
        let state_id = format!("state-{}", i + 1);
        if state.is_endpoint {
            let _ = writeln!(
                svg,
                r#"  <circle cx="{cx:.1}" cy="{cy:.1}" r="10" fill="{text}"/>"#,
                text = escape_xml(&theme.text),
            );
        } else {
            let x = cx - w / 2.0;
            let y = cy - box_h / 2.0;
            let attrs = element_attrs(&state_id, "state", state.source_line);
            let _ = writeln!(
                svg,
                r#"  <rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{box_h:.1}" rx="10" fill="{surface}" stroke="{border}" stroke-width="1.5"{attrs}/>"#,
                surface = escape_xml(&theme.surface),
                border = escape_xml(&theme.border),
            );
            elements.push(RenderedElement {
                id: state_id,
                kind: "state".to_string(),
                source_line: state.source_line,
                label: Some(state.label.clone()),
                bounds: Some(rect_bounds(x, y, w, box_h)),
            });
            let _ = writeln!(
                svg,
                r#"  <text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" font-weight="600" fill="{text}">{label}</text>"#,
                cy + 4.5,
                fs = theme.font_size,
                text = escape_xml(&theme.text),
                label = escape_xml(&state.label),
            );
        }
    }

    svg.push_str("</svg>\n");
    StateRenderOutput {
        svg,
        elements,
        view_box: Some(rect_bounds(0.0, 0.0, total_w, total_h)),
    }
}
