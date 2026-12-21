//! Gantt chart (`@startgantt`) parser and resvg-safe SVG renderer.

use std::fmt::Write as _;

use crate::svg::{escape_xml, estimate_width};
use crate::{DiagramTheme, MeasureWidthFn, RenderError, TextStyle};

#[derive(Debug, Clone)]
struct Task {
    name: String,
    start: f64,
    duration: f64,
}

pub(crate) fn looks_like_gantt(source: &str) -> bool {
    source.trim_start().starts_with("@startgantt")
}

pub(crate) fn render(
    source: &str,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> Result<String, RenderError> {
    let mut title: Option<String> = None;
    let mut tasks: Vec<Task> = Vec::new();

    for raw in source.lines() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with('\'')
            || line.starts_with("@startgantt")
            || line.starts_with("@endgantt")
        {
            continue;
        }
        if let Some(rest) = line.strip_prefix("title ") {
            title = Some(rest.trim().to_string());
            continue;
        }
        if let Some(rest) = line.strip_prefix('[')
            && let Some((name, after)) = rest.split_once(']')
        {
            let name = name.trim();
            let after = after.trim();
            if let Some(dur_str) = after.strip_prefix("lasts ") {
                let days = dur_str
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<f64>().ok())
                    .unwrap_or(1.0);
                if let Some(t) = tasks.iter_mut().find(|t| t.name == name) {
                    t.duration = days;
                } else {
                    tasks.push(Task {
                        name: name.to_string(),
                        start: 0.0,
                        duration: days,
                    });
                }
            } else if let Some(dep_rest) = after.strip_prefix("starts at [")
                && let Some((dep_name, _)) = dep_rest.split_once(']')
            {
                let dep_end = tasks
                    .iter()
                    .find(|t| t.name == dep_name.trim())
                    .map(|t| t.start + t.duration)
                    .unwrap_or(0.0);
                if let Some(t) = tasks.iter_mut().find(|t| t.name == name) {
                    t.start = dep_end;
                } else {
                    tasks.push(Task {
                        name: name.to_string(),
                        start: dep_end,
                        duration: 1.0,
                    });
                }
            }
        }
    }

    if tasks.is_empty() {
        return Err(RenderError::Empty);
    }

    let padding = 24.0;
    let row_h = 30.0;
    let bar_h = 18.0;
    let day_w = 24.0;
    let title_h = if title.is_some() { 32.0 } else { 0.0 };

    let style = TextStyle {
        font_family: &theme.font_family,
        font_size: theme.font_size - 1.0,
        font_weight: "normal",
    };

    let label_col_w = tasks
        .iter()
        .map(|t| estimate_width(&t.name, &style, measure_width))
        .fold(90.0_f64, f64::max)
        + 16.0;
    let max_day = tasks
        .iter()
        .map(|t| t.start + t.duration)
        .fold(5.0_f64, f64::max);
    let chart_x = padding + label_col_w;
    let total_w = chart_x + max_day * day_w + padding;
    let total_h = padding + title_h + tasks.len() as f64 * row_h + padding;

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

    for (i, task) in tasks.iter().enumerate() {
        let y = padding + title_h + i as f64 * row_h;
        let _ = writeln!(
            svg,
            r#"  <text x="{padding:.1}" y="{:.1}" font-size="{fs:.1}" fill="{text}">{label}</text>"#,
            y + bar_h * 0.75 + 2.0,
            fs = theme.font_size - 1.0,
            text = escape_xml(&theme.text),
            label = escape_xml(&task.name),
        );
        let bx = chart_x + task.start * day_w;
        let bw = (task.duration * day_w).max(8.0);
        let _ = writeln!(
            svg,
            r#"  <rect x="{bx:.1}" y="{:.1}" width="{bw:.1}" height="{bar_h:.1}" rx="3" fill="{accent}" opacity="0.85"/>"#,
            y + 2.0,
            accent = escape_xml(&theme.accent),
        );
    }

    svg.push_str("</svg>\n");
    Ok(svg)
}
