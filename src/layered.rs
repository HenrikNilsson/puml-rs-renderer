//! Dependency-free Sugiyama-style layered graph layout.
//!
//! The public API deliberately keeps output vectors in the same order as the
//! inputs so renderers can map a layout result back to parsed items for
//! click-to-source metadata. Layout is deterministic: all iterations have fixed
//! counts and every tie-break falls back to declaration order.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::svg::clamp_finite;

const MAX_SIZE: f64 = 1_000_000.0;
const MAX_COORD: f64 = 1_000_000_000.0;
const SELF_LOOP_EXTRA_WIDTH: f64 = 30.0;
const PARALLEL_OFFSET: f64 = 8.0;
const DUMMY_GAP: f64 = 10.0;
const ALIGNMENT_PASSES: usize = 4;
const MAX_HIERARCHY_DEPTH: usize = 32;

/// Direction the layers flow in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Direction {
    TopToBottom,
    LeftToRight,
}

/// Input node: only its size matters to the layout.
#[derive(Clone, Copy, Debug)]
pub struct LayoutNode {
    pub width: f64,
    pub height: f64,
}

/// Input edge. Indexes refer to the `nodes` slice.
#[derive(Clone, Copy, Debug)]
pub struct LayoutEdge {
    pub from: usize,
    pub to: usize,
    /// Measured (width, height) of the edge label, if any.
    pub label: Option<(f64, f64)>,
}

#[derive(Clone, Copy, Debug)]
pub struct LayoutConfig {
    pub direction: Direction,
    /// Minimum space between neighbouring nodes in the same layer.
    pub node_gap: f64,
    /// Space between consecutive layers.
    pub layer_gap: f64,
    /// Empty margin around the whole drawing.
    pub margin: f64,
    /// Number of up/down crossing-reduction sweeps (default 8).
    pub sweeps: usize,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self {
            direction: Direction::TopToBottom,
            node_gap: 40.0,
            layer_gap: 60.0,
            margin: 20.0,
            sweeps: 8,
        }
    }
}

/// Output position of one node. (x, y) is the TOP-LEFT corner.
#[derive(Clone, Copy, Debug)]
pub struct NodePos {
    pub x: f64,
    pub y: f64,
}

/// Output route of one edge, in the same order as the input edges.
#[derive(Clone, Debug)]
pub struct EdgeRoute {
    /// Polyline from the source node boundary to the target node boundary.
    /// Always at least 2 points. Already in from -> to order, even if the
    /// edge was reversed internally.
    pub points: Vec<(f64, f64)>,
    /// Center point where the label should be drawn, if the edge has a label.
    pub label_center: Option<(f64, f64)>,
}

#[derive(Clone, Debug)]
pub struct LayoutResult {
    /// Same length and order as the input `nodes`.
    pub nodes: Vec<NodePos>,
    /// Same length and order as the input `edges`.
    pub edges: Vec<EdgeRoute>,
    /// Total size of the drawing including margins.
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug)]
struct Config {
    node_gap: f64,
    layer_gap: f64,
    margin: f64,
    sweeps: usize,
}

#[derive(Clone, Copy, Debug)]
struct Cell {
    width: f64,
    height: f64,
    layer: usize,
    is_dummy: bool,
}

#[derive(Clone, Copy, Debug)]
struct ChainEdge {
    from: usize,
    to: usize,
}

/// Computes a layered layout. Pure, deterministic, and panic-free for all
/// inputs, including empty graphs, self-loops, duplicate edges and cycles.
pub fn layout(nodes: &[LayoutNode], edges: &[LayoutEdge], cfg: &LayoutConfig) -> LayoutResult {
    let config = Config {
        node_gap: clamp_finite(cfg.node_gap, 40.0, 0.0, MAX_SIZE),
        layer_gap: clamp_finite(cfg.layer_gap, 60.0, 0.0, MAX_SIZE),
        margin: clamp_finite(cfg.margin, 20.0, 0.0, MAX_SIZE),
        sweeps: cfg.sweeps.min(64),
    };

    if nodes.is_empty() {
        return LayoutResult {
            nodes: Vec::new(),
            edges: edges.iter().map(|_| empty_route()).collect(),
            width: (config.margin * 2.0).max(1.0),
            height: (config.margin * 2.0).max(1.0),
        };
    }

    match cfg.direction {
        Direction::TopToBottom => layout_tb(nodes, edges, &config),
        Direction::LeftToRight => {
            let swapped: Vec<LayoutNode> = nodes
                .iter()
                .map(|n| LayoutNode {
                    width: n.height,
                    height: n.width,
                })
                .collect();
            let mut result = layout_tb(&swapped, edges, &config);
            mirror_result(&mut result);
            result
        }
    }
}

