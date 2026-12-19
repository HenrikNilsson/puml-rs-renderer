//! Shared SVG formatting and text-measurement helpers.

use crate::{MeasureWidthFn, TextStyle};

pub(crate) fn estimate_width(
    text: &str,
    style: &TextStyle<'_>,
    measure_width: Option<&MeasureWidthFn>,
) -> f64 {
    if let Some(cb) = measure_width {
        return cb(text, style);
    }
    text.chars().count() as f64 * (style.font_size as f64 * 0.58)
}

pub(crate) fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Returns the point on the perimeter of a centered rectangle `(cx, cy, w, h)`
/// lying on the ray from `(cx, cy)` toward `(tx, ty)`.
pub(crate) fn clip_line_to_rect(cx: f64, cy: f64, w: f64, h: f64, tx: f64, ty: f64) -> (f64, f64) {
    let dx = tx - cx;
    let dy = ty - cy;
    if dx.abs() < f64::EPSILON && dy.abs() < f64::EPSILON {
        return (cx, cy);
    }
    let hw = w / 2.0;
    let hh = h / 2.0;
    let sx = if dx.abs() > f64::EPSILON {
        hw / dx.abs()
    } else {
        f64::INFINITY
    };
    let sy = if dy.abs() > f64::EPSILON {
        hh / dy.abs()
    } else {
        f64::INFINITY
    };
    let t = sx.min(sy);
    (cx + dx * t, cy + dy * t)
}
