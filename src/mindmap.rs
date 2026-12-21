//! Mindmap (`@startmindmap`) and WBS (`@startwbs`) parser and resvg-safe SVG renderer.

use std::fmt::Write as _;

use crate::svg::{escape_xml, estimate_width};
use crate::{DiagramTheme, MeasureWidthFn, RenderError, TextStyle};

#[derive(Debug, Clone, PartialEq, Eq)]
struct TreeNode {
    depth: usize,
    label: String,
}

pub(crate) fn looks_like_mindmap_or_wbs(source: &str) -> bool {
    let trimmed = source.trim_start();
    trimmed.starts_with("@startmindmap") || trimmed.starts_with("@startwbs")
}

pub(crate) fn render(
    source: &str,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> Result<String, RenderError> {
    let mut nodes: Vec<TreeNode> = Vec::new();
    let mut title: Option<String> = None;

    for raw in source.lines() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with('\'')
            || line.starts_with("@startmindmap")
            || line.starts_with("@endmindmap")
            || line.starts_with("@startwbs")
            || line.starts_with("@endwbs")
        {
            continue;
        }
        if let Some(rest) = line.strip_prefix("title ") {
            title = Some(rest.trim().to_string());
            continue;
        }
        let depth = line.chars().take_while(|&c| c == '*' || c == '+').count();
        if depth > 0 {
            let label = line[depth..].trim().to_string();
            if !label.is_empty() {
                nodes.push(TreeNode { depth, label });
            }
        }
    }

    if nodes.is_empty() {
        return Err(RenderError::Empty);
    }

    let padding = 24.0;
    let indent = 32.0;
    let row_h = 34.0;
    let box_h = 26.0;
    let title_h = if title.is_some() { 32.0 } else { 0.0 };

    let style = TextStyle {
        font_family: &theme.font_family,
        font_size: theme.font_size,
        font_weight: "normal",
    };

    let mut max_right = 220.0_f64;
    let mut widths = Vec::with_capacity(nodes.len());
    for node in &nodes {
        let w = estimate_width(&node.label, &style, measure_width).max(52.0) + 22.0;
        let x = padding + (node.depth.saturating_sub(1)) as f64 * indent;
        max_right = max_right.max(x + w + padding);
        widths.push(w);
    }

    let total_h = padding + title_h + nodes.len() as f64 * row_h + padding;

    let mut svg = String::new();
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{max_right:.1}" height="{total_h:.1}" viewBox="0 0 {max_right:.1} {total_h:.1}" font-family="{font}">"#,
        font = escape_xml(&theme.font_family),
    );
    let _ = writeln!(
        svg,
        r#"  <rect width="{max_right:.1}" height="{total_h:.1}" fill="{bg}" rx="6"/>"#,
        bg = escape_xml(&theme.background),
    );

    if let Some(t) = &title {
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" font-weight="700" fill="{text}">{label}</text>"#,
            max_right / 2.0,
            padding + theme.font_size as f64 * 0.8,
            fs = theme.font_size + 2.0,
            text = escape_xml(&theme.text),
            label = escape_xml(t),
        );
    }

    let mut parent_pos: Vec<(usize, f64, f64)> = Vec::new();
    for (i, (node, &w)) in nodes.iter().zip(widths.iter()).enumerate() {
        let x = padding + (node.depth.saturating_sub(1)) as f64 * indent;
        let y = padding + title_h + i as f64 * row_h;
        let cy = y + box_h / 2.0;

        while let Some(&(d, _, _)) = parent_pos.last() {
            if d >= node.depth {
                parent_pos.pop();
            } else {
                break;
            }
        }
        if let Some(&(_, px, py)) = parent_pos.last() {
            let _ = writeln!(
                svg,
                r#"  <path d="M {px:.1} {py:.1} V {cy:.1} H {x:.1}" fill="none" stroke="{border}" stroke-width="1.3"/>"#,
                border = escape_xml(&theme.border),
            );
        }

        let fill = if node.depth == 1 {
            &theme.container
        } else {
            &theme.surface
        };
        let _ = writeln!(
            svg,
            r#"  <rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{box_h:.1}" rx="6" fill="{fill}" stroke="{border}" stroke-width="1.3"/>"#,
            fill = escape_xml(fill),
            border = escape_xml(&theme.border),
        );
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" font-size="{fs:.1}" fill="{text}">{label}</text>"#,
            x + 11.0,
            cy + 4.5,
            fs = theme.font_size - 0.5,
            text = escape_xml(&theme.text),
            label = escape_xml(&node.label),
        );

        parent_pos.push((node.depth, x + 12.0, y + box_h));
    }

    svg.push_str("</svg>\n");
    Ok(svg)
}