fn layout_tb(nodes: &[LayoutNode], edges: &[LayoutEdge], cfg: &Config) -> LayoutResult {
    let node_count = nodes.len();
    let edge_count = edges.len();

    let base_widths: Vec<f64> = nodes
        .iter()
        .map(|n| clamp_finite(n.width, 1.0, 1.0, MAX_SIZE))
        .collect();
    let base_heights: Vec<f64> = nodes
        .iter()
        .map(|n| clamp_finite(n.height, 1.0, 1.0, MAX_SIZE))
        .collect();

    let mut cells: Vec<Cell> = base_widths
        .iter()
        .zip(base_heights.iter())
        .map(|(&width, &height)| Cell {
            width,
            height,
            layer: 0,
            is_dummy: false,
        })
        .collect();

    let mut valid = vec![false; edge_count];
    let mut self_loop = vec![false; edge_count];
    for (ix, edge) in edges.iter().enumerate() {
        if edge.from < node_count && edge.to < node_count {
            valid[ix] = true;
            self_loop[ix] = edge.from == edge.to;
            if self_loop[ix] {
                cells[edge.from].width = clamp_finite(
                    cells[edge.from].width + SELF_LOOP_EXTRA_WIDTH,
                    cells[edge.from].width,
                    1.0,
                    MAX_SIZE,
                );
            }
        }
    }

    let parallel_offsets = parallel_offsets(edges, &valid);
    let mut reversed = vec![false; edge_count];
    remove_cycles(node_count, edges, &valid, &self_loop, &mut reversed);

    let assigned = assign_layers(node_count, edges, &valid, &self_loop, &reversed);
    for (ix, &layer) in assigned.iter().enumerate() {
        cells[ix].layer = layer.saturating_mul(2);
    }

    let mut draw_widths = base_widths.clone();
    let mut draw_heights = base_heights.clone();
    let mut dummy_lists = vec![Vec::new(); edge_count];
    let mut label_dummies = vec![None; edge_count];
    let mut chain_edges = Vec::new();

    for (ix, edge) in edges.iter().enumerate() {
        if !valid[ix] || self_loop[ix] {
            continue;
        }
        let from = if reversed[ix] { edge.to } else { edge.from };
        let to = if reversed[ix] { edge.from } else { edge.to };
        let from_layer = cells[from].layer;
        let to_layer = cells[to].layer;
        let mut prev = from;
        if to_layer > from_layer + 1 {
            let span = to_layer - from_layer;
            for layer in (from_layer + 1)..to_layer {
                let label_size = edge.label.and_then(|(w, h)| {
                    (layer == from_layer + span / 2).then_some((
                        clamp_finite(w, 1.0, 1.0, MAX_SIZE),
                        clamp_finite(h, 1.0, 1.0, MAX_SIZE),
                    ))
                });
                let (w, h) = label_size.unwrap_or((0.0, 0.0));
                let dummy = cells.len();
                cells.push(Cell {
                    width: w,
                    height: h,
                    layer,
                    is_dummy: true,
                });
                draw_widths.push(w);
                draw_heights.push(h);
                dummy_lists[ix].push(dummy);
                if label_size.is_some() {
                    label_dummies[ix] = Some(dummy);
                }
                chain_edges.push(ChainEdge {
                    from: prev,
                    to: dummy,
                });
                prev = dummy;
            }
        }
        chain_edges.push(ChainEdge { from: prev, to });
    }

    let total_cells = cells.len();
    let mut up = vec![Vec::new(); total_cells];
    let mut down = vec![Vec::new(); total_cells];
    for chain in &chain_edges {
        if chain.from < total_cells
            && chain.to < total_cells
            && cells[chain.from].layer.saturating_add(1) == cells[chain.to].layer
        {
            down[chain.from].push(chain.to);
            up[chain.to].push(chain.from);
        }
    }

    let max_layer = cells.iter().map(|cell| cell.layer).max().unwrap_or(0);
    let mut orders = vec![Vec::new(); max_layer + 1];
    for (id, cell) in cells.iter().enumerate() {
        if cell.layer <= max_layer {
            orders[cell.layer].push(id);
        }
    }
    let orders = minimize_crossings(orders, total_cells, &up, &down, &chain_edges, &cells, cfg);

    let coords = assign_coordinates(&cells, &orders, &up, &down, cfg, node_count, &draw_widths);

    let mut nodes_out = Vec::with_capacity(node_count);
    for ix in 0..node_count {
        let width = draw_widths.get(ix).copied().unwrap_or(1.0);
        nodes_out.push(NodePos {
            x: clamp_finite(
                coords.center_x[ix] - width / 2.0,
                0.0,
                -MAX_COORD,
                MAX_COORD,
            ),
            y: clamp_finite(coords.y_top[ix], 0.0, -MAX_COORD, MAX_COORD),
        });
    }

    let mut edges_out = Vec::with_capacity(edge_count);
    for (ix, edge) in edges.iter().enumerate() {
        if !valid[ix] {
            edges_out.push(empty_route());
            continue;
        }
        let ctx = RouteContext {
            cells: &cells,
            draw_widths: &draw_widths,
            draw_heights: &draw_heights,
            coords: &coords,
        };
        edges_out.push(build_route(
            edge,
            self_loop[ix],
            reversed[ix],
            &dummy_lists[ix],
            label_dummies[ix],
            parallel_offsets[ix],
            &ctx,
        ));
    }

    LayoutResult {
        nodes: nodes_out,
        edges: edges_out,
        width: clamp_finite(coords.width, 1.0, 1.0, MAX_COORD),
        height: clamp_finite(coords.height, 1.0, 1.0, MAX_COORD),
    }
}

fn empty_route() -> EdgeRoute {
    EdgeRoute {
        points: vec![(0.0, 0.0), (0.0, 0.0)],
        label_center: None,
    }
}

fn parallel_offsets(edges: &[LayoutEdge], valid: &[bool]) -> Vec<f64> {
    let mut groups: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    for (ix, edge) in edges.iter().enumerate() {
        if valid[ix] {
            groups.entry((edge.from, edge.to)).or_default().push(ix);
        }
    }
    let mut offsets = vec![0.0; edges.len()];
    for members in groups.values() {
        let middle = (members.len() - 1) as f64 / 2.0;
        for (rank, &edge_ix) in members.iter().enumerate() {
            offsets[edge_ix] = (rank as f64 - middle) * PARALLEL_OFFSET;
        }
    }
    offsets
}

/// Iterative DFS. An edge to a node on the current DFS stack is marked as
/// reversed so the remaining steps operate on a DAG.
fn remove_cycles(
    node_count: usize,
    edges: &[LayoutEdge],
    valid: &[bool],
    self_loop: &[bool],
    reversed: &mut [bool],
) {
    let mut adjacency = vec![Vec::new(); node_count];
    for (ix, edge) in edges.iter().enumerate() {
        if valid[ix] && !self_loop[ix] {
            adjacency[edge.from].push(ix);
        }
    }

    let mut colour = vec![0_u8; node_count];
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for start in 0..node_count {
        if colour[start] != 0 {
            continue;
        }
        colour[start] = 1;
        stack.push((start, 0));
        while let Some(frame) = stack.last_mut() {
            let node = frame.0;
            if frame.1 < adjacency[node].len() {
                let edge_ix = adjacency[node][frame.1];
                frame.1 += 1;
                let target = edges[edge_ix].to;
                if target < node_count {
                    match colour[target] {
                        1 => reversed[edge_ix] = true,
                        0 => {
                            colour[target] = 1;
                            stack.push((target, 0));
                        }
                        _ => {}
                    }
                }
            } else {
                colour[node] = 2;
                stack.pop();
            }
        }
    }
}

fn assign_layers(
    node_count: usize,
    edges: &[LayoutEdge],
    valid: &[bool],
    self_loop: &[bool],
    reversed: &[bool],
) -> Vec<usize> {
    let mut adjacency = vec![Vec::new(); node_count];
    let mut in_degree = vec![0_usize; node_count];
    for (ix, edge) in edges.iter().enumerate() {
        if !valid[ix] || self_loop[ix] {
            continue;
        }
        let (from, to) = if reversed[ix] {
            (edge.to, edge.from)
        } else {
            (edge.from, edge.to)
        };
        adjacency[from].push(to);
        in_degree[to] = in_degree[to].saturating_add(1);
    }

    let mut ready = BTreeSet::new();
    for (node, &degree) in in_degree.iter().enumerate() {
        if degree == 0 {
            ready.insert(node);
        }
    }

    let mut layer = vec![0_usize; node_count];
    while let Some(&node) = ready.iter().next() {
        ready.remove(&node);
        for &next in &adjacency[node] {
            layer[next] = layer[next].max(layer[node].saturating_add(1));
            if in_degree[next] > 0 {
                in_degree[next] -= 1;
                if in_degree[next] == 0 {
                    ready.insert(next);
                }
            }
        }
    }
    layer
}

