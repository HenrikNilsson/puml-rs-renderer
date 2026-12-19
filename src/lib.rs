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
pub type MeasureWidthFn = dyn Fn(&str, &TextStyle<'_>) -> f64;

/// Render a PlantUML diagram to a resvg-safe SVG string.
///
/// Pass a `measure_width` callback to integrate with a host text system such as
/// GPUI's `SvgRenderer`. When omitted, a deterministic fallback estimate is used.
pub fn render_to_svg(
    source: &str,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn>,
) -> Result<String, RenderError> {
    if mindmap::looks_like_mindmap_or_wbs(source) {
        mindmap::render(source, theme, measure_width)
    } else if gantt::looks_like_gantt(source) {
        gantt::render(source, theme, measure_width)
    } else if data::looks_like_data_diagram(source) {
        data::render(source, theme, measure_width)
    } else if er::looks_like_er_diagram(source) {
        er::render(source, theme, measure_width)
    } else if class::looks_like_class_diagram(source) {
        class::render(source, theme, measure_width)
    } else if state::looks_like_state_diagram(source) {
        state::render(source, theme, measure_width)
    } else if component::looks_like_component_or_usecase(source) {
        component::render(source, theme, measure_width)
    } else if activity::looks_like_activity_diagram(source) {
        activity::render(source, theme, measure_width)
    } else {
        sequence::render(source, theme, measure_width)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_basic_sequence_diagram() {
        let src = r#"
@startuml
Alice -> Bob: Hello
Bob --> Alice: Hi there
@enduml
"#;
        let svg = render_to_svg(src, &DiagramTheme::default(), None).unwrap();
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("Alice"));
        assert!(svg.contains("Bob"));
        assert!(svg.contains("Hello"));
        assert!(svg.contains("Hi there"));
        assert!(svg.contains("stroke-dasharray=\"6 4\""));
    }

    #[test]
    fn empty_input_returns_error() {
        let err = render_to_svg("@startuml\n@enduml", &DiagramTheme::default(), None).unwrap_err();
        assert!(matches!(err, RenderError::Empty));
    }

    #[test]
    fn uses_custom_width_callback() {
        let src = "Alice -> Bob: Ping";
        let cb = |_text: &str, _style: &TextStyle<'_>| 120.0;
        let svg = render_to_svg(src, &DiagramTheme::default(), Some(&cb)).unwrap();
        assert!(svg.contains("<svg "));
    }

    #[test]
    fn supports_title_aliases_reverse_and_self_messages() {
        let src = r#"
@startuml
title Auth Flow
actor "End User" as U
database "User DB" as DB
U -> DB: lookup
DB -> DB: validate
U <-- DB: ok
@enduml
"#;
        let svg = render_to_svg(src, &DiagramTheme::default(), None).unwrap();
        assert!(svg.contains("Auth Flow"));
        assert!(svg.contains("End User"));
        assert!(svg.contains("User DB"));
        assert!(svg.contains("validate"));
        assert!(svg.contains("<path d=\"M "));
        assert!(svg.contains("stroke-dasharray=\"6 4\""));
    }

    #[test]
    fn supports_notes_and_alt_frames() {
        let src = r#"
@startuml
Client -> Server: login
alt valid credentials
  Server --> Client: 200 OK
  note right of Server: issued token
else invalid
  Server --> Client: 401
end
@enduml
"#;
        let svg = render_to_svg(src, &DiagramTheme::default(), None).unwrap();
        assert!(svg.contains("alt"));
        assert!(svg.contains("[valid credentials]"));
        assert!(svg.contains("[invalid]"));
        assert!(svg.contains("issued token"));
    }

    #[test]
    fn renders_class_diagram() {
        let src = r#"
@startuml
title Domain Model
interface Repository {
  +save(entity)
}
class User {
  +id: u64
  +name: String
  +rename(new_name)
}
User ..|> Repository: implements
@enduml
"#;
        let svg = render_to_svg(src, &DiagramTheme::default(), None).unwrap();
        assert!(svg.contains("Domain Model"));
        assert!(svg.contains("«interface» Repository"));
        assert!(svg.contains("+id: u64"));
        assert!(svg.contains("+rename(new_name)"));
        assert!(svg.contains("implements"));
    }

    #[test]
    fn renders_state_diagram() {
        let src = r#"
@startuml
title Job Lifecycle
[*] --> Queued
state "In Progress" as Running
Queued --> Running: pick up
Running --> [*]: done
@enduml
"#;
        let svg = render_to_svg(src, &DiagramTheme::default(), None).unwrap();
        assert!(svg.contains("Job Lifecycle"));
        assert!(svg.contains("Queued"));
        assert!(svg.contains("In Progress"));
        assert!(svg.contains("pick up"));
        assert!(svg.contains("<circle "));
    }

    #[test]
    fn renders_activity_diagram() {
        let src = r#"
@startuml
title Build Pipeline
start
:Compile code;
if (Tests pass?) then (yes)
  :Publish artifact;
else (no)
  :Notify team;
endif
stop
@enduml
"#;
        let svg = render_to_svg(src, &DiagramTheme::default(), None).unwrap();
        assert!(svg.contains("Build Pipeline"));
        assert!(svg.contains("Compile code"));
        assert!(svg.contains("Tests pass?"));
        assert!(svg.contains("<polygon points="));
    }

    #[test]
    fn renders_mindmap() {
        let src = "@startmindmap\n* Root\n** Branch A\n*** Leaf 1\n@endmindmap";
        let svg = render_to_svg(src, &DiagramTheme::default(), None).unwrap();
        assert!(svg.contains("Root"));
        assert!(svg.contains("Branch A"));
        assert!(svg.contains("Leaf 1"));
    }

    #[test]
    fn renders_er_diagram() {
        let src = "@startuml\nentity User {\n  id\n}\nentity Order {\n  total\n}\nUser ||--o{ Order: places\n@enduml";
        let svg = render_to_svg(src, &DiagramTheme::default(), None).unwrap();
        assert!(svg.contains("User"));
        assert!(svg.contains("Order"));
        assert!(svg.contains("places"));
    }

    #[test]
    fn renders_gantt_chart() {
        let src = "@startgantt\ntitle Release\n[Design] lasts 3 days\n[Build] starts at [Design]'s end\n[Build] lasts 5 days\n@endgantt";
        let svg = render_to_svg(src, &DiagramTheme::default(), None).unwrap();
        assert!(svg.contains("Release"));
        assert!(svg.contains("Design"));
        assert!(svg.contains("Build"));
    }

    #[test]
    fn renders_json_diagram() {
        let src = "@startjson\n{\n  \"name\": \"puml\"\n}\n@endjson";
        let svg = render_to_svg(src, &DiagramTheme::default(), None).unwrap();
        assert!(svg.contains("JSON"));
        assert!(svg.contains("puml"));
    }

    #[test]
    fn renders_component_diagram() {
        let src = "@startuml\ncomponent API\ncomponent Worker\nAPI --> Worker: enqueue\n@enduml";
        let svg = render_to_svg(src, &DiagramTheme::default(), None).unwrap();
        assert!(svg.contains("API"));
        assert!(svg.contains("Worker"));
        assert!(svg.contains("enqueue"));
    }

    #[test]
    fn handles_unicode_and_xml_escaping() {
        let src = "@startuml\n顧客 -> サーバー: <hello & \"world\">\n@enduml";
        let svg = render_to_svg(src, &DiagramTheme::default(), None).unwrap();
        assert!(svg.contains("顧客"));
        assert!(svg.contains("サーバー"));
        assert!(svg.contains("&lt;hello &amp; &quot;world&quot;&gt;"));
    }

    #[test]
    fn nested_frames_do_not_panic() {
        let src = "@startuml\nloop outer\n  alt inner\n    A -> B: ping\n  else\n    B --> A: pong\n  end\nend\n@enduml";
        let svg = render_to_svg(src, &DiagramTheme::default(), None).unwrap();
        assert!(svg.contains("loop"));
        assert!(svg.contains("alt"));
    }

    #[test]
    fn unsupported_line_returns_error() {
        let err = render_to_svg(
            "@startuml\nthis is not valid puml\n@enduml",
            &DiagramTheme::default(),
            None,
        )
        .unwrap_err();
        assert!(matches!(err, RenderError::Unsupported(_)));
    }
}
