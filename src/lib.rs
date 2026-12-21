//! Pure-Rust PlantUML to resvg-safe SVG renderer.
//!
//! Designed to mirror the contract Zed uses in `crates/mermaid_render`:
//! - Accepts semantic theme colors (`DiagramTheme`) instead of hardcoded styles.
//! - Accepts an optional text-width measurement callback so callers like GPUI
//!   can supply accurate glyph metrics without pulling GPUI into this crate.
//! - Emits clean, deterministic, resvg-safe SVG with no external JS or JVM.

mod activity;
mod class;
mod component;
mod data;
mod er;
mod gantt;
mod layered;
mod mindmap;
mod sequence;
mod state;
mod svg;

use std::fmt;

/// Error returned when a PlantUML diagram cannot be parsed or rendered.
#[derive(Debug)]
pub enum RenderError {
    Empty,
    Unsupported(String),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("no PlantUML diagram found"),
            Self::Unsupported(line) => write!(f, "unsupported diagram syntax: {line}"),
        }
    }
}

impl std::error::Error for RenderError {}

/// Semantic color and typography tokens supplied by the host editor (e.g. Zed).
#[derive(Debug, Clone)]
pub struct DiagramTheme {
    pub dark_mode: bool,
    pub font_family: String,
    pub font_size: f32,
    pub background: String,
    pub surface: String,
    pub container: String,
    pub border: String,
    pub text: String,
    pub accent: String,
}

/// Detected PlantUML diagram family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagramKind {
    Sequence,
    Class,
    State,
    Activity,
    Component,
    Er,
    Mindmap,
    Gantt,
    Data,
}

/// A non-fatal diagnostic produced during rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderWarning {
    pub message: String,
    pub source_line: Option<usize>,
}

/// Axis-aligned bounds of a rendered element in SVG user coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SvgRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Rendered element metadata for editor integrations (click-to-source, highlight).
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedElement {
    pub id: String,
    pub kind: String,
    pub source_line: Option<usize>,
    pub label: Option<String>,
    pub bounds: Option<SvgRect>,
}

/// Result of rendering a diagram, including diagnostics and element metadata.
#[derive(Debug, Clone)]
pub struct RenderReport {
    pub svg: String,
    pub diagram_kind: DiagramKind,
    pub warnings: Vec<RenderWarning>,
    pub elements: Vec<RenderedElement>,
    /// Natural SVG user-coordinate size, used to scale element bounds into
    /// display pixels.
    pub view_box: Option<SvgRect>,
}

impl Default for DiagramTheme {
    fn default() -> Self {
        Self {
            dark_mode: false,
            font_family: "IBM Plex Sans, sans-serif".to_string(),
            font_size: 14.0,
            background: "#ffffff".to_string(),
            surface: "#f8fafc".to_string(),
            container: "#f1f5f9".to_string(),
            border: "#94a3b8".to_string(),
            text: "#0f172a".to_string(),
            accent: "#2563eb".to_string(),
        }
    }
}

/// Minimal text style passed to the caller's width-measurement callback.
#[derive(Debug, Clone)]
pub struct TextStyle<'a> {
    pub font_family: &'a str,
    pub font_size: f32,
    pub font_weight: &'a str,
}

/// Callback signature for host-provided text-width measurement.
pub type MeasureWidthFn<'a> = dyn Fn(&str, &TextStyle<'_>) -> f64 + 'a;

fn detect_kind(source: &str) -> DiagramKind {
    if mindmap::looks_like_mindmap_or_wbs(source) {
        return DiagramKind::Mindmap;
    }
    if gantt::looks_like_gantt(source) {
        return DiagramKind::Gantt;
    }
    if data::looks_like_data_diagram(source) {
        return DiagramKind::Data;
    }

    let is_uml_block = source.lines().any(|l| l.trim().starts_with("@startuml"));
    let looks_er = er::looks_like_er_diagram(source);
    let looks_class = class::looks_like_class_diagram(source);
    let looks_state = state::looks_like_state_diagram(source);
    let looks_component = component::looks_like_component_or_usecase(source);
    let looks_activity = activity::looks_like_activity_diagram(source);

    if is_uml_block {
        if looks_class {
            return DiagramKind::Class;
        }
        if looks_state {
            return DiagramKind::State;
        }
        if looks_component {
            return DiagramKind::Component;
        }
        if looks_activity {
            return DiagramKind::Activity;
        }
        if looks_er {
            return DiagramKind::Er;
        }
        return DiagramKind::Sequence;
    }

    if looks_er {
        DiagramKind::Er
    } else if looks_class {
        DiagramKind::Class
    } else if looks_state {
        DiagramKind::State
    } else if looks_component {
        DiagramKind::Component
    } else if looks_activity {
        DiagramKind::Activity
    } else {
        DiagramKind::Sequence
    }
}

/// Render a PlantUML diagram to a resvg-safe SVG string.
///
/// - `source`: PlantUML text (`@startuml`/`@enduml` or other supported family blocks).
/// - `theme`: colors/fonts supplied by the host (Zed passes its theme).
/// - `measure_width`: optional callback for accurate text width measurement.
pub fn render_to_svg(
    source: &str,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> Result<String, RenderError> {
    render_with_report(source, theme, measure_width).map(|r| r.svg)
}

/// Render PlantUML source and return SVG plus diagnostics/metadata.
///
/// Additive API for editor integrations (e.g. Zed). `render_to_svg` remains unchanged.
pub fn render_with_report(
    source: &str,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> Result<RenderReport, RenderError> {
    let kind = detect_kind(source);
    match kind {
        DiagramKind::Mindmap => Ok(RenderReport {
            svg: mindmap::render(source, theme, measure_width)?,
            diagram_kind: kind,
            warnings: Vec::new(),
            elements: Vec::new(),
            view_box: None,
        }),
        DiagramKind::Gantt => Ok(RenderReport {
            svg: gantt::render(source, theme, measure_width)?,
            diagram_kind: kind,
            warnings: Vec::new(),
            elements: Vec::new(),
            view_box: None,
        }),
        DiagramKind::Data => Ok(RenderReport {
            svg: data::render(source, theme, measure_width)?,
            diagram_kind: kind,
            warnings: Vec::new(),
            elements: Vec::new(),
            view_box: None,
        }),
        DiagramKind::Class => class::render_with_report(source, theme, measure_width),
        DiagramKind::State => state::render_with_report(source, theme, measure_width),
        DiagramKind::Component => component::render_with_report(source, theme, measure_width),
        DiagramKind::Activity => activity::render_with_report(source, theme, measure_width),
        DiagramKind::Er => er::render_with_report(source, theme, measure_width),
        DiagramKind::Sequence => sequence::render_with_report(source, theme, measure_width),
    }
}