fn minimize_crossings(
    mut orders: Vec<Vec<usize>>,
    node_count: usize,
    up: &[Vec<usize>],
    down: &[Vec<usize>],
    chain_edges: &[ChainEdge],
    cells: &[Cell],
    cfg: &Config,
) -> Vec<Vec<usize>> {
    let mut best = orders.clone();
    let mut best_crossings = count_crossings(&orders, node_count, chain_edges, cells);

    for _ in 0..cfg.sweeps {
        for layer in 1..orders.len() {
            reorder_layer(
                &mut orders[layer],
                up,
                node_count,
                &cells[layer.saturating_sub(1)..layer],
            );
        }
        for layer in (0..orders.len().saturating_sub(1)).rev() {
            reorder_layer(
                &mut orders[layer],
                down,
                node_count,
                &cells[layer + 1..layer + 2],
            );
        }
        let crossings = count_crossings(&orders, node_count, chain_edges, cells);
        if crossings < best_crossings {
            best = orders.clone();
            best_crossings = crossings;
        }
    }
    best
}

/// `neighbour_layers` is only used for its length; neighbours themselves come
/// from `up`/`down` so the caller controls which side is used.
fn reorder_layer(
    order: &mut Vec<usize>,
    neighbours: &[Vec<usize>],
    node_count: usize,
    _neighbour_layer: &[Cell],
) {
    if order.len() < 2 {
        return;
    }
    let mut positions = vec![usize::MAX; node_count];
    for (index, &id) in order.iter().enumerate() {
        if id < node_count {
            positions[id] = index;
        }
    }

    let mut keyed = Vec::with_capacity(order.len());
    for (index, &id) in order.iter().enumerate() {
        let mut sum = 0.0_f64;
        let mut count = 0_usize;
        if let Some(list) = neighbours.get(id) {
            for &neighbour in list {
                if neighbour < node_count && positions[neighbour] != usize::MAX {
                    sum += positions[neighbour] as f64;
                    count += 1;
                }
            }
        }
        let barycenter = if count == 0 {
            index as f64
        } else {
            sum / count as f64
        };
        keyed.push((barycenter, index, id));
    }
    keyed.sort_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    order.clear();
    for (_, _, id) in keyed {
        order.push(id);
    }
}

fn count_crossings(
    orders: &[Vec<usize>],
    node_count: usize,
    chain_edges: &[ChainEdge],
    cells: &[Cell],
) -> usize {
    if orders.len() < 2 {
        return 0;
    }
    let mut total = 0_usize;
    let mut positions = vec![usize::MAX; node_count];
    for (layer, order) in orders.iter().enumerate() {
        for (index, &id) in order.iter().enumerate() {
            if id < node_count {
                positions[id] = index;
            }
        }
        let next_layer = layer + 1;
        let mut pairs = Vec::new();
        for chain in chain_edges {
            if chain.from >= node_count || chain.to >= node_count {
                continue;
            }
            if cells[chain.from].layer == layer
                && cells[chain.to].layer == next_layer
                && positions[chain.from] != usize::MAX
                && positions[chain.to] != usize::MAX
            {
                pairs.push((positions[chain.from], positions[chain.to]));
            }
        }
        let mut crossings = 0_usize;
        for i in 0..pairs.len() {
            for j in (i + 1)..pairs.len() {
                let (a_from, a_to) = pairs[i];
                let (b_from, b_to) = pairs[j];
                if (a_from < b_from && a_to > b_to) || (a_from > b_from && a_to < b_to) {
                    crossings = crossings.saturating_add(1);
                }
            }
        }
        total = total.saturating_add(crossings);
        // The crossing count is only used for comparisons; capping keeps it
        // finite for pathologically large diagrams.
        if total > usize::MAX / 4 {
            return usize::MAX / 4;
        }
    }
    total
}

#[derive(Debug)]
struct Coordinates {
    center_x: Vec<f64>,
    y_top: Vec<f64>,
    width: f64,
    height: f64,
}

fn assign_coordinates(
    cells: &[Cell],
    orders: &[Vec<usize>],
    up: &[Vec<usize>],
    down: &[Vec<usize>],
    cfg: &Config,
    real_count: usize,
    draw_widths: &[f64],
) -> Coordinates {
    let node_count = cells.len();
    let mut layer_top = Vec::with_capacity(orders.len());
    let mut layer_height = Vec::with_capacity(orders.len());
    let mut cursor = 0.0_f64;
    for order in orders {
        let thickness = order.iter().fold(0.0_f64, |acc, &id| {
            let cell = cells.get(id).copied().unwrap_or(Cell {
                width: 1.0,
                height: 1.0,
                layer: 0,
                is_dummy: true,
            });
            acc.max(cell.height)
        });
        layer_height.push(thickness);
        layer_top.push(cursor);
        cursor = clamp_finite(
            cursor + thickness + cfg.layer_gap / 2.0,
            cursor,
            -MAX_COORD,
            MAX_COORD,
        );
    }

    let mut center_x = vec![0.0_f64; node_count];
    let mut y_top = vec![0.0_f64; node_count];
    for (layer, order) in orders.iter().enumerate() {
        let thickness = layer_height[layer];
        let top = layer_top[layer];
        for &id in order {
            if id >= node_count {
                continue;
            }
            let cell = cells[id];
            y_top[id] = clamp_finite(
                top + (thickness - cell.height) / 2.0,
                top,
                -MAX_COORD,
                MAX_COORD,
            );
        }

        let mut x_cursor = 0.0_f64;
        let mut previous: Option<usize> = None;
        for &id in order {
            if id >= node_count {
                continue;
            }
            let cell = cells[id];
            if let Some(prev) = previous {
                x_cursor = clamp_finite(
                    x_cursor + gap_between(prev, id, cells, cfg),
                    x_cursor,
                    -MAX_COORD,
                    MAX_COORD,
                );
            }
            center_x[id] =
                clamp_finite(x_cursor + cell.width / 2.0, x_cursor, -MAX_COORD, MAX_COORD);
            x_cursor = clamp_finite(x_cursor + cell.width, x_cursor, -MAX_COORD, MAX_COORD);
            previous = Some(id);
        }
    }

    for _ in 0..ALIGNMENT_PASSES {
        for (layer, order) in orders.iter().enumerate() {
            if layer == 0 {
                continue;
            }
            align_layer(order, up, cells, &mut center_x, cfg);
        }
        for layer in (0..orders.len()).rev() {
            if layer + 1 >= orders.len() {
                continue;
            }
            align_layer(&orders[layer], down, cells, &mut center_x, cfg);
        }
    }

    // Left-align every layer so content starts at top-left instead of sweeping
    // diagonally across the canvas. Preserves left-to-right order within each
    // layer; only shifts whole layers horizontally.
    let layer_min_x: Vec<f64> = orders
        .iter()
        .map(|order| {
            order
                .iter()
                .map(|&id| {
                    let width = draw_widths.get(id).copied().unwrap_or(cells[id].width);
                    center_x[id] - width / 2.0
                })
                .fold(f64::INFINITY, f64::min)
        })
        .collect();
    let global_min_x = layer_min_x.iter().copied().fold(f64::INFINITY, f64::min);
    if global_min_x.is_finite() {
        for (layer_idx, order) in orders.iter().enumerate() {
            let shift = global_min_x - layer_min_x[layer_idx];
            if shift.is_finite() && shift != 0.0 {
                for &id in order.iter() {
                    if id < center_x.len() {
                        center_x[id] =
                            clamp_finite(center_x[id] + shift, 0.0, -MAX_COORD, MAX_COORD);
                    }
                }
            }
        }
    }

    let min_x = cells
        .iter()
        .enumerate()
        .fold(f64::INFINITY, |acc, (ix, cell)| {
            let width = draw_widths.get(ix).copied().unwrap_or(cell.width);
            acc.min(center_x[ix] - width / 2.0)
        });
    let min_y = y_top.iter().copied().fold(f64::INFINITY, f64::min);
    let min_x = if min_x.is_finite() { min_x } else { 0.0 };
    let min_y = if min_y.is_finite() { min_y } else { 0.0 };
    let shift_x = clamp_finite(cfg.margin - min_x, 0.0, -MAX_COORD, MAX_COORD);
    let shift_y = clamp_finite(cfg.margin - min_y, 0.0, -MAX_COORD, MAX_COORD);
    for value in &mut center_x {
        *value = clamp_finite(*value + shift_x, 0.0, -MAX_COORD, MAX_COORD);
    }
    for value in &mut y_top {
        *value = clamp_finite(*value + shift_y, 0.0, -MAX_COORD, MAX_COORD);
    }

    let max_x = cells.iter().enumerate().fold(0.0_f64, |acc, (ix, cell)| {
        acc.max(center_x[ix] + cell.width / 2.0)
    });
    let max_y = cells
        .iter()
        .enumerate()
        .fold(0.0_f64, |acc, (ix, cell)| acc.max(y_top[ix] + cell.height));
    let width = clamp_finite(max_x + cfg.margin, 1.0, 1.0, MAX_COORD).max(real_count as f64);
    let height = clamp_finite(max_y + cfg.margin, 1.0, 1.0, MAX_COORD);

    Coordinates {
        center_x,
        y_top,
        width,
        height,
    }
}

