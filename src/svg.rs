//! Shared SVG formatting and text-measurement helpers.

use crate::{MeasureWidthFn, SvgRect, TextStyle};

pub(crate) fn estimate_width(
    text: &str,
    style: &TextStyle<'_>,
    measure_width: Option<&MeasureWidthFn<'_>>,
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

/// Attributes shared by every interactive SVG element.
///
/// The `id` values match `RenderReport.elements[].id`, so a host can go from a
/// hit-tested SVG element to source metadata without re-parsing the diagram.
pub(crate) fn element_attrs(id: &str, kind: &str, source_line: Option<usize>) -> String {
    let mut attrs = format!(
        " data-puml-id=\"{}\" data-puml-kind=\"{}\"",
        escape_xml(id),
        escape_xml(kind)
    );
    if let Some(line) = source_line {
        let _ = write!(attrs, " data-puml-line=\"{line}\"");
    }
    attrs
}

use std::fmt::Write as _;

pub(crate) fn rect_bounds(x: f64, y: f64, width: f64, height: f64) -> SvgRect {
    SvgRect {
        x,
        y,
        width,
        height,
    }
}

/// Hit-test bounds for a straight line, with an optional padding so thin lines
/// remain clickable.
pub(crate) fn line_bounds(x1: f64, y1: f64, x2: f64, y2: f64, padding: f64) -> SvgRect {
    let left = x1.min(x2) - padding;
    let top = y1.min(y2) - padding;
    let right = x1.max(x2) + padding;
    let bottom = y1.max(y2) + padding;
    SvgRect {
        x: left,
        y: top,
        width: (right - left).max(1.0),
        height: (bottom - top).max(1.0),
    }
}

/// Hit-test bounds for a polyline. Degenerate lines still produce a 1x1 box.
pub(crate) fn polyline_bounds(points: &[(f64, f64)], padding: f64) -> SvgRect {
    let mut xs = points
        .iter()
        .map(|(x, _)| clamp_finite(*x, 0.0, -MAX_COORD, MAX_COORD));
    let mut ys = points
        .iter()
        .map(|(_, y)| clamp_finite(*y, 0.0, -MAX_COORD, MAX_COORD));
    let (Some(mut left), Some(mut top)) = (xs.next(), ys.next()) else {
        return rect_bounds(0.0, 0.0, 1.0, 1.0);
    };
    let mut right = left;
    let mut bottom = top;
    for x in xs {
        left = left.min(x);
        right = right.max(x);
    }
    for y in ys {
        top = top.min(y);
        bottom = bottom.max(y);
    }
    let padding = clamp_finite(padding, 0.0, 0.0, MAX_COORD);
    SvgRect {
        x: left - padding,
        y: top - padding,
        width: (right - left + padding * 2.0).max(1.0),
        height: (bottom - top + padding * 2.0).max(1.0),
    }
}

/// Replaces non-finite measurements with `fallback` and clamps to a safe range.
pub(crate) fn clamp_finite(value: f64, fallback: f64, min: f64, max: f64) -> f64 {
    let value = if value.is_finite() { value } else { fallback };
    value.clamp(min, max)
}

const MAX_COORD: f64 = 1_000_000_000.0;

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
