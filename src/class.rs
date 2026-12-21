//! Class diagram parser and resvg-safe SVG renderer.

use std::fmt::Write as _;

use crate::layered::{self, Direction, LayoutConfig, LayoutEdge, LayoutNode};
use crate::svg::{
    clamp_finite, element_attrs, escape_xml, estimate_width, polyline_bounds, rect_bounds,
};
use crate::{DiagramTheme, MeasureWidthFn, RenderError, RenderWarning, TextStyle};

#[derive(Debug, Clone, PartialEq, Eq)]
enum ClassKind {
    Class,
    Interface,
    Enum,
    Abstract,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClassNode {
    name: String,
    kind: ClassKind,
    fields: Vec<String>,
    methods: Vec<String>,
    source_line: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelationKind {
    Extends,
    Composition,
    Aggregation,
    Association,
    Dependency,
    Realization,
}

impl RelationKind {
    fn is_dashed(self) -> bool {
        matches!(self, Self::Dependency | Self::Realization)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndMarker {
    None,
    HollowTriangle,
    FilledDiamond,
    HollowDiamond,
    OpenArrow,
}

impl EndMarker {
    fn marker_id(self) -> &'static str {
        match self {
            Self::None => "",
            Self::HollowTriangle => "puml-class-triangle",
            Self::FilledDiamond => "puml-class-diamond-filled",
            Self::HollowDiamond => "puml-class-diamond-open",
            Self::OpenArrow => "puml-class-arrow-open",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Relation {
    from: usize,
    to: usize,
    label: String,
    kind: RelationKind,
    marker_start: EndMarker,
    marker_end: EndMarker,
    source_line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClassDiagram {
    title: Option<String>,
    classes: Vec<ClassNode>,
    relations: Vec<Relation>,
    left_to_right: bool,
}

pub(crate) fn looks_like_class_diagram(source: &str) -> bool {
    let mut has_type_decl = false;
    let mut has_relation = false;

    for raw in source.lines() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with('\'')
            || line.starts_with("@startuml")
            || line.starts_with("@enduml")
            || line.starts_with("title ")
            || line.starts_with("skinparam ")
            || line.starts_with("hide ")
            || line.starts_with("package ")
            || line.starts_with("namespace ")
        {
            continue;
        }

        if line.starts_with("class ")
            || line.starts_with("interface ")
            || line.starts_with("enum ")
            || line.starts_with("abstract class ")
        {
            has_type_decl = true;
        }

        let looks_like_er_cardinality = line.contains("||")
            || line.contains("}o")
            || line.contains("o{")
            || line.contains("}|")
            || line.contains("|{")
            || line.contains("}o")
            || line.contains("{o");
        if !looks_like_er_cardinality
            && (line.contains("<|--")
                || line.contains("--|>")
                || line.contains("*--")
                || line.contains("o--")
                || line.contains("..|>")
                || line.contains("<|..")
                || line.contains("--o")
                || line.contains("--*"))
        {
            // Heuristic: class-specific relation operators (not plain `-->` arrows).
            has_relation = true;
        }
    }

    has_type_decl || has_relation
}

pub(crate) fn render_with_report(
    source: &str,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> Result<crate::RenderReport, RenderError> {
    let (diagram, warnings) = parse_class_diagram(source)?;
    let out = render_class_svg(&diagram, theme, measure_width);
    Ok(crate::RenderReport {
        svg: out.svg,
        diagram_kind: crate::DiagramKind::Class,
        warnings,
        elements: out.elements,
        view_box: out.view_box,
    })
}

struct ClassRenderOutput {
    svg: String,
    elements: Vec<crate::RenderedElement>,
    view_box: Option<crate::SvgRect>,
}

fn get_or_add_class(
    classes: &mut Vec<ClassNode>,
    name: &str,
    kind: ClassKind,
    source_line: Option<usize>,
) -> usize {
    let name = name.trim().trim_matches('"');
    if let Some(idx) = classes.iter().position(|c| c.name == name) {
        if classes[idx].source_line.is_none() {
            classes[idx].source_line = source_line;
        }
        idx
    } else {
        let idx = classes.len();
        classes.push(ClassNode {
            name: name.to_string(),
            kind,
            fields: Vec::new(),
            methods: Vec::new(),
            source_line,
        });
        idx
    }
}

fn parse_class_diagram(source: &str) -> Result<(ClassDiagram, Vec<RenderWarning>), RenderError> {
    let mut title: Option<String> = None;
    let mut classes: Vec<ClassNode> = Vec::new();
    let mut relations: Vec<Relation> = Vec::new();
    let mut current: Option<usize> = None;
    let mut left_to_right = false;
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
        if line.starts_with("skinparam ")
            || line.starts_with("hide ")
            || line.starts_with("package ")
            || line.starts_with("namespace ")
        {
            warnings.push(RenderWarning {
                message: "class diagram grouping/style lines are ignored".to_string(),
                source_line: Some(line_no),
            });
            continue;
        }

        if let Some(idx) = current {
            if line == "}" {
                current = None;
            } else if line.contains('(') {
                classes[idx].methods.push(line.to_string());
            } else {
                classes[idx].fields.push(line.to_string());
            }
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

        if let Some((kind, rest)) = parse_class_header(line) {
            let opens_block = rest.ends_with('{');
            let name = rest.trim_end_matches('{').trim();
            let idx = get_or_add_class(&mut classes, name, kind, Some(line_no));
            if opens_block {
                current = Some(idx);
            }
            continue;
        }

        if let Some((lhs, rhs_label, kind, marker_start, marker_end)) = split_relation(line) {
            let (rhs, label) = match rhs_label.split_once(':') {
                Some((r, l)) => (r.trim(), l.trim().to_string()),
                None => (rhs_label.trim(), String::new()),
            };
            let from = get_or_add_class(&mut classes, lhs, ClassKind::Class, Some(line_no));
            let to = get_or_add_class(&mut classes, rhs, ClassKind::Class, Some(line_no));
            relations.push(Relation {
                from,
                to,
                label,
                kind,
                marker_start,
                marker_end,
                source_line: Some(line_no),
            });
        } else {
            return Err(RenderError::Unsupported(line.to_string()));
        }
    }

    if classes.is_empty() {
        return Err(RenderError::Empty);
    }

    Ok((
        ClassDiagram {
            title,
            classes,
            relations,
            left_to_right,
        },
        warnings,
    ))
}

fn parse_class_header(line: &str) -> Option<(ClassKind, &str)> {
    if let Some(rest) = line.strip_prefix("abstract class ") {
        Some((ClassKind::Abstract, rest.trim()))
    } else if let Some(rest) = line.strip_prefix("class ") {
        Some((ClassKind::Class, rest.trim()))
    } else if let Some(rest) = line.strip_prefix("interface ") {
        Some((ClassKind::Interface, rest.trim()))
    } else if let Some(rest) = line.strip_prefix("enum ") {
        Some((ClassKind::Enum, rest.trim()))
    } else {
        None
    }
}

fn split_relation(line: &str) -> Option<(&str, &str, RelationKind, EndMarker, EndMarker)> {
    use EndMarker as M;
    use RelationKind as K;

    // Longest operators first so `--|>` is not mistaken for `--`.
    for (op, kind, start, end) in [
        ("<|..", K::Realization, M::HollowTriangle, M::None),
        ("<|--", K::Extends, M::HollowTriangle, M::None),
        ("..|>", K::Realization, M::None, M::HollowTriangle),
        ("--|>", K::Extends, M::None, M::HollowTriangle),
        ("*--", K::Composition, M::FilledDiamond, M::None),
        ("--*", K::Composition, M::None, M::FilledDiamond),
        ("o--", K::Aggregation, M::HollowDiamond, M::None),
        ("--o", K::Aggregation, M::None, M::HollowDiamond),
        ("-->", K::Association, M::None, M::OpenArrow),
        ("..>", K::Dependency, M::None, M::OpenArrow),
        ("--", K::Association, M::None, M::None),
    ] {
        if let Some((lhs, rhs)) = line.split_once(op) {
            return Some((lhs.trim(), rhs.trim(), kind, start, end));
        }
    }
    None
}

fn header_label(cls: &ClassNode) -> String {
    match cls.kind {
        ClassKind::Class => cls.name.clone(),
        ClassKind::Interface => format!("«interface» {}", cls.name),
        ClassKind::Enum => format!("«enum» {}", cls.name),
        ClassKind::Abstract => format!("«abstract» {}", cls.name),
    }
}

fn render_class_svg(
    diagram: &ClassDiagram,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> ClassRenderOutput {
    let padding = 24.0;
    let gap_x = 48.0;
    let line_h = 20.0;
    let header_h = 30.0;
    let pad_x = 14.0;
    let title_h = if diagram.title.is_some() { 32.0 } else { 0.0 };

    let bold_style = TextStyle {
        font_family: &theme.font_family,
        font_size: theme.font_size,
        font_weight: "600",
    };
    let normal_style = TextStyle {
        font_family: &theme.font_family,
        font_size: theme.font_size - 1.5,
        font_weight: "normal",
    };
    let label_style = TextStyle {
        font_family: &theme.font_family,
        font_size: (theme.font_size - 2.0).max(1.0),
        font_weight: "normal",
    };

    let mut header_labels = Vec::with_capacity(diagram.classes.len());
    let mut widths = Vec::with_capacity(diagram.classes.len());
    let mut heights = Vec::with_capacity(diagram.classes.len());

    for cls in &diagram.classes {
        let header = header_label(cls);
        let mut max_w = estimate_width(&header, &bold_style, measure_width).max(100.0);
        for field in &cls.fields {
            max_w = max_w.max(estimate_width(field, &normal_style, measure_width));
        }
        for method in &cls.methods {
            max_w = max_w.max(estimate_width(method, &normal_style, measure_width));
        }
        header_labels.push(header);
        widths.push(max_w + pad_x * 2.0);
        let body_h = (cls.fields.len() + cls.methods.len()) as f64 * line_h + 12.0;
        heights.push(header_h + body_h.max(16.0));
    }

    let label_sizes: Vec<Option<(f64, f64)>> = diagram
        .relations
        .iter()
        .map(|rel| {
            if rel.label.is_empty() {
                None
            } else {
                Some((
                    estimate_width(&rel.label, &label_style, measure_width) + 12.0,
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
        .relations
        .iter()
        .zip(label_sizes.iter())
        .map(|(rel, label)| LayoutEdge {
            from: rel.from,
            to: rel.to,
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
    let mut elements: Vec<crate::RenderedElement> = Vec::new();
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
    let _ = writeln!(svg, "  <defs>");
    for (id, path, fill, stroke) in [
        (
            "puml-class-arrow-open",
            "M 0 0 L 10 5 L 0 10",
            "none",
            theme.accent.as_str(),
        ),
        (
            "puml-class-triangle",
            "M 0 0 L 10 5 L 0 10 z",
            theme.background.as_str(),
            theme.accent.as_str(),
        ),
        (
            "puml-class-diamond-filled",
            "M 0 5 L 5 0 L 10 5 L 5 10 z",
            theme.accent.as_str(),
            theme.accent.as_str(),
        ),
        (
            "puml-class-diamond-open",
            "M 0 5 L 5 0 L 10 5 L 5 10 z",
            theme.background.as_str(),
            theme.accent.as_str(),
        ),
    ] {
        let _ = writeln!(
            svg,
            r#"    <marker id="{id}" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="{path}" fill="{fill}" stroke="{stroke}" stroke-width="1.3"/></marker>"#,
            fill = escape_xml(fill),
            stroke = escape_xml(stroke),
        );
    }
    let _ = writeln!(svg, "  </defs>");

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

    for (i, (rel, route)) in diagram
        .relations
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
        let dash = if rel.kind.is_dashed() {
            r#" stroke-dasharray="5 4""#
        } else {
            ""
        };
        let start_marker = marker_attr("start", rel.marker_start);
        let end_marker = marker_attr("end", rel.marker_end);
        let rel_id = format!("relation-{}", i + 1);
        let attrs = element_attrs(&rel_id, "relation", rel.source_line);
        let _ = writeln!(
            svg,
            r#"  <polyline points="{point_string}" fill="none" stroke="{accent}" stroke-width="1.4"{dash}{start_marker}{end_marker}{attrs}/>"#,
            accent = escape_xml(&theme.accent),
        );
        elements.push(crate::RenderedElement {
            id: rel_id,
            kind: "relation".to_string(),
            source_line: rel.source_line,
            label: if rel.label.is_empty() {
                None
            } else {
                Some(rel.label.clone())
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
                label = escape_xml(&rel.label),
            );
        }
    }

    for (i, (cls, pos)) in diagram.classes.iter().zip(result.nodes.iter()).enumerate() {
        let x = clamp_finite(pos.x, 0.0, 0.0, total_w);
        let y = clamp_finite(pos.y + title_h, 0.0, 0.0, total_h);
        let w = widths.get(i).copied().unwrap_or(128.0);
        let h = heights.get(i).copied().unwrap_or(header_h + 16.0);
        let cls_id = format!("class-{}", i + 1);
        let attrs = element_attrs(&cls_id, "class", cls.source_line);
        let _ = writeln!(
            svg,
            r#"  <rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="4" fill="{surface}" stroke="{border}" stroke-width="1.5"{attrs}/>"#,
            surface = escape_xml(&theme.surface),
            border = escape_xml(&theme.border),
        );
        elements.push(crate::RenderedElement {
            id: cls_id,
            kind: "class".to_string(),
            source_line: cls.source_line,
            label: Some(cls.name.clone()),
            bounds: Some(rect_bounds(x, y, w, h)),
        });

        let header_y = clamp_finite(y + header_h, 0.0, 0.0, total_h);
        let right = clamp_finite(x + w, 0.0, 0.0, total_w);
        let _ = writeln!(
            svg,
            r#"  <line x1="{x:.1}" y1="{header_y:.1}" x2="{right:.1}" y2="{header_y:.1}" stroke="{border}" stroke-width="1.1"/>"#,
            border = escape_xml(&theme.border),
        );
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" font-weight="600" fill="{text}">{label}</text>"#,
            x + w / 2.0,
            y + header_h / 2.0 + 4.5,
            fs = theme.font_size,
            text = escape_xml(&theme.text),
            label = escape_xml(
                header_labels
                    .get(i)
                    .map(String::as_str)
                    .unwrap_or(&cls.name)
            ),
        );

        let mut line_y = y + header_h + 16.0;
        for field in &cls.fields {
            let text_y = clamp_finite(line_y, 0.0, 0.0, total_h);
            let _ = writeln!(
                svg,
                r#"  <text x="{:.1}" y="{text_y:.1}" font-size="{fs:.1}" fill="{text}">{label}</text>"#,
                x + pad_x,
                fs = normal_style.font_size,
                text = escape_xml(&theme.text),
                label = escape_xml(field),
            );
            line_y = clamp_finite(line_y + line_h, 0.0, 0.0, total_h);
        }
        if !cls.fields.is_empty() && !cls.methods.is_empty() {
            let sep_y = clamp_finite(line_y - line_h * 0.65, 0.0, 0.0, total_h);
            let _ = writeln!(
                svg,
                r#"  <line x1="{x:.1}" y1="{sep_y:.1}" x2="{right:.1}" y2="{sep_y:.1}" stroke="{border}" stroke-width="0.9"/>"#,
                border = escape_xml(&theme.border),
            );
        }
        for method in &cls.methods {
            let text_y = clamp_finite(line_y, 0.0, 0.0, total_h);
            let _ = writeln!(
                svg,
                r#"  <text x="{:.1}" y="{text_y:.1}" font-size="{fs:.1}" fill="{text}">{label}</text>"#,
                x + pad_x,
                fs = normal_style.font_size,
                text = escape_xml(&theme.text),
                label = escape_xml(method),
            );
            line_y = clamp_finite(line_y + line_h, 0.0, 0.0, total_h);
        }
    }

    svg.push_str("</svg>\n");
    ClassRenderOutput {
        svg,
        elements,
        view_box: Some(rect_bounds(0.0, 0.0, total_w, total_h)),
    }
}

fn marker_attr(side: &str, marker: EndMarker) -> String {
    let id = marker.marker_id();
    if id.is_empty() {
        String::new()
    } else {
        format!(" marker-{side}=\"url(#{id})\"")
    }
}