fn gap_between(a: usize, b: usize, cells: &[Cell], cfg: &Config) -> f64 {
    let adjacent_to_dummy =
        cells.get(a).is_some_and(|c| c.is_dummy) || cells.get(b).is_some_and(|c| c.is_dummy);
    if adjacent_to_dummy {
        cfg.node_gap.min(DUMMY_GAP)
    } else {
        cfg.node_gap
    }
}

fn align_layer(
    order: &[usize],
    neighbours: &[Vec<usize>],
    cells: &[Cell],
    center_x: &mut [f64],
    cfg: &Config,
) {
    for (index, &id) in order.iter().enumerate() {
        if id >= center_x.len() {
            continue;
        }
        let mut sum = 0.0_f64;
        let mut count = 0_usize;
        if let Some(list) = neighbours.get(id) {
            for &neighbour in list {
                if neighbour < center_x.len() && center_x[neighbour].is_finite() {
                    sum += center_x[neighbour];
                    count += 1;
                }
            }
        }
        let mut target = if count == 0 {
            center_x[id]
        } else {
            sum / count as f64
        };
        if index > 0 {
            let prev = order[index - 1];
            if prev < center_x.len() {
                let half_prev = cells.get(prev).map_or(1.0, |c| c.width / 2.0);
                let half_self = cells.get(id).map_or(1.0, |c| c.width / 2.0);
                let minimum =
                    center_x[prev] + half_prev + gap_between(prev, id, cells, cfg) + half_self;
                if target < minimum {
                    target = minimum;
                }
            }
        }
        center_x[id] = clamp_finite(target, center_x[id], -MAX_COORD, MAX_COORD);
    }
}

struct RouteContext<'a> {
    cells: &'a [Cell],
    draw_widths: &'a [f64],
    draw_heights: &'a [f64],
    coords: &'a Coordinates,
}

fn build_route(
    edge: &LayoutEdge,
    is_self_loop: bool,
    reversed: bool,
    dummies: &[usize],
    label_dummy: Option<usize>,
    offset: f64,
    ctx: &RouteContext<'_>,
) -> EdgeRoute {
    let RouteContext {
        cells,
        draw_widths,
        draw_heights,
        coords,
    } = ctx;
    let get_cell = |id: usize| {
        cells.get(id).copied().unwrap_or(Cell {
            width: 1.0,
            height: 1.0,
            layer: 0,
            is_dummy: true,
        })
    };

    if is_self_loop && edge.from < draw_widths.len() {
        let width = draw_widths[edge.from];
        let height = draw_heights.get(edge.from).copied().unwrap_or(1.0);
        let x = coords.center_x[edge.from] - width / 2.0;
        let y = coords.y_top[edge.from];
        let loop_x = x + width + 12.0 + offset;
        let right = x + width + offset;
        let points = vec![
            finite_point(right, y + height * 0.35),
            finite_point(loop_x, y + height * 0.35),
            finite_point(loop_x, y + height * 0.65),
            finite_point(right, y + height * 0.65),
        ];
        let label_center = edge
            .label
            .map(|_| finite_point(x + width + 6.0 + offset, y + height / 2.0));
        return EdgeRoute {
            points,
            label_center,
        };
    }

    let from = if reversed { edge.to } else { edge.from };
    let to = if reversed { edge.from } else { edge.to };
    if from >= cells.len()
        || to >= cells.len()
        || from >= coords.center_x.len()
        || to >= coords.center_x.len()
    {
        return empty_route();
    }

    let from_cell = get_cell(from);
    let to_cell = get_cell(to);
    let downward = to_cell.layer >= from_cell.layer;
    let from_height = draw_heights.get(from).copied().unwrap_or(from_cell.height);
    let to_height = draw_heights.get(to).copied().unwrap_or(to_cell.height);
    let start_y = if downward {
        coords.y_top[from] + from_height
    } else {
        coords.y_top[from]
    };
    let end_y = if downward {
        coords.y_top[to]
    } else {
        coords.y_top[to] + to_height
    };
    let mut points = vec![finite_point(coords.center_x[from] + offset, start_y)];
    for &dummy in dummies {
        if dummy >= cells.len() || dummy >= coords.center_x.len() {
            continue;
        }
        let height = draw_heights.get(dummy).copied().unwrap_or(0.0);
        points.push(finite_point(
            coords.center_x[dummy] + offset,
            coords.y_top[dummy] + height / 2.0,
        ));
    }
    points.push(finite_point(coords.center_x[to] + offset, end_y));
    if reversed {
        points.reverse();
    }
    if points.len() < 2 {
        return empty_route();
    }

    let label_center = if edge.label.is_some() {
        if let Some(dummy) = label_dummy {
            if dummy < coords.center_x.len() {
                let height = draw_heights.get(dummy).copied().unwrap_or(0.0);
                Some(finite_point(
                    coords.center_x[dummy] + offset,
                    coords.y_top[dummy] + height / 2.0,
                ))
            } else {
                Some(midpoint(&points))
            }
        } else {
            Some(midpoint(&points))
        }
    } else {
        None
    };

    EdgeRoute {
        points,
        label_center,
    }
}

