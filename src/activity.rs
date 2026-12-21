//! Activity diagram parser and resvg-safe SVG renderer.

use std::fmt::Write as _;

use crate::svg::{element_attrs, escape_xml, estimate_width, rect_bounds};
use crate::{DiagramTheme, MeasureWidthFn, RenderError, RenderWarning, RenderedElement, TextStyle};

#[derive(Debug, Clone, PartialEq, Eq)]
enum ActivityNode {
    Start(usize),
    Stop(usize),
    Action(String, usize),
    Decision(String, usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActivityDiagram {
    title: Option<String>,
    nodes: Vec<ActivityNode>,
    warnings: Vec<RenderWarning>,
}

struct ActivityRenderOutput {
    svg: String,
    elements: Vec<RenderedElement>,
    view_box: Option<crate::SvgRect>,
}

pub(crate) fn looks_like_activity_diagram(source: &str) -> bool {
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
        if line == "start"
            || line == "stop"
            || (line.starts_with(':') && line.ends_with(';'))
            || line.starts_with("if (")
        {
            return true;
        }
    }
    false
}

pub(crate) fn render_with_report(
    source: &str,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> Result<crate::RenderReport, RenderError> {
    let diagram = parse_activity_diagram(source)?;
    let warnings = diagram.warnings.clone();
    let out = render_activity_svg(&diagram, theme, measure_width);
    Ok(crate::RenderReport {
        svg: out.svg,
        diagram_kind: crate::DiagramKind::Activity,
        warnings,
        elements: out.elements,
        view_box: out.view_box,
    })
}

fn parse_activity_diagram(source: &str) -> Result<ActivityDiagram, RenderError> {
    let mut title: Option<String> = None;
    let mut nodes: Vec<ActivityNode> = Vec::new();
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
        if line.starts_with("skinparam ") {
            warnings.push(RenderWarning {
                message: "skinparam lines are ignored by the built-in renderer".to_string(),
                source_line: Some(line_no),
            });
            continue;
        }
        if line == "endif" || line.starts_with("else") {
            warnings.push(RenderWarning {
                message: "activity branches are flattened in this renderer".to_string(),
                source_line: Some(line_no),
            });
            continue;
        }

        if let Some(rest) = line.strip_prefix("title ") {
            title = Some(rest.trim().to_string());
            continue;
        }

        if line == "start" {
            nodes.push(ActivityNode::Start(line_no));
        } else if line == "stop" || line == "end" {
            nodes.push(ActivityNode::Stop(line_no));
        } else if let Some(inner) = line.strip_prefix(':').and_then(|s| s.strip_suffix(';')) {
            nodes.push(ActivityNode::Action(inner.trim().to_string(), line_no));
        } else if let Some(rest) = line.strip_prefix("if (") {
            let cond = rest
                .split_once(')')
                .map(|(c, _)| c.trim())
                .unwrap_or(rest.trim());
            nodes.push(ActivityNode::Decision(cond.to_string(), line_no));
        } else {
            return Err(RenderError::Unsupported(line.to_string()));
        }
    }

    if nodes.is_empty() {
        return Err(RenderError::Empty);
    }

    Ok(ActivityDiagram {
        title,
        nodes,
        warnings,
    })
}

fn render_activity_svg(
    diagram: &ActivityDiagram,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> ActivityRenderOutput {
    let padding = 24.0;
    let gap_y = 26.0;
    let action_h = 34.0;
    let decision_h = 44.0;
    let title_h = if diagram.title.is_some() { 32.0 } else { 0.0 };

    let normal_style = TextStyle {
        font_family: &theme.font_family,
        font_size: theme.font_size,
        font_weight: "normal",
    };

    let mut max_w = 180.0_f64;
    for node in &diagram.nodes {
        match node {
            ActivityNode::Action(label, _) => {
                max_w = max_w.max(estimate_width(label, &normal_style, measure_width) + 40.0);
            }
            ActivityNode::Decision(label, _) => {
                max_w = max_w.max(estimate_width(label, &normal_style, measure_width) + 64.0);
            }
            ActivityNode::Start(_) | ActivityNode::Stop(_) => {}
        }
    }

    let total_w = max_w + padding * 2.0;
    let cx = total_w / 2.0;
    let content_h: f64 = diagram
        .nodes
        .iter()
        .enumerate()
        .map(|(i, node)| {
            let h = match node {
                ActivityNode::Start(_) | ActivityNode::Stop(_) => 24.0,
                ActivityNode::Action(_, _) => action_h,
                ActivityNode::Decision(_, _) => decision_h,
            };
            if i + 1 < diagram.nodes.len() {
                h + gap_y
            } else {
                h
            }
        })
        .sum();
    let total_h = padding + title_h + content_h + padding;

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
        r#"  <defs><marker id="puml-act-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M 0 0 L 10 5 L 0 10 z" fill="{accent}"/></marker></defs>"#,
        accent = escape_xml(&theme.accent),
    );

    if let Some(title) = &diagram.title {
        let _ = writeln!(
            svg,
            r#"  <text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" font-weight="700" fill="{text}">{label}</text>"#,
            padding + theme.font_size as f64 * 0.8,
            fs = theme.font_size + 2.0,
            text = escape_xml(&theme.text),
            label = escape_xml(title),
        );
    }

    let mut y = padding + title_h;
    for (i, node) in diagram.nodes.iter().enumerate() {
        let node_id = format!("node-{}", i + 1);
        let h = match node {
            ActivityNode::Start(source_line) => {
                let attrs = element_attrs(&node_id, "start", Some(*source_line));
                let _ = writeln!(
                    svg,
                    r#"  <circle cx="{cx:.1}" cy="{:.1}" r="10" fill="{text}"{attrs}/>"#,
                    y + 12.0,
                    text = escape_xml(&theme.text),
                );
                elements.push(RenderedElement {
                    id: node_id,
                    kind: "start".to_string(),
                    source_line: Some(*source_line),
                    label: None,
                    bounds: Some(rect_bounds(cx - 10.0, y + 2.0, 20.0, 20.0)),
                });
                24.0
            }
            ActivityNode::Stop(source_line) => {
                let attrs = element_attrs(&node_id, "stop", Some(*source_line));
                let _ = writeln!(
                    svg,
                    r#"  <circle cx="{cx:.1}" cy="{:.1}" r="11" fill="none" stroke="{text}" stroke-width="2"{attrs}/>"#,
                    y + 12.0,
                    text = escape_xml(&theme.text),
                );
                let _ = writeln!(
                    svg,
                    r#"  <circle cx="{cx:.1}" cy="{:.1}" r="6" fill="{text}"/>"#,
                    y + 12.0,
                    text = escape_xml(&theme.text),
                );
                elements.push(RenderedElement {
                    id: node_id,
                    kind: "stop".to_string(),
                    source_line: Some(*source_line),
                    label: None,
                    bounds: Some(rect_bounds(cx - 11.0, y + 1.0, 22.0, 22.0)),
                });
                24.0
            }
            ActivityNode::Action(label, source_line) => {
                let w = estimate_width(label, &normal_style, measure_width).max(80.0) + 32.0;
                let x = cx - w / 2.0;
                let attrs = element_attrs(&node_id, "action", Some(*source_line));
                let _ = writeln!(
                    svg,
                    r#"  <rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{action_h:.1}" rx="12" fill="{surface}" stroke="{border}" stroke-width="1.5"{attrs}/>"#,
                    surface = escape_xml(&theme.surface),
                    border = escape_xml(&theme.border),
                );
                elements.push(RenderedElement {
                    id: node_id,
                    kind: "action".to_string(),
                    source_line: Some(*source_line),
                    label: Some(label.clone()),
                    bounds: Some(rect_bounds(x, y, w, action_h)),
                });
                let _ = writeln!(
                    svg,
                    r#"  <text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" fill="{text}">{label}</text>"#,
                    y + action_h / 2.0 + 4.5,
                    fs = theme.font_size,
                    text = escape_xml(&theme.text),
                    label = escape_xml(label),
                );
                action_h
            }
            ActivityNode::Decision(label, source_line) => {
                let hw =
                    (estimate_width(label, &normal_style, measure_width) / 2.0 + 26.0).max(52.0);
                let hh = decision_h / 2.0;
                let my = y + hh;
                let attrs = element_attrs(&node_id, "decision", Some(*source_line));
                let _ = writeln!(
                    svg,
                    r#"  <polygon points="{cx:.1},{y:.1} {:.1},{my:.1} {cx:.1},{:.1} {:.1},{my:.1}" fill="{container}" stroke="{border}" stroke-width="1.5"{attrs}/>"#,
                    cx + hw,
                    y + decision_h,
                    cx - hw,
                    container = escape_xml(&theme.container),
                    border = escape_xml(&theme.border),
                );
                elements.push(RenderedElement {
                    id: node_id,
                    kind: "decision".to_string(),
                    source_line: Some(*source_line),
                    label: Some(label.clone()),
                    bounds: Some(rect_bounds(cx - hw, y, hw * 2.0, decision_h)),
                });
                let _ = writeln!(
                    svg,
                    r#"  <text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" fill="{text}">{label}</text>"#,
                    my + 4.5,
                    fs = theme.font_size - 1.0,
                    text = escape_xml(&theme.text),
                    label = escape_xml(label),
                );
                decision_h
            }
        };

        if i + 1 < diagram.nodes.len() {
            let y1 = y + h;
            let y2 = y1 + gap_y;
            let _ = writeln!(
                svg,
                r#"  <line x1="{cx:.1}" y1="{y1:.1}" x2="{cx:.1}" y2="{y2:.1}" stroke="{accent}" stroke-width="1.5" marker-end="url(#puml-act-arrow)"/>"#,
                accent = escape_xml(&theme.accent),
            );
        }
        y += h + gap_y;
    }

    svg.push_str("</svg>\n");
    ActivityRenderOutput {
        svg,
        elements,
        view_box: Some(rect_bounds(0.0, 0.0, total_w, total_h)),
    }
}
