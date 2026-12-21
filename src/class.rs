//! Class diagram parser and resvg-safe SVG renderer.

use std::fmt::Write as _;

use crate::svg::{
    clip_line_to_rect, element_attrs, escape_xml, estimate_width, line_bounds, rect_bounds,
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct Relation {
    from: usize,
    to: usize,
    label: String,
    dashed: bool,
    source_line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClassDiagram {
    title: Option<String>,
    classes: Vec<ClassNode>,
    relations: Vec<Relation>,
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

        if let Some((lhs, rhs_label, dashed)) = split_relation(line) {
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
                dashed,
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

fn split_relation(line: &str) -> Option<(&str, &str, bool)> {
    for (op, dashed) in [
        ("<|..", true),
        ("..|>", true),
        ("<|--", false),
        ("--|>", false),
        ("*--", false),
        ("o--", false),
        ("-->", false),
        ("..>", true),
        ("--", false),
    ] {
        if let Some((lhs, rhs)) = line.split_once(op) {
            return Some((lhs.trim(), rhs.trim(), dashed));
        }
    }
    None
}

fn render_class_svg(
    diagram: &ClassDiagram,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> ClassRenderOutput {
    let padding = 24.0;
    let gap_x = 48.0;
    let gap_y = 40.0;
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

    // Simple deterministic grid layout
    let cols = ((diagram.classes.len() as f64).sqrt().ceil() as usize).max(1);
    let mut widths = Vec::with_capacity(diagram.classes.len());
    let mut heights = Vec::with_capacity(diagram.classes.len());

    for cls in &diagram.classes {
        let mut max_w = estimate_width(&cls.name, &bold_style, measure_width).max(100.0);
        for field in &cls.fields {
            max_w = max_w.max(estimate_width(field, &normal_style, measure_width));
        }
        for method in &cls.methods {
            max_w = max_w.max(estimate_width(method, &normal_style, measure_width));
        }
        widths.push(max_w + pad_x * 2.0);
        let body_h = (cls.fields.len() + cls.methods.len()) as f64 * line_h + 12.0;
        heights.push(header_h + body_h.max(16.0));
    }

    let mut positions = Vec::with_capacity(diagram.classes.len());
    let mut cur_x = padding;
    let mut cur_y = padding + title_h;
    let mut row_max_h = 0.0_f64;
    let mut total_w = 0.0_f64;

    for (i, (&w, &h)) in widths.iter().zip(heights.iter()).enumerate() {
        if i > 0 && i % cols == 0 {
            total_w = total_w.max(cur_x - gap_x + padding);
            cur_x = padding;
            cur_y += row_max_h + gap_y;
            row_max_h = 0.0;
        }
        positions.push((cur_x, cur_y));
        cur_x += w + gap_x;
        row_max_h = row_max_h.max(h);
    }
    total_w = total_w.max(cur_x - gap_x + padding).max(220.0);
    let total_h = cur_y + row_max_h + padding;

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
    let _ = writeln!(
        svg,
        r#"  <defs><marker id="puml-rel" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M 0 0 L 10 5 L 0 10 z" fill="{accent}"/></marker></defs>"#,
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

    // Relations clipped to box borders so arrowheads remain visible
    for rel in &diagram.relations {
        let (x1, y1) = positions[rel.from];
        let (x2, y2) = positions[rel.to];
        let cx1 = x1 + widths[rel.from] / 2.0;
        let cy1 = y1 + heights[rel.from] / 2.0;
        let cx2 = x2 + widths[rel.to] / 2.0;
        let cy2 = y2 + heights[rel.to] / 2.0;
        let (sx, sy) = clip_line_to_rect(cx1, cy1, widths[rel.from], heights[rel.from], cx2, cy2);
        let (ex, ey) = clip_line_to_rect(cx2, cy2, widths[rel.to], heights[rel.to], cx1, cy1);
        let dash = if rel.dashed {
            r#" stroke-dasharray="5 4""#
        } else {
            ""
        };
        let rel_id = format!(
            "relation-{}",
            elements.iter().filter(|e| e.kind == "relation").count() + 1
        );
        let attrs = element_attrs(&rel_id, "relation", rel.source_line);
        let _ = writeln!(
            svg,
            r#"  <line x1="{sx:.1}" y1="{sy:.1}" x2="{ex:.1}" y2="{ey:.1}" stroke="{accent}" stroke-width="1.4"{dash} marker-end="url(#puml-rel)"{attrs}/>"#,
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
            bounds: Some(line_bounds(sx, sy, ex, ey, 6.0)),
        });
        if !rel.label.is_empty() {
            let mx = (sx + ex) / 2.0;
            let my = (sy + ey) / 2.0 - 4.0;
            let _ = writeln!(
                svg,
                r#"  <text x="{mx:.1}" y="{my:.1}" text-anchor="middle" font-size="{fs:.1}" fill="{text}">{label}</text>"#,
                fs = theme.font_size - 2.0,
                text = escape_xml(&theme.text),
                label = escape_xml(&rel.label),
            );
        }
    }

    // Class boxes
    for (i, (((cls, &(x, y)), &w), &h)) in diagram
        .classes
        .iter()
        .zip(positions.iter())
        .zip(widths.iter())
        .zip(heights.iter())
        .enumerate()
    {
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
        let _ = writeln!(
            svg,
            r#"  <line x1="{x:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="{border}" stroke-width="1.1"/>"#,
            y + header_h,
            x + w,
            y + header_h,
            border = escape_xml(&theme.border),
        );
        let header_label = match cls.kind {
            ClassKind::Class => cls.name.clone(),
            ClassKind::Interface => format!("«interface» {}", cls.name),
            ClassKind::Enum => format!("«enum» {}", cls.name),
            ClassKind::Abstract => format!("«abstract» {}", cls.name),
        };
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" font-weight="600" fill="{text}">{label}</text>"#,
            x + w / 2.0,
            y + header_h / 2.0 + 4.5,
            fs = theme.font_size,
            text = escape_xml(&theme.text),
            label = escape_xml(&header_label),
        );

        let mut line_y = y + header_h + 16.0;
        for field in &cls.fields {
            let _ = writeln!(
                svg,
                r#"  <text x="{:.1}" y="{line_y:.1}" font-size="{fs:.1}" fill="{text}">{label}</text>"#,
                x + pad_x,
                fs = theme.font_size - 1.5,
                text = escape_xml(&theme.text),
                label = escape_xml(field),
            );
            line_y += line_h;
        }
        if !cls.fields.is_empty() && !cls.methods.is_empty() {
            let sep_y = line_y - line_h * 0.65;
            let _ = writeln!(
                svg,
                r#"  <line x1="{x:.1}" y1="{sep_y:.1}" x2="{:.1}" y2="{sep_y:.1}" stroke="{border}" stroke-width="0.9"/>"#,
                x + w,
                border = escape_xml(&theme.border),
            );
        }
        for method in &cls.methods {
            let _ = writeln!(
                svg,
                r#"  <text x="{:.1}" y="{line_y:.1}" font-size="{fs:.1}" fill="{text}">{label}</text>"#,
                x + pad_x,
                fs = theme.font_size - 1.5,
                text = escape_xml(&theme.text),
                label = escape_xml(method),
            );
            line_y += line_h;
        }
    }

    svg.push_str("</svg>\n");
    ClassRenderOutput {
        svg,
        elements,
        view_box: Some(rect_bounds(0.0, 0.0, total_w, total_h)),
    }
}
