//! Class diagram parser and resvg-safe SVG renderer.

use std::fmt::Write as _;

use crate::layered::{
    Direction, HierarchyCluster, HierarchyEdge, LayoutConfig, LayoutNode, NodePos, layout_hierarchy,
};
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
    item: usize,
    container: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemRef {
    Class(usize),
    Cluster(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClassCluster {
    title: String,
    source_line: Option<usize>,
    parent: Option<usize>,
    item: usize,
    children: Vec<usize>,
    edges: Vec<usize>,
}

#[derive(Debug, Clone, Copy)]
enum OpenBlock {
    Class(usize),
    Cluster(usize),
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
    items: Vec<ItemRef>,
    clusters: Vec<ClassCluster>,
    root_children: Vec<usize>,
    root_edges: Vec<usize>,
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
                || line.contains("--*")
                || (line.contains("--") && !line.contains("-->")))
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
    items: &mut Vec<ItemRef>,
    name: &str,
    kind: ClassKind,
    source_line: Option<usize>,
    container: Option<usize>,
) -> usize {
    let name = name.trim().trim_matches('"');
    if let Some(idx) = classes.iter().position(|c| c.name == name) {
        if classes[idx].source_line.is_none() {
            classes[idx].source_line = source_line;
        }
        idx
    } else {
        let idx = classes.len();
        let item = items.len();
        items.push(ItemRef::Class(idx));
        classes.push(ClassNode {
            name: name.to_string(),
            kind,
            fields: Vec::new(),
            methods: Vec::new(),
            source_line,
            item,
            container,
        });
        idx
    }
}

fn get_or_add_cluster(
    clusters: &mut Vec<ClassCluster>,
    items: &mut Vec<ItemRef>,
    title: &str,
    source_line: Option<usize>,
    parent: Option<usize>,
) -> usize {
    if let Some(idx) = clusters
        .iter()
        .position(|c| c.title == title && c.parent == parent)
    {
        return idx;
    }
    let idx = clusters.len();
    let item = items.len();
    items.push(ItemRef::Cluster(idx));
    clusters.push(ClassCluster {
        title: title.to_string(),
        source_line,
        parent,
        item,
        children: Vec::new(),
        edges: Vec::new(),
    });
    idx
}

fn open_cluster(open: &[OpenBlock]) -> Option<usize> {
    open.iter().rev().find_map(|block| match block {
        OpenBlock::Cluster(cluster) => Some(*cluster),
        OpenBlock::Class(_) => None,
    })
}

fn open_class(open: &[OpenBlock]) -> Option<usize> {
    match open.last() {
        Some(OpenBlock::Class(class)) => Some(*class),
        _ => None,
    }
}

fn register_child(
    clusters: &mut [ClassCluster],
    root_children: &mut Vec<usize>,
    child: usize,
    parent: Option<usize>,
) {
    let children = match parent.and_then(|idx| clusters.get_mut(idx)) {
        Some(cluster) => &mut cluster.children,
        None => root_children,
    };
    if !children.contains(&child) {
        children.push(child);
    }
}

fn parse_class_diagram(source: &str) -> Result<(ClassDiagram, Vec<RenderWarning>), RenderError> {
    let mut title: Option<String> = None;
    let mut classes: Vec<ClassNode> = Vec::new();
    let mut relations: Vec<Relation> = Vec::new();
    let mut items: Vec<ItemRef> = Vec::new();
    let mut clusters: Vec<ClassCluster> = Vec::new();
    let mut root_children: Vec<usize> = Vec::new();
    let mut root_edges: Vec<usize> = Vec::new();
    let mut open: Vec<OpenBlock> = Vec::new();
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
        if line.starts_with("skinparam ") || line.starts_with("hide ") {
            warnings.push(RenderWarning {
                message: "class diagram grouping/style lines are ignored".to_string(),
                source_line: Some(line_no),
            });
            continue;
        }

        if line == "}" {
            if open.pop().is_none() {
                return Err(RenderError::Unsupported(format!(
                    "unexpected closing brace on line {line_no}"
                )));
            }
            continue;
        }
        if let Some(idx) = open_class(&open) {
            if line.contains('(') {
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

        if let Some(rest) = line
            .strip_prefix("package ")
            .or_else(|| line.strip_prefix("namespace "))
        {
            let rest = rest.trim();
            let opens_block = rest.ends_with('{');
            let name = rest
                .strip_suffix('{')
                .unwrap_or(rest)
                .trim()
                .trim_matches('"');
            let parent = open_cluster(&open);
            let cluster =
                get_or_add_cluster(&mut clusters, &mut items, name, Some(line_no), parent);
            let item = clusters[cluster].item;
            register_child(&mut clusters, &mut root_children, item, parent);
            if opens_block {
                open.push(OpenBlock::Cluster(cluster));
            }
            continue;
        }

        if let Some((kind, rest)) = parse_class_header(line) {
            let rest = rest.trim();
            let opens_block = rest.ends_with('{');
            let name = rest.strip_suffix('{').unwrap_or(rest).trim();
            let parent = open_cluster(&open);
            let idx = get_or_add_class(&mut classes, &mut items, name, kind, Some(line_no), parent);
            let item = classes[idx].item;
            register_child(&mut clusters, &mut root_children, item, parent);
            if opens_block {
                open.push(OpenBlock::Class(idx));
            }
            continue;
        }

        if let Some((lhs, rhs_label, kind, marker_start, marker_end)) = split_relation(line) {
            let (rhs, label) = match rhs_label.split_once(':') {
                Some((r, l)) => (r.trim(), l.trim().to_string()),
                None => (rhs_label.trim(), String::new()),
            };
            let parent = open_cluster(&open);
            let from = get_or_add_class(
                &mut classes,
                &mut items,
                lhs,
                ClassKind::Class,
                Some(line_no),
                parent,
            );
            let to = get_or_add_class(
                &mut classes,
                &mut items,
                rhs,
                ClassKind::Class,
                Some(line_no),
                parent,
            );
            // Relation endpoints are nodes too. Register implicit classes in
            // the hierarchy so they participate in layout even without an
            // explicit `class` declaration.
            let from_item = classes[from].item;
            let to_item = classes[to].item;
            register_child(
                &mut clusters,
                &mut root_children,
                from_item,
                classes[from].container,
            );
            register_child(
                &mut clusters,
                &mut root_children,
                to_item,
                classes[to].container,
            );
            let relation = relations.len();
            relations.push(Relation {
                from,
                to,
                label,
                kind,
                marker_start,
                marker_end,
                source_line: Some(line_no),
            });
            let from_chain = class_chain(from, &classes, &clusters);
            let to_chain = class_chain(to, &classes, &clusters);
            match deepest_common_cluster(&from_chain, &to_chain) {
                Some(cluster) => clusters[cluster].edges.push(relation),
                None => root_edges.push(relation),
            }
        } else {
            return Err(RenderError::Unsupported(line.to_string()));
        }
    }

    if let Some(block) = open.last() {
        let description = match block {
            OpenBlock::Class(index) => format!("class '{}'", classes[*index].name),
            OpenBlock::Cluster(index) => format!("package '{}'", clusters[*index].title),
        };
        return Err(RenderError::Unsupported(format!(
            "unclosed {description} block"
        )));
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
            items,
            clusters,
            root_children,
            root_edges,
        },
        warnings,
    ))
}