fn midpoint(points: &[(f64, f64)]) -> (f64, f64) {
    let first = points.first().copied().unwrap_or((0.0, 0.0));
    let last = points.last().copied().unwrap_or(first);
    finite_point((first.0 + last.0) / 2.0, (first.1 + last.1) / 2.0)
}

fn finite_point(x: f64, y: f64) -> (f64, f64) {
    (
        clamp_finite(x, 0.0, -MAX_COORD, MAX_COORD),
        clamp_finite(y, 0.0, -MAX_COORD, MAX_COORD),
    )
}

fn mirror_result(result: &mut LayoutResult) {
    for node in &mut result.nodes {
        std::mem::swap(&mut node.x, &mut node.y);
    }
    for edge in &mut result.edges {
        for point in &mut edge.points {
            std::mem::swap(&mut point.0, &mut point.1);
        }
        if let Some((x, y)) = edge.label_center.as_mut() {
            std::mem::swap(x, y);
        }
    }
    std::mem::swap(&mut result.width, &mut result.height);
}

// Hierarchical layout support shared by renderers with packages or composite
// nodes. Item ids below `node_count` are real renderer nodes; ids at or above
// `node_count` address `clusters[id - node_count]`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct HierarchyEdge {
    pub index: usize,
    pub from: usize,
    pub to: usize,
    pub label: Option<(f64, f64)>,
}

#[derive(Clone, Debug)]
pub(crate) struct HierarchyCluster {
    pub children: Vec<usize>,
    pub edges: Vec<HierarchyEdge>,
    pub title_height: f64,
    pub padding: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ClusterPlacement {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub content_x: f64,
    pub content_y: f64,
}

#[derive(Debug)]
pub(crate) struct HierarchyResult {
    pub nodes: Vec<NodePos>,
    pub clusters: Vec<ClusterPlacement>,
    pub edges: Vec<EdgeRoute>,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug)]
struct ClusterSize {
    width: f64,
    height: f64,
}

/// Lays out a tree of clusters. Each cluster is laid out on its own first, then
/// treated as one node by its parent. Edge routes are returned in the original
/// edge order and already translated to absolute coordinates.
///
/// An edge is laid out at the innermost cluster that contains both endpoints.
/// When it crosses a cluster boundary, the cluster is a node at that level, so
/// the route attaches to the cluster box rather than to an inner child. This
/// is a deliberate limitation: the renderer does not clip such edges to the
/// exact point where they leave the inner composite node.
struct HierarchyLevel<'a> {
    node_count: usize,
    node_sizes: &'a [LayoutNode],
    clusters: &'a [HierarchyCluster],
    cfg: &'a LayoutConfig,
    inner_cfg: LayoutConfig,
}

/// Lays out a tree of clusters. Each cluster is laid out on its own first, then
/// treated as one node by its parent. Edge routes are returned in the original
/// edge order and already translated to absolute coordinates.
///
/// An edge is laid out at the innermost cluster that contains both endpoints.
/// When it crosses a cluster boundary, the cluster is a node at that level, so
/// the route attaches to the cluster box rather than to an inner child. This
/// is a deliberate limitation: the renderer does not clip such edges to the
/// exact point where they leave the inner composite node.
pub(crate) fn layout_hierarchy(
    node_sizes: &[LayoutNode],
    clusters: &[HierarchyCluster],
    root_children: &[usize],
    root_edges: &[HierarchyEdge],
    edge_count: usize,
    root_offset: (f64, f64),
    cfg: &LayoutConfig,
) -> HierarchyResult {
    let mut inner_cfg = *cfg;
    inner_cfg.margin = 0.0;
    let level = HierarchyLevel {
        node_count: node_sizes.len(),
        node_sizes,
        clusters,
        cfg,
        inner_cfg,
    };
    let mut sizes = vec![
        ClusterSize {
            width: 1.0,
            height: 1.0,
        };
        clusters.len()
    ];
    let mut computing = vec![false; clusters.len()];
    for cluster in 0..clusters.len() {
        compute_cluster_size(cluster, &level, &mut sizes, &mut computing, 0);
    }

    let mut result = HierarchyResult {
        nodes: vec![
            NodePos {
                x: root_offset.0,
                y: root_offset.1,
            };
            level.node_count
        ],
        clusters: vec![
            ClusterPlacement {
                x: root_offset.0,
                y: root_offset.1,
                width: 1.0,
                height: 1.0,
                content_x: root_offset.0,
                content_y: root_offset.1,
            };
            clusters.len()
        ],
        edges: vec![empty_route(); edge_count],
        width: root_offset.0,
        height: root_offset.1,
    };

    let (level_width, level_height) = place_level(
        root_children,
        root_edges,
        root_offset,
        0,
        &level,
        &sizes,
        &mut result,
    );
    result.width = clamp_finite(level_width + root_offset.0, 1.0, 1.0, MAX_COORD);
    result.height = clamp_finite(level_height + root_offset.1, 1.0, 1.0, MAX_COORD);
    result
}

fn compute_cluster_size(
    cluster: usize,
    level: &HierarchyLevel<'_>,
    sizes: &mut [ClusterSize],
    computing: &mut [bool],
    depth: usize,
) {
    let Some(spec) = level.clusters.get(cluster) else {
        return;
    };
    if computing.get(cluster).copied().unwrap_or(true) || depth > MAX_HIERARCHY_DEPTH {
        return;
    }
    computing[cluster] = true;

    for &child in &spec.children {
        if child >= level.node_count {
            let inner = child - level.node_count;
            if inner < level.clusters.len() {
                compute_cluster_size(inner, level, sizes, computing, depth + 1);
            }
        }
    }

    let nodes = level_nodes(&spec.children, level, sizes);
    let (_, edges) = prepare_edges(&spec.edges, &spec.children);
    // Cluster contents are placed at an explicit offset; do not add the outer margin again.
    let inner = layout(&nodes, &edges, &level.inner_cfg);
    let padding = clamp_finite(spec.padding, 0.0, 0.0, MAX_SIZE);
    let title_height = clamp_finite(spec.title_height, 0.0, 0.0, MAX_SIZE);
    sizes[cluster] = ClusterSize {
        width: clamp_finite(inner.width + padding * 2.0, 1.0, 1.0, MAX_COORD),
        height: clamp_finite(
            title_height + inner.height + padding * 2.0,
            1.0,
            1.0,
            MAX_COORD,
        ),
    };
    computing[cluster] = false;
}

