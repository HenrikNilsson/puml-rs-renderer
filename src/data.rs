//! JSON (`@startjson`) and YAML (`@startyaml`) resvg-safe SVG card renderer.

use std::fmt::Write as _;

use crate::svg::{escape_xml, estimate_width};
use crate::{DiagramTheme, MeasureWidthFn, RenderError, TextStyle};

pub(crate) fn looks_like_data_diagram(source: &str) -> bool {
    let trimmed = source.trim_start();
    trimmed.starts_with("@startjson") || trimmed.starts_with("@startyaml")
}

pub(crate) fn render(
    source: &str,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> Result<String, RenderError> {
    let is_json = source.trim_start().starts_with("@startjson");
    let label = if is_json { "JSON" } else { "YAML" };

    let mut lines: Vec<&str> = Vec::new();
    for raw in source.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("@startjson")
            || trimmed.starts_with("@endjson")
            || trimmed.starts_with("@startyaml")
            || trimmed.starts_with("@endyaml")
        {
            continue;
        }
        lines.push(raw.trim_end());
    }

    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        return Err(RenderError::Empty);
    }

    let padding = 20.0;
    let header_h = 28.0;
    let row_h = 20.0;
    let style = TextStyle {
        font_family: &theme.font_family,
        font_size: theme.font_size - 1.5,
        font_weight: "normal",
    };

    let max_line_w = lines
        .iter()
        .map(|l| estimate_width(l, &style, measure_width))
        .fold(140.0_f64, f64::max);
    let total_w = max_line_w + padding * 2.0 + 16.0;
    let total_h = header_h + lines.len() as f64 * row_h + padding;

    let mut svg = String::new();
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{total_w:.1}" height="{total_h:.1}" viewBox="0 0 {total_w:.1} {total_h:.1}" font-family="{font}">"#,
        font = escape_xml(&theme.font_family),
    );
    let _ = writeln!(
        svg,
        r#"  <rect width="{total_w:.1}" height="{total_h:.1}" fill="{surface}" stroke="{border}" stroke-width="1.5" rx="6"/>"#,
        surface = escape_xml(&theme.surface),
        border = escape_xml(&theme.border),
    );
    let _ = writeln!(
        svg,
        r#"  <rect x="0" y="0" width="{total_w:.1}" height="{header_h:.1}" fill="{container}" rx="6"/>"#,
        container = escape_xml(&theme.container),
    );
    let _ = writeln!(
        svg,
        r#"  <text x="14" y="19" font-size="{fs:.1}" font-weight="700" fill="{text}">{label}</text>"#,
        fs = theme.font_size - 1.0,
        text = escape_xml(&theme.text),
    );

    let mut y = header_h + 18.0;
    for line in &lines {
        let _ = writeln!(
            svg,
            r#"  <text x="16" y="{y:.1}" font-size="{fs:.1}" fill="{text}" xml:space="preserve">{content}</text>"#,
            fs = theme.font_size - 1.5,
            text = escape_xml(&theme.text),
            content = escape_xml(line),
        );
        y += row_h;
    }

    svg.push_str("</svg>\n");
    Ok(svg)
}