fn class_chain(class: usize, classes: &[ClassNode], clusters: &[ClassCluster]) -> Vec<usize> {
    let mut chain = Vec::new();
    let mut current = classes.get(class).and_then(|node| node.container);
    while let Some(cluster) = current {
        if chain.len() > clusters.len() || chain.contains(&cluster) {
            break;
        }
        chain.push(cluster);
        current = clusters.get(cluster).and_then(|node| node.parent);
    }
    chain.reverse();
    chain
}

fn deepest_common_cluster(left: &[usize], right: &[usize]) -> Option<usize> {
    left.iter()
        .zip(right.iter())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| *a)
        .last()
}

fn item_for_owner(
    class: usize,
    owner: Option<usize>,
    classes: &[ClassNode],
    clusters: &[ClassCluster],
) -> Option<usize> {
    let node = classes.get(class)?;
    let mut current = node.container;
    for _ in 0..=clusters.len() {
        match current {
            Some(cluster) => {
                let parent = clusters.get(cluster)?.parent;
                // A class directly in this level is drawn as itself. A class in
                // a nested package is represented by the child package that
                // contains it, so cross-boundary edges attach to that box.
                if Some(cluster) == owner {
                    return Some(node.item);
                }
                if parent == owner {
                    return clusters.get(cluster).map(|cluster| cluster.item);
                }
                current = parent;
            }
            None => {
                return if owner.is_none() {
                    Some(node.item)
                } else {
                    None
                };
            }
        }
    }
    None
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

fn compact_items(items: &[ItemRef]) -> (Vec<usize>, Vec<usize>) {
    let class_count = items
        .iter()
        .filter(|item| matches!(item, ItemRef::Class(_)))
        .count();
    let mut compact = vec![0_usize; items.len()];
    let mut class_compact = Vec::with_capacity(class_count);
    let mut class_slot = 0;
    let mut cluster_slot = 0;
    for (item_id, item) in items.iter().enumerate() {
        match item {
            ItemRef::Class(_) => {
                compact[item_id] = class_slot;
                class_compact.push(class_slot);
                class_slot += 1;
            }
            ItemRef::Cluster(_) => {
                compact[item_id] = class_count + cluster_slot;
                cluster_slot += 1;
            }
        }
    }
    (compact, class_compact)
}

fn hierarchy_edge(
    index: usize,
    owner: Option<usize>,
    diagram: &ClassDiagram,
    compact: &[usize],
    label_sizes: &[Option<(f64, f64)>],
) -> Option<HierarchyEdge> {
    let rel = diagram.relations.get(index)?;
    let from_item = item_for_owner(rel.from, owner, &diagram.classes, &diagram.clusters)?;
    let to_item = item_for_owner(rel.to, owner, &diagram.classes, &diagram.clusters)?;
    Some(HierarchyEdge {
        index,
        from: *compact.get(from_item)?,
        to: *compact.get(to_item)?,
        label: label_sizes.get(index).copied().flatten(),
    })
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
    let cluster_title_h = 28.0;
    let cluster_padding = 12.0;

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

    let (compact, class_compact) = compact_items(&diagram.items);
    let map_item = |item: usize| compact.get(item).copied().unwrap_or(0);
    let layout_nodes: Vec<LayoutNode> = widths
        .iter()
        .zip(heights.iter())
        .map(|(&width, &height)| LayoutNode { width, height })
        .collect();
    let root_children: Vec<usize> = diagram
        .root_children
        .iter()
        .map(|&item| map_item(item))
        .collect();
    let root_edges: Vec<HierarchyEdge> = diagram
        .root_edges
        .iter()
        .filter_map(|&index| {
            diagram.relations.get(index)?;
            hierarchy_edge(index, None, diagram, &compact, &label_sizes)
        })
        .collect();
    let hierarchy_clusters: Vec<HierarchyCluster> = diagram
        .clusters
        .iter()
        .enumerate()
        .map(|(cluster, spec)| HierarchyCluster {
            children: spec.children.iter().map(|&item| map_item(item)).collect(),
            edges: spec
                .edges
                .iter()
                .filter_map(|&index| {
                    diagram.relations.get(index)?;
                    hierarchy_edge(index, Some(cluster), diagram, &compact, &label_sizes)
                })
                .collect(),
            title_height: cluster_title_h,
            padding: cluster_padding,
        })
        .collect();

    let result = layout_hierarchy(
        &layout_nodes,
        &hierarchy_clusters,
        &root_children,
        &root_edges,
        diagram.relations.len(),
        (0.0, title_h),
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
    let total_h = clamp_finite(result.height, 1.0, 1.0, f64::MAX);

    let mut svg = String::new();
    let mut elements: Vec<crate::RenderedElement> = Vec::new();
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{total_w:.1}" height="{total_h:.1}" viewBox="0 0 {total_w:.1} {total_h:.1}" preserveAspectRatio="xMinYMin meet">"#,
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

    for (i, (spec, place)) in diagram
        .clusters
        .iter()
        .zip(result.clusters.iter())
        .enumerate()
    {
        let x = clamp_finite(place.x, 0.0, 0.0, total_w);
        let y = clamp_finite(place.y, 0.0, 0.0, total_h);
        let w = clamp_finite(place.width, 1.0, 1.0, total_w);
        let h = clamp_finite(place.height, 1.0, 1.0, total_h);
        let cluster_id = format!("package-{}", i + 1);
        let attrs = element_attrs(&cluster_id, "package", spec.source_line);
        let _ = writeln!(
            svg,
            r#"  <rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="6" fill="{surface}" stroke="{border}" stroke-width="1.2"{attrs}/>"#,
            surface = escape_xml(&theme.surface),
            border = escape_xml(&theme.border),
        );
        elements.push(crate::RenderedElement {
            id: cluster_id,
            kind: "package".to_string(),
            source_line: spec.source_line,
            label: Some(spec.title.clone()),
            bounds: Some(rect_bounds(x, y, w, h)),
        });
        let divider_y = clamp_finite(y + cluster_title_h, 0.0, 0.0, total_h);
        let right = clamp_finite(x + w, 0.0, 0.0, total_w);
        let _ = writeln!(
            svg,
            r#"  <line x1="{x:.1}" y1="{divider_y:.1}" x2="{right:.1}" y2="{divider_y:.1}" stroke="{border}" stroke-width="1"/>"#,
            border = escape_xml(&theme.border),
        );
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" font-weight="600" fill="{text}">{label}</text>"#,
            x + w / 2.0,
            y + cluster_title_h / 2.0 + 4.5,
            fs = theme.font_size,
            text = escape_xml(&theme.text),
            label = escape_xml(&spec.title),
        );
    }

    for (i, rel) in diagram.relations.iter().enumerate() {
        let Some(route) = result.edges.get(i) else {
            continue;
        };
        // For cross-cluster edges, adjust endpoints to point at actual nodes.
        let adjusted = if diagram.classes[rel.from].container != diagram.classes[rel.to].container {
            let src_compact = class_compact.get(rel.from).copied().unwrap_or(0);
            let tgt_compact = class_compact.get(rel.to).copied().unwrap_or(0);
            let src_pos = result
                .nodes
                .get(src_compact)
                .copied()
                .unwrap_or(NodePos { x: 0.0, y: 0.0 });
            let tgt_pos = result
                .nodes
                .get(tgt_compact)
                .copied()
                .unwrap_or(NodePos { x: 0.0, y: 0.0 });
            crate::layered::adjust_edge_endpoints(
                route,
                src_pos.x,
                src_pos.y,
                widths.get(rel.from).copied().unwrap_or(100.0),
                heights.get(rel.from).copied().unwrap_or(50.0),
                tgt_pos.x,
                tgt_pos.y,
                widths.get(rel.to).copied().unwrap_or(100.0),
                heights.get(rel.to).copied().unwrap_or(50.0),
            )
        } else {
            route.clone()
        };
        let points: Vec<(f64, f64)> = adjusted
            .points
            .iter()
            .map(|&(x, y)| {
                (
                    clamp_finite(x, 0.0, 0.0, total_w),
                    clamp_finite(y, 0.0, 0.0, total_h),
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
            let cy = clamp_finite(cy, 0.0, 0.0, total_h);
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

    for (i, cls) in diagram.classes.iter().enumerate() {
        let compact_id = class_compact.get(i).copied().unwrap_or(0);
        let pos = result.nodes.get(compact_id).copied().unwrap_or(NodePos {
            x: padding,
            y: title_h + padding,
        });
        let x = clamp_finite(pos.x, 0.0, 0.0, total_w);
        let y = clamp_finite(pos.y, 0.0, 0.0, total_h);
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