fn level_nodes(
    items: &[usize],
    level: &HierarchyLevel<'_>,
    sizes: &[ClusterSize],
) -> Vec<LayoutNode> {
    items
        .iter()
        .map(|&item| {
            if item < level.node_count {
                level.node_sizes.get(item).copied().unwrap_or(LayoutNode {
                    width: 1.0,
                    height: 1.0,
                })
            } else {
                let size = sizes
                    .get(item - level.node_count)
                    .copied()
                    .unwrap_or(ClusterSize {
                        width: 1.0,
                        height: 1.0,
                    });
                LayoutNode {
                    width: size.width,
                    height: size.height,
                }
            }
        })
        .collect()
}

fn prepare_edges(edges: &[HierarchyEdge], items: &[usize]) -> (Vec<usize>, Vec<LayoutEdge>) {
    // Build the local-index lookup once. Repeated linear searches make this
    // O(edges * items), which is costly for large nested diagrams.
    let item_indices: HashMap<usize, usize> = items
        .iter()
        .copied()
        .enumerate()
        .map(|(index, item)| (item, index))
        .collect();
    let mut originals = Vec::with_capacity(edges.len());
    let mut prepared = Vec::with_capacity(edges.len());
    for edge in edges {
        let (Some(&from), Some(&to)) = (item_indices.get(&edge.from), item_indices.get(&edge.to))
        else {
            continue;
        };
        originals.push(edge.index);
        prepared.push(LayoutEdge {
            from,
            to,
            label: edge.label,
        });
    }
    (originals, prepared)
}

fn place_level(
    items: &[usize],
    edges: &[HierarchyEdge],
    offset: (f64, f64),
    depth: usize,
    level: &HierarchyLevel<'_>,
    sizes: &[ClusterSize],
    result: &mut HierarchyResult,
) -> (f64, f64) {
    let nodes = level_nodes(items, level, sizes);
    let (originals, prepared) = prepare_edges(edges, items);
    let cfg = if depth == 0 {
        level.cfg
    } else {
        &level.inner_cfg
    };
    let layout_result = layout(&nodes, &prepared, cfg);

    for (local, &item) in items.iter().enumerate() {
        let pos = layout_result.nodes.get(local).copied().unwrap_or(NodePos {
            x: offset.0,
            y: offset.1,
        });
        let x = clamp_finite(offset.0 + pos.x, 0.0, -MAX_COORD, MAX_COORD);
        let y = clamp_finite(offset.1 + pos.y, 0.0, -MAX_COORD, MAX_COORD);
        if item < level.node_count {
            if item < result.nodes.len() {
                result.nodes[item] = NodePos { x, y };
            }
            continue;
        }

        let cluster = item - level.node_count;
        let Some(spec) = level.clusters.get(cluster) else {
            continue;
        };
        let size = sizes.get(cluster).copied().unwrap_or(ClusterSize {
            width: 1.0,
            height: 1.0,
        });
        let padding = clamp_finite(spec.padding, 0.0, 0.0, MAX_SIZE);
        let title_height = clamp_finite(spec.title_height, 0.0, 0.0, MAX_SIZE);
        if cluster < result.clusters.len() {
            result.clusters[cluster] = ClusterPlacement {
                x,
                y,
                width: size.width,
                height: size.height,
                content_x: clamp_finite(x + padding, 0.0, -MAX_COORD, MAX_COORD),
                content_y: clamp_finite(y + title_height + padding, 0.0, -MAX_COORD, MAX_COORD),
            };
        }
        if depth >= MAX_HIERARCHY_DEPTH {
            continue;
        }
        place_level(
            &spec.children,
            &spec.edges,
            (
                clamp_finite(x + padding, 0.0, -MAX_COORD, MAX_COORD),
                clamp_finite(y + title_height + padding, 0.0, -MAX_COORD, MAX_COORD),
            ),
            depth + 1,
            level,
            sizes,
            result,
        );
    }

    for (index, route) in originals.iter().zip(layout_result.edges.iter()) {
        if let Some(slot) = result.edges.get_mut(*index) {
            *slot = translate_route(route, offset);
        }
    }
    (layout_result.width, layout_result.height)
}

fn translate_route(route: &EdgeRoute, offset: (f64, f64)) -> EdgeRoute {
    EdgeRoute {
        points: route
            .points
            .iter()
            .map(|&(x, y)| finite_point(x + offset.0, y + offset.1))
            .collect(),
        label_center: route
            .label_center
            .map(|(x, y)| finite_point(x + offset.0, y + offset.1)),
    }
}

