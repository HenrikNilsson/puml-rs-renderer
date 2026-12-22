//! State diagram parser and resvg-safe SVG renderer.

use std::fmt::Write as _;

use crate::layered::{
    Direction, HierarchyCluster, HierarchyEdge, LayoutConfig, LayoutNode, NodePos, layout_hierarchy,
};
use crate::svg::{
    clamp_finite, element_attrs, escape_xml, estimate_width, polyline_bounds, rect_bounds,
};
use crate::{DiagramTheme, MeasureWidthFn, RenderError, RenderWarning, RenderedElement, TextStyle};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemRef {
    State(usize),
    Cluster(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StateNode {
    id: String,
    label: String,
    is_endpoint: bool,
    source_line: Option<usize>,
    item: usize,
    container: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StateCluster {
    name: String,
    label: String,
    source_line: Option<usize>,
    parent: Option<usize>,
    item: usize,
    children: Vec<usize>,
    edges: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Transition {
    from: usize,
    to: usize,
    label: String,
    source_line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StateDiagram {
    title: Option<String>,
    states: Vec<StateNode>,
    transitions: Vec<Transition>,
    warnings: Vec<RenderWarning>,
    left_to_right: bool,
    items: Vec<ItemRef>,
    clusters: Vec<StateCluster>,
    root_children: Vec<usize>,
    root_edges: Vec<usize>,
}

#[derive(Clone, Copy)]
struct NewState<'a> {
    id: &'a str,
    label: Option<&'a str>,
    source_line: Option<usize>,
    container: Option<usize>,
}

impl<'a> NewState<'a> {
    fn new(
        id: &'a str,
        label: Option<&'a str>,
        source_line: Option<usize>,
        container: Option<usize>,
    ) -> Self {
        Self {
            id,
            label,
            source_line,
            container,
        }
    }
}

pub(crate) fn looks_like_state_diagram(source: &str) -> bool {
    for raw in source.lines() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with('\'')
            || line.starts_with("@startuml")
            || line.starts_with("@enduml")
            || line.starts_with("title ")
        {
            continue;
        }
        if line.starts_with("state ") || line.contains("[*]") {
            return true;
        }
    }
    false
}

struct StateRenderOutput {
    svg: String,
    elements: Vec<RenderedElement>,
    view_box: Option<crate::SvgRect>,
}

pub(crate) fn render_with_report(
    source: &str,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> Result<crate::RenderReport, RenderError> {
    let diagram = parse_state_diagram(source)?;
    let warnings = diagram.warnings.clone();
    let out = render_state_svg(&diagram, theme, measure_width);
    Ok(crate::RenderReport {
        svg: out.svg,
        diagram_kind: crate::DiagramKind::State,
        warnings,
        elements: out.elements,
        view_box: out.view_box,
    })
}

fn get_or_add_state(
    states: &mut Vec<StateNode>,
    items: &mut Vec<ItemRef>,
    id: &str,
    label: Option<&str>,
    source_line: Option<usize>,
    container: Option<usize>,
) -> usize {
    let id = id.trim().trim_matches('"');
    if let Some(idx) = states
        .iter()
        .position(|s| s.id == id && s.container == container)
    {
        if states[idx].source_line.is_none() {
            states[idx].source_line = source_line;
        }
        idx
    } else {
        let idx = states.len();
        let item = items.len();
        items.push(ItemRef::State(idx));
        states.push(StateNode {
            id: id.to_string(),
            label: label.unwrap_or(id).to_string(),
            is_endpoint: id == "[*]",
            source_line,
            item,
            container,
        });
        idx
    }
}

fn get_or_add_cluster(
    clusters: &mut Vec<StateCluster>,
    items: &mut Vec<ItemRef>,
    name: &str,
    label: &str,
    source_line: Option<usize>,
    parent: Option<usize>,
) -> usize {
    if let Some(idx) = clusters
        .iter()
        .position(|c| c.name == name && c.parent == parent)
    {
        return idx;
    }
    let idx = clusters.len();
    let item = items.len();
    items.push(ItemRef::Cluster(idx));
    clusters.push(StateCluster {
        name: name.to_string(),
        label: label.to_string(),
        source_line,
        parent,
        item,
        children: Vec::new(),
        edges: Vec::new(),
    });
    idx
}

fn register_child(
    clusters: &mut [StateCluster],
    root_children: &mut Vec<usize>,
    child: usize,
    parent: Option<usize>,
) {
    match parent.and_then(|idx| clusters.get_mut(idx)) {
        Some(cluster) => {
            if !cluster.children.contains(&child) {
                cluster.children.push(child);
            }
        }
        None => {
            if !root_children.contains(&child) {
                root_children.push(child);
            }
        }
    }
}

fn add_state(
    spec: NewState<'_>,
    states: &mut Vec<StateNode>,
    items: &mut Vec<ItemRef>,
    clusters: &mut [StateCluster],
    root_children: &mut Vec<usize>,
) -> usize {
    let idx = get_or_add_state(
        states,
        items,
        spec.id,
        spec.label,
        spec.source_line,
        spec.container,
    );
    let item = states[idx].item;
    register_child(clusters, root_children, item, spec.container);
    item
}

fn resolve_qualified_item(
    name: &str,
    states: &[StateNode],
    clusters: &[StateCluster],
) -> Option<usize> {
    let mut parts = name.split('.').map(str::trim).filter(|p| !p.is_empty());
    let first = parts.next()?;
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() {
        return None;
    }

    let mut scope = clusters
        .iter()
        .position(|c| c.name == first && c.parent.is_none())?;
    for segment in &rest[..rest.len().saturating_sub(1)] {
        scope = clusters
            .iter()
            .position(|c| c.name == *segment && c.parent == Some(scope))?;
    }
    let leaf = rest.last()?;
    if let Some(idx) = states
        .iter()
        .position(|s| s.id == *leaf && s.container == Some(scope))
    {
        return Some(states[idx].item);
    }
    if let Some(idx) = clusters
        .iter()
        .position(|c| c.name == *leaf && c.parent == Some(scope))
    {
        return Some(clusters[idx].item);
    }
    None
}

fn resolve_item(
    name: &str,
    container: Option<usize>,
    states: &[StateNode],
    clusters: &[StateCluster],
) -> Option<usize> {
    if let Some(item) = resolve_qualified_item(name, states, clusters) {
        return Some(item);
    }

    let mut scope = container;
    for _ in 0..=clusters.len() {
        if let Some(idx) = states
            .iter()
            .position(|s| s.id == name && s.container == scope)
        {
            return Some(states[idx].item);
        }
        if let Some(idx) = clusters
            .iter()
            .position(|c| c.name == name && c.parent == scope)
        {
            return Some(clusters[idx].item);
        }
        let cluster = scope?;
        scope = clusters.get(cluster).and_then(|c| c.parent);
    }
    None
}

fn qualified_container(name: &str, clusters: &[StateCluster]) -> Option<(String, Option<usize>)> {
    let mut parts = name.split('.').map(str::trim).filter(|p| !p.is_empty());
    let first = parts.next()?;
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() {
        return None;
    }
    let mut scope = clusters
        .iter()
        .position(|c| c.name == first && c.parent.is_none())?;
    for segment in &rest[..rest.len().saturating_sub(1)] {
        scope = clusters
            .iter()
            .position(|c| c.name == *segment && c.parent == Some(scope))?;
    }
    Some(((*rest.last()?).to_string(), Some(scope)))
}

fn item_chain(
    item: usize,
    states: &[StateNode],
    clusters: &[StateCluster],
    items: &[ItemRef],
) -> Vec<usize> {
    let mut current = match items.get(item) {
        Some(ItemRef::State(idx)) => states.get(*idx).and_then(|node| node.container),
        Some(ItemRef::Cluster(idx)) => Some(*idx),
        None => None,
    };
    let mut chain = Vec::new();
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

fn item_for_owner(item: usize, owner: Option<usize>, diagram: &StateDiagram) -> Option<usize> {
    match diagram.items.get(item)? {
        ItemRef::State(idx) => {
            let node = diagram.states.get(*idx)?;
            let mut current = node.container;
            for _ in 0..=diagram.clusters.len() {
                match current {
                    Some(cluster) => {
                        let parent = diagram.clusters.get(cluster)?.parent;
                        if Some(cluster) == owner {
                            return Some(node.item);
                        }
                        if parent == owner {
                            return diagram.clusters.get(cluster).map(|c| c.item);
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
        ItemRef::Cluster(idx) => {
            let cluster = diagram.clusters.get(*idx)?;
            if Some(*idx) == owner {
                return None;
            }
            if cluster.parent == owner {
                return Some(cluster.item);
            }
            None
        }
    }
}

fn parse_state_diagram(source: &str) -> Result<StateDiagram, RenderError> {
    let mut title: Option<String> = None;
    let mut states: Vec<StateNode> = Vec::new();
    let mut transitions: Vec<Transition> = Vec::new();
    let mut items: Vec<ItemRef> = Vec::new();
    let mut clusters: Vec<StateCluster> = Vec::new();
    let mut root_children: Vec<usize> = Vec::new();
    let mut root_edges: Vec<usize> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut warnings: Vec<RenderWarning> = Vec::new();
    let mut left_to_right = false;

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
                message: "state diagram style lines are ignored".to_string(),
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

        if let Some(rest) = line.strip_prefix("state ") {
            let rest = rest.trim();
            let opens_block = rest.ends_with('{');
            let trimmed = rest
                .strip_suffix('{')
                .unwrap_or(rest)
                .trim()
                .trim_end_matches(';')
                .trim();
            let (label, name) = match trimmed.split_once(" as ") {
                Some((label, name)) => (label.trim().trim_matches('"'), name.trim()),
                None => (trimmed.trim_matches('"'), trimmed),
            };
            let container = open.last().copied();
            let item = if opens_block {
                let cluster = get_or_add_cluster(
                    &mut clusters,
                    &mut items,
                    name,
                    label,
                    Some(line_no),
                    container,
                );
                let item = clusters[cluster].item;
                register_child(&mut clusters, &mut root_children, item, container);
                item
            } else {
                match resolve_item(name, container, &states, &clusters) {
                    Some(item) => item,
                    None => add_state(
                        NewState::new(name, Some(label), Some(line_no), container),
                        &mut states,
                        &mut items,
                        &mut clusters,
                        &mut root_children,
                    ),
                }
            };
            if opens_block {
                let cluster = clusters
                    .iter()
                    .position(|c| c.item == item)
                    .unwrap_or_else(|| clusters.len().saturating_sub(1));
                open.push(cluster);
            }
            continue;
        }

        if let Some((lhs, rhs_label)) = line.split_once("-->") {
            let lhs = lhs.trim();
            let (rhs, label) = match rhs_label.split_once(':') {
                Some((r, l)) => (r.trim(), l.trim().to_string()),
                None => (rhs_label.trim(), String::new()),
            };
            let container = open.last().copied();
            let from = match resolve_item(lhs, container, &states, &clusters) {
                Some(item) => item,
                None => {
                    let (leaf, owner) = qualified_container(lhs, &clusters)
                        .unwrap_or_else(|| (lhs.to_string(), container));
                    add_state(
                        NewState::new(&leaf, None, Some(line_no), owner),
                        &mut states,
                        &mut items,
                        &mut clusters,
                        &mut root_children,
                    )
                }
            };
            let to = match resolve_item(rhs, container, &states, &clusters) {
                Some(item) => item,
                None => {
                    let (leaf, owner) = qualified_container(rhs, &clusters)
                        .unwrap_or_else(|| (rhs.to_string(), container));
                    add_state(
                        NewState::new(&leaf, None, Some(line_no), owner),
                        &mut states,
                        &mut items,
                        &mut clusters,
                        &mut root_children,
                    )
                }
            };
            let transition = transitions.len();
            transitions.push(Transition {
                from,
                to,
                label,
                source_line: Some(line_no),
            });
            let from_chain = item_chain(from, &states, &clusters, &items);
            let to_chain = item_chain(to, &states, &clusters, &items);
            match deepest_common_cluster(&from_chain, &to_chain) {
                Some(cluster) if cluster < clusters.len() => {
                    clusters[cluster].edges.push(transition);
                }
                _ => root_edges.push(transition),
            }
        } else {
            return Err(RenderError::Unsupported(line.to_string()));
        }
    }

    if states.is_empty() && clusters.is_empty() {
        return Err(RenderError::Empty);
    }

    Ok(StateDiagram {
        title,
        states,
        transitions,
        warnings,
        left_to_right,
        items,
        clusters,
        root_children,
        root_edges,
    })
}

fn compact_items(items: &[ItemRef]) -> (Vec<usize>, Vec<usize>) {
    let state_count = items
        .iter()
        .filter(|item| matches!(item, ItemRef::State(_)))
        .count();
    let mut compact = vec![0_usize; items.len()];
    let mut state_compact = Vec::with_capacity(state_count);
    let mut state_slot = 0;
    let mut cluster_slot = 0;
    for (item_id, item) in items.iter().enumerate() {
        match item {
            ItemRef::State(_) => {
                compact[item_id] = state_slot;
                state_compact.push(state_slot);
                state_slot += 1;
            }
            ItemRef::Cluster(_) => {
                compact[item_id] = state_count + cluster_slot;
                cluster_slot += 1;
            }
        }
    }
    (compact, state_compact)
}

fn hierarchy_edge(
    index: usize,
    owner: Option<usize>,
    diagram: &StateDiagram,
    compact: &[usize],
    label_sizes: &[Option<(f64, f64)>],
) -> Option<HierarchyEdge> {
    let tr = diagram.transitions.get(index)?;
    let from = item_for_owner(tr.from, owner, diagram)?;
    let to = item_for_owner(tr.to, owner, diagram)?;
    Some(HierarchyEdge {
        index,
        from: *compact.get(from)?,
        to: *compact.get(to)?,
        label: label_sizes.get(index).copied().flatten(),
    })
}

fn render_state_svg(
    diagram: &StateDiagram,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn<'_>>,
) -> StateRenderOutput {
    let padding = 24.0;
    let gap_x = 64.0;
    let box_h = 38.0;
    let endpoint_size = 24.0;
    let title_h = if diagram.title.is_some() { 32.0 } else { 0.0 };
    let cluster_title_h = 28.0;
    let cluster_padding = 12.0;

    let bold_style = TextStyle {
        font_family: &theme.font_family,
        font_size: theme.font_size,
        font_weight: "600",
    };
    let label_style = TextStyle {
        font_family: &theme.font_family,
        font_size: (theme.font_size - 2.0).max(1.0),
        font_weight: "normal",
    };

    let widths: Vec<f64> = diagram
        .states
        .iter()
        .map(|state| {
            if state.is_endpoint {
                endpoint_size
            } else {
                estimate_width(&state.label, &bold_style, measure_width).max(60.0) + 28.0
            }
        })
        .collect();
    let heights: Vec<f64> = diagram
        .states
        .iter()
        .map(|state| {
            if state.is_endpoint {
                endpoint_size
            } else {
                box_h
            }
        })
        .collect();

    let label_sizes: Vec<Option<(f64, f64)>> = diagram
        .transitions
        .iter()
        .map(|tr| {
            if tr.label.is_empty() {
                None
            } else {
                Some((
                    estimate_width(&tr.label, &label_style, measure_width) + 12.0,
                    label_style.font_size as f64 + 8.0,
                ))
            }
        })
        .collect();

    let (compact, state_compact) = compact_items(&diagram.items);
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
            diagram.transitions.get(index)?;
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
                    diagram.transitions.get(index)?;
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
        diagram.transitions.len(),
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
    let mut elements = Vec::new();
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{total_w:.1}" height="{total_h:.1}" viewBox="0 0 {total_w:.1} {total_h:.1}" preserveAspectRatio="xMinYMin meet">"#,
    );
    let _ = writeln!(
        svg,
        r#"  <rect width="{total_w:.1}" height="{total_h:.1}" fill="{bg}" rx="6"/>"#,
        bg = escape_xml(&theme.background),
    );
    let _ = writeln!(
        svg,
        r#"  <defs><marker id="puml-state-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M 0 0 L 10 5 L 0 10 z" fill="{accent}"/></marker></defs>"#,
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

    // Composite states are drawn first so nested states sit on top of them.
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
        let composite_id = format!("composite-{}", i + 1);
        let attrs = element_attrs(&composite_id, "state", spec.source_line);
        let _ = writeln!(
            svg,
            r#"  <rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="10" fill="{surface}" stroke="{border}" stroke-width="1.5"{attrs}/>"#,
            surface = escape_xml(&theme.surface),
            border = escape_xml(&theme.border),
        );
        elements.push(RenderedElement {
            id: composite_id,
            kind: "state".to_string(),
            source_line: spec.source_line,
            label: Some(spec.label.clone()),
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
            label = escape_xml(&spec.label),
        );
    }

    for (i, (tr, route)) in diagram
        .transitions
        .iter()
        .zip(result.edges.iter())
        .enumerate()
    {
        // For cross-cluster edges, adjust endpoints to point at actual states.
        let adjusted = {
            let from_state_idx = match diagram.items.get(tr.from) {
                Some(ItemRef::State(idx)) => Some(*idx),
                _ => None,
            };
            let to_state_idx = match diagram.items.get(tr.to) {
                Some(ItemRef::State(idx)) => Some(*idx),
                _ => None,
            };
            let is_cross = match (from_state_idx, to_state_idx) {
                (Some(a), Some(b)) => {
                    diagram.states.get(a).map(|s| s.container)
                        != diagram.states.get(b).map(|s| s.container)
                }
                _ => false,
            };
            if is_cross {
                let src_compact = state_compact.get(tr.from).copied().unwrap_or(0);
                let tgt_compact = state_compact.get(tr.to).copied().unwrap_or(0);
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
                    widths.get(tr.from).copied().unwrap_or(100.0),
                    heights.get(tr.from).copied().unwrap_or(50.0),
                    tgt_pos.x,
                    tgt_pos.y,
                    widths.get(tr.to).copied().unwrap_or(100.0),
                    heights.get(tr.to).copied().unwrap_or(50.0),
                )
            } else {
                route.clone()
            }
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
        let tr_id = format!("transition-{}", i + 1);
        let attrs = element_attrs(&tr_id, "transition", tr.source_line);
        let _ = writeln!(
            svg,
            r#"  <polyline points="{point_string}" fill="none" stroke="{accent}" stroke-width="1.5" marker-end="url(#puml-state-arrow)"{attrs}/>"#,
            accent = escape_xml(&theme.accent),
        );
        elements.push(RenderedElement {
            id: tr_id,
            kind: "transition".to_string(),
            source_line: tr.source_line,
            label: if tr.label.is_empty() {
                None
            } else {
                Some(tr.label.clone())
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
                label = escape_xml(&tr.label),
            );
        }
    }

    for (i, state) in diagram.states.iter().enumerate() {
        let compact_id = state_compact.get(i).copied().unwrap_or(0);
        let pos = result.nodes.get(compact_id).copied().unwrap_or(NodePos {
            x: padding,
            y: title_h + padding,
        });
        let x = clamp_finite(pos.x, 0.0, 0.0, total_w);
        let y = clamp_finite(pos.y, 0.0, 0.0, total_h);
        let w = widths.get(i).copied().unwrap_or(endpoint_size);
        let h = heights.get(i).copied().unwrap_or(box_h);
        let state_id = format!("state-{}", i + 1);
        let attrs = element_attrs(&state_id, "state", state.source_line);

        if state.is_endpoint {
            let cx = clamp_finite(x + w / 2.0, 0.0, 0.0, total_w);
            let cy = clamp_finite(y + h / 2.0, 0.0, 0.0, total_h);
            let r = (w.min(h) / 2.0).max(1.0);
            let _ = writeln!(
                svg,
                r#"  <circle cx="{cx:.1}" cy="{cy:.1}" r="{r:.1}" fill="{text}"{attrs}/>"#,
                text = escape_xml(&theme.text),
            );
            elements.push(RenderedElement {
                id: state_id,
                kind: "state".to_string(),
                source_line: state.source_line,
                label: Some(state.label.clone()),
                bounds: Some(rect_bounds(cx - r, cy - r, r * 2.0, r * 2.0)),
            });
            continue;
        }

        let _ = writeln!(
            svg,
            r#"  <rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="10" fill="{surface}" stroke="{border}" stroke-width="1.5"{attrs}/>"#,
            surface = escape_xml(&theme.surface),
            border = escape_xml(&theme.border),
        );
        elements.push(RenderedElement {
            id: state_id,
            kind: "state".to_string(),
            source_line: state.source_line,
            label: Some(state.label.clone()),
            bounds: Some(rect_bounds(x, y, w, h)),
        });
        let _ = writeln!(
            svg,
            r#"  <text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" font-weight="600" fill="{text}">{label}</text>"#,
            x + w / 2.0,
            y + h / 2.0 + 4.5,
            fs = theme.font_size,
            text = escape_xml(&theme.text),
            label = escape_xml(&state.label),
        );
    }

    svg.push_str("</svg>\n");
    StateRenderOutput {
        svg,
        elements,
        view_box: Some(rect_bounds(0.0, 0.0, total_w, total_h)),
    }
}