/// Adjusts the first and last points of an edge route to connect to the actual
/// source and target nodes instead of cluster boxes. Used for cross-cluster
/// edges where the layout produced a cluster-to-cluster route.
#[allow(clippy::too_many_arguments)]
pub(crate) fn adjust_edge_endpoints(
    route: &EdgeRoute,
    src_x: f64,
    src_y: f64,
    src_w: f64,
    src_h: f64,
    tgt_x: f64,
    tgt_y: f64,
    tgt_w: f64,
    tgt_h: f64,
) -> EdgeRoute {
    if route.points.len() < 2 {
        return route.clone();
    }

    let mut points = route.points.clone();
    let src_cx = src_x + src_w / 2.0;
    let src_cy = src_y + src_h / 2.0;
    let tgt_cx = tgt_x + tgt_w / 2.0;
    let tgt_cy = tgt_y + tgt_h / 2.0;

    // Adjust first point (source) to node boundary.
    let next = points[1];
    let dx = (next.0 - src_cx).abs();
    let dy = (next.1 - src_cy).abs();
    if dy >= dx {
        if next.1 >= src_cy {
            points[0] = (src_cx, src_y + src_h);
        } else {
            points[0] = (src_cx, src_y);
        }
    } else {
        if next.0 >= src_cx {
            points[0] = (src_x + src_w, src_cy);
        } else {
            points[0] = (src_x, src_cy);
        }
    }

    // Adjust last point (target) to node boundary.
    let last_idx = points.len() - 1;
    let prev = points[last_idx - 1];
    let dx = (prev.0 - tgt_cx).abs();
    let dy = (prev.1 - tgt_cy).abs();
    if dy >= dx {
        if prev.1 >= tgt_cy {
            points[last_idx] = (tgt_cx, tgt_y);
        } else {
            points[last_idx] = (tgt_cx, tgt_y + tgt_h);
        }
    } else {
        if prev.0 >= tgt_cx {
            points[last_idx] = (tgt_x, tgt_cy);
        } else {
            points[last_idx] = (tgt_x + tgt_w, tgt_cy);
        }
    }

    EdgeRoute {
        points,
        label_center: route.label_center,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(w: f64, h: f64) -> LayoutNode {
        LayoutNode {
            width: w,
            height: h,
        }
    }

    fn edge(from: usize, to: usize) -> LayoutEdge {
        LayoutEdge {
            from,
            to,
            label: None,
        }
    }

    fn cfg() -> LayoutConfig {
        LayoutConfig::default()
    }

    fn overlaps(a_pos: NodePos, a: LayoutNode, b_pos: NodePos, b: LayoutNode) -> bool {
        let a_right = a_pos.x + a.width.max(1.0);
        let a_bottom = a_pos.y + a.height.max(1.0);
        let b_right = b_pos.x + b.width.max(1.0);
        let b_bottom = b_pos.y + b.height.max(1.0);
        a_pos.x < b_right && b_pos.x < a_right && a_pos.y < b_bottom && b_pos.y < a_bottom
    }

    #[test]
    fn empty_graph_returns_sane_size() {
        let result = layout(&[], &[], &cfg());
        assert!(result.nodes.is_empty());
        assert!(result.edges.is_empty());
        assert_eq!(result.width, 40.0);
        assert_eq!(result.height, 40.0);
    }

    #[test]
    fn single_node_is_placed_at_margin() {
        let result = layout(&[node(80.0, 30.0)], &[], &cfg());
        assert_eq!(result.nodes.len(), 1);
        assert_eq!(result.nodes[0].x, 20.0);
        assert_eq!(result.nodes[0].y, 20.0);
        assert!(result.width >= 120.0);
        assert!(result.height >= 70.0);
    }

    #[test]
    fn chain_layers_increase_and_share_center() {
        let nodes = vec![node(60.0, 20.0); 3];
        let edges = vec![edge(0, 1), edge(1, 2)];
        let result = layout(&nodes, &edges, &cfg());
        let ys: Vec<f64> = result.nodes.iter().map(|n| n.y).collect();
        assert!(ys[0] < ys[1] && ys[1] < ys[2]);
        for pair in ys.windows(2) {
            assert!(pair[1] - pair[0] >= 20.0 + 30.0 - 0.01);
        }
        let centers: Vec<f64> = result
            .nodes
            .iter()
            .zip(nodes.iter())
            .map(|(p, n)| p.x + n.width / 2.0)
            .collect();
        assert!((centers[0] - centers[1]).abs() < 0.01);
        assert!((centers[1] - centers[2]).abs() < 0.01);
    }

    #[test]
    fn diamond_assigns_shared_and_following_layers() {
        let nodes = vec![node(50.0, 20.0); 4];
        let edges = vec![edge(0, 1), edge(0, 2), edge(1, 3), edge(2, 3)];
        let result = layout(&nodes, &edges, &cfg());
        assert_eq!(result.nodes[1].y, result.nodes[2].y);
        assert!(result.nodes[3].y > result.nodes[1].y);
    }

    #[test]
    fn cycle_is_broken_and_reversed_route_starts_at_from() {
        let nodes = vec![node(50.0, 20.0); 3];
        let edges = vec![edge(0, 1), edge(1, 2), edge(2, 0)];
        let result = layout(&nodes, &edges, &cfg());
        assert_eq!(result.edges.len(), 3);
        for route in &result.edges {
            assert!(route.points.len() >= 2);
        }
        let reversed = &result.edges[2];
        let from = result.nodes[2];
        let first = reversed.points[0];
        assert!((first.1 - from.y).abs() < 0.01);
    }

    #[test]
    fn self_loop_gets_a_roomy_route() {
        let nodes = vec![node(60.0, 24.0)];
        let edges = vec![edge(0, 0)];
        let result = layout(&nodes, &edges, &cfg());
        assert!(result.edges[0].points.len() >= 3);
        let right = result.nodes[0].x + 60.0;
        assert!(result.edges[0].points.iter().any(|p| p.0 > right));
    }

    #[test]
    fn parallel_edges_have_distinct_routes() {
        let nodes = vec![node(60.0, 24.0), node(60.0, 24.0)];
        let edges = vec![edge(0, 1), edge(0, 1)];
        let result = layout(&nodes, &edges, &cfg());
        assert_ne!(result.edges[0].points, result.edges[1].points);
    }

    #[test]
    fn long_edge_has_intermediate_points() {
        let nodes = vec![node(50.0, 20.0); 4];
        let edges = vec![edge(0, 1), edge(1, 2), edge(2, 3), edge(0, 3)];
        let result = layout(&nodes, &edges, &cfg());
        assert!(result.edges[3].points.len() >= 5);
    }

    #[test]
    fn labeled_edge_reserves_space_for_label() {
        let nodes = vec![node(80.0, 24.0), node(80.0, 24.0)];
        let edges = vec![LayoutEdge {
            from: 0,
            to: 1,
            label: Some((70.0, 14.0)),
        }];
        let result = layout(&nodes, &edges, &cfg());
        let center = result.edges[0].label_center.expect("label");
        let label = SvgRectLike {
            x: center.0 - 35.0,
            y: center.1 - 7.0,
            width: 70.0,
            height: 14.0,
        };
        for (ix, pos) in result.nodes.iter().enumerate() {
            let box_rect = SvgRectLike {
                x: pos.x,
                y: pos.y,
                width: nodes[ix].width,
                height: nodes[ix].height,
            };
            assert!(!label.intersects(box_rect));
        }
    }

    #[derive(Clone, Copy)]
    struct SvgRectLike {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    }

    impl SvgRectLike {
        fn intersects(self, other: Self) -> bool {
            self.x < other.x + other.width
                && other.x < self.x + self.width
                && self.y < other.y + other.height
                && other.y < self.y + self.height
        }
    }

    #[test]
    fn disconnected_components_do_not_overlap() {
        let nodes = vec![node(60.0, 20.0); 4];
        let edges = vec![edge(0, 1), edge(2, 3)];
        let result = layout(&nodes, &edges, &cfg());
        for i in 0..result.nodes.len() {
            for j in (i + 1)..result.nodes.len() {
                assert!(!overlaps(
                    result.nodes[i],
                    nodes[i],
                    result.nodes[j],
                    nodes[j]
                ));
            }
        }
    }

    fn fixed_graph() -> (Vec<LayoutNode>, Vec<LayoutEdge>) {
        let nodes: Vec<LayoutNode> = (0..30)
            .map(|i| node(70.0 + (i % 4) as f64 * 7.0, 22.0 + (i % 3) as f64 * 3.0))
            .collect();
        let mut edges = Vec::new();
        for i in 0..29 {
            edges.push(edge(i, i + 1));
        }
        for i in 0..25 {
            edges.push(edge(i, i + 5));
        }
        for i in (0..30).step_by(6) {
            edges.push(edge(i + 2, i));
        }
        (nodes, edges)
    }

    #[test]
    fn fixed_graph_has_no_overlapping_nodes() {
        let (nodes, edges) = fixed_graph();
        let result = layout(&nodes, &edges, &cfg());
        for i in 0..result.nodes.len() {
            for j in (i + 1)..result.nodes.len() {
                assert!(
                    !overlaps(result.nodes[i], nodes[i], result.nodes[j], nodes[j]),
                    "nodes {i} and {j} overlap: {:?} {:?}",
                    result.nodes[i],
                    result.nodes[j]
                );
            }
        }
    }

    #[test]
    fn layout_is_deterministic() {
        let (nodes, edges) = fixed_graph();
        let a = layout(&nodes, &edges, &cfg());
        let b = layout(&nodes, &edges, &cfg());
        assert_eq!(format!("{a:?}"), format!("{b:?}"));
    }

    #[test]
    fn adding_leaf_preserves_relative_order() {
        let (mut nodes, mut edges) = fixed_graph();
        let before = layout(&nodes, &edges, &cfg());
        nodes.push(node(60.0, 20.0));
        edges.push(edge(29, 30));
        let after = layout(&nodes, &edges, &cfg());

        let order_of = |result: &LayoutResult, ids: &[usize]| {
            let mut indexed: Vec<(f64, usize)> =
                ids.iter().map(|&id| (result.nodes[id].x, id)).collect();
            indexed.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            indexed.into_iter().map(|(_, id)| id).collect::<Vec<_>>()
        };
        let ids: Vec<usize> = (0..30).collect();
        assert_eq!(order_of(&before, &ids), order_of(&after, &ids));
    }

    #[test]
    fn left_to_right_mirrors_top_to_bottom() {
        let nodes = vec![node(90.0, 30.0), node(60.0, 24.0), node(70.0, 28.0)];
        let edges = vec![edge(0, 1), edge(0, 2)];
        let swapped: Vec<LayoutNode> = nodes.iter().map(|n| node(n.height, n.width)).collect();
        let tb = layout(&swapped, &edges, &cfg());
        let lr_cfg = LayoutConfig {
            direction: Direction::LeftToRight,
            ..cfg()
        };
        let lr = layout(&nodes, &edges, &lr_cfg);
        for (a, b) in tb.nodes.iter().zip(lr.nodes.iter()) {
            assert!((a.x - b.y).abs() < 0.01);
            assert!((a.y - b.x).abs() < 0.01);
        }
        assert!((tb.width - lr.height).abs() < 0.01);
        assert!((tb.height - lr.width).abs() < 0.01);
    }

    #[test]
    fn malformed_and_extreme_inputs_stay_finite() {
        let nodes = vec![
            node(f64::NAN, 0.0),
            node(f64::INFINITY, f64::MAX),
            node(1_000_000_000_000.0, 0.0),
        ];
        let edges = vec![
            edge(0, 9),
            edge(9, 0),
            edge(0, 0),
            edge(0, 1),
            edge(1, 2),
            edge(2, 0),
        ];
        let result = layout(&nodes, &edges, &cfg());
        assert!(result.width.is_finite() && result.height.is_finite());
        for pos in &result.nodes {
            assert!(pos.x.is_finite() && pos.y.is_finite());
        }
        for route in &result.edges {
            for point in &route.points {
                assert!(point.0.is_finite() && point.1.is_finite());
            }
            if let Some((x, y)) = route.label_center {
                assert!(x.is_finite() && y.is_finite());
            }
        }
    }

    fn h_edge(index: usize, from: usize, to: usize) -> HierarchyEdge {
        HierarchyEdge {
            index,
            from,
            to,
            label: None,
        }
    }

    fn h_cluster(children: Vec<usize>, edges: Vec<HierarchyEdge>) -> HierarchyCluster {
        HierarchyCluster {
            children,
            edges,
            title_height: 20.0,
            padding: 10.0,
        }
    }

    fn assert_finite_hierarchy(result: &HierarchyResult) {
        assert!(result.width.is_finite() && result.height.is_finite());
        for node in &result.nodes {
            assert!(node.x.is_finite() && node.y.is_finite());
        }
        for cluster in &result.clusters {
            assert!(cluster.x.is_finite() && cluster.y.is_finite());
            assert!(cluster.width.is_finite() && cluster.height.is_finite());
        }
        for route in &result.edges {
            for point in &route.points {
                assert!(point.0.is_finite() && point.1.is_finite());
            }
            if let Some((x, y)) = route.label_center {
                assert!(x.is_finite() && y.is_finite());
            }
        }
    }

    #[test]
    fn hierarchy_routes_internal_and_boundary_edges() {
        let nodes = vec![node(50.0, 20.0); 4];
        let clusters = vec![
            h_cluster(vec![0, 1], vec![h_edge(0, 0, 1)]),
            h_cluster(vec![2, 3], vec![h_edge(1, 2, 3)]),
        ];
        let root_children = vec![4, 5];
        let root_edges = vec![h_edge(2, 4, 5)];
        let result = layout_hierarchy(
            &nodes,
            &clusters,
            &root_children,
            &root_edges,
            3,
            (0.0, 0.0),
            &cfg(),
        );

        assert_finite_hierarchy(&result);
        assert_eq!(result.nodes.len(), 4);
        assert_eq!(result.clusters.len(), 2);
        assert_eq!(result.edges.len(), 3);
        for (cluster, ids) in [(0, [0, 1]), (1, [2, 3])] {
            let box_rect = result.clusters[cluster];
            for id in ids {
                let pos = result.nodes[id];
                assert!(pos.x >= box_rect.x - 0.01);
                assert!(pos.y >= box_rect.y - 0.01);
                assert!(pos.x + nodes[id].width <= box_rect.x + box_rect.width + 0.01);
                assert!(pos.y + nodes[id].height <= box_rect.y + box_rect.height + 0.01);
            }
            let route = &result.edges[cluster];
            for &(x, y) in &route.points {
                assert!(x >= box_rect.x - 0.01 && x <= box_rect.x + box_rect.width + 0.01);
                assert!(y >= box_rect.y - 0.01 && y <= box_rect.y + box_rect.height + 0.01);
            }
        }
        let outside = &result.edges[2];
        let from_box = result.clusters[0];
        let to_box = result.clusters[1];
        let start = outside.points[0];
        let end = outside.points.last().copied().expect("route end");
        assert!((start.1 - (from_box.y + from_box.height)).abs() < 0.01);
        assert!((end.1 - to_box.y).abs() < 0.01);
    }

    #[test]
    fn hierarchy_recurses_into_nested_clusters() {
        let nodes = vec![node(60.0, 20.0); 3];
        let clusters = vec![
            h_cluster(vec![0, 1], vec![h_edge(0, 0, 1)]),
            h_cluster(vec![2, 5], vec![h_edge(1, 2, 5)]),
        ];
        let result = layout_hierarchy(&nodes, &clusters, &[6], &[], 2, (0.0, 0.0), &cfg());

        assert_finite_hierarchy(&result);
        let inner = result.clusters[0];
        let outer = result.clusters[1];
        assert!(inner.x >= outer.x - 0.01);
        assert!(inner.y >= outer.y - 0.01);
        assert!(inner.x + inner.width <= outer.x + outer.width + 0.01);
        assert!(inner.y + inner.height <= outer.y + outer.height + 0.01);
        for id in [0, 1, 2] {
            let pos = result.nodes[id];
            assert!(pos.x >= outer.x - 0.01 && pos.y >= outer.y - 0.01);
        }
        assert_eq!(
            format!("{result:?}"),
            format!(
                "{:?}",
                layout_hierarchy(&nodes, &clusters, &[6], &[], 2, (0.0, 0.0), &cfg(),)
            )
        );
    }
}
