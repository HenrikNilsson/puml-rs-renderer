# LAYOUT.md: Layered layout for puml-rs

This document is a work order. It tells you (an AI coding assistant) exactly what to build, in what order, and how to know you are done. Read the whole thing before writing code. Do the phases in order. Do not skip ahead.

---

## 1. Context

`puml-rs` is a pure-Rust, zero-dependency library that turns PlantUML text into SVG. It is used by the Zed editor's Markdown preview, which rasterizes the SVG with `resvg`.

Source files are in `src/`:

| File | Diagram type | Current layout |
|---|---|---|
| `lib.rs` | entry point, diagram-type detection, theme, measure callback | n/a |
| `svg.rs` | small SVG-writing helpers | n/a |
| `sequence.rs` | sequence | columns and rows (fine, leave alone) |
| `class.rs` | class | simple grid |
| `component.rs` | component, use case, object | simple grid |
| `state.rs` | state | single row of boxes |
| `er.rs` | entity-relationship | grid |
| `activity.rs` | activity | straight vertical list |
| `mindmap.rs` | mindmap | own simple layout |
| `gantt.rs`, `data.rs` | gantt, data | axis based (fine, leave alone) |

**The problem.** The grid, row and list layouts only look acceptable for tiny diagrams. On larger diagrams, edges cross boxes, labels sit behind lines, and nothing is arranged sensibly.

**The goal.** Add one shared module, `src/layered.rs`, that implements the standard **Sugiyama layered graph layout** (the same family of algorithm used by Graphviz `dot`, dagre and Eclipse ELK). Then make ER, class, state and component diagrams use it.

**Before you write anything**, open and read `lib.rs`, `svg.rs` and `er.rs`. Learn how a renderer receives the theme and the text-measurement callback, and how it builds SVG. Match the existing code style and naming.

---

## 2. Hard constraints (never break these)

1. **Zero dependencies.** Do not add anything to `[dependencies]` in `Cargo.toml`. Dev-dependencies for tests are acceptable only if the maintainer approves, so prefer none.
2. **Deterministic output.** The same input must produce byte-identical SVG every run. Rules:
   - Never iterate a `HashMap` or `HashSet`. Rust seeds them randomly per process. Use `Vec` indexed by `usize`, or `BTreeMap`.
   - Every tie-break must fall back to declaration order (the original node or edge index).
   - Use a fixed number of iterations in every loop. Never stop early based on floating-point comparisons.
   - No randomness, no time, no threads.
3. **No panics on any input.** This includes an empty graph, one node, self-loops, duplicate edges, disconnected graphs and cycles. Use `get`/bounds checks. Never `unwrap()` on data that comes from user input.
4. **No NaN or infinity** may reach the SVG output. Guard divisions. Clamp sizes to at least 1.0.
5. **SVG stays resvg-safe.** Only use the same kinds of SVG elements and attributes the existing renderers already emit. Do not introduce filters, `foreignObject`, CSS features, scripts or external references.
6. **Keep click-to-source working.** The Zed integration maps clicks on a diagram item back to a source range. Do not change how existing renderers attach that information. A layout node must keep a stable index that the renderer can map back to its original item.
7. **Rust edition 2024.** `cargo test` and `cargo clippy` must pass. Keep `cargo fmt` clean.
8. **Existing behavior is preserved** for diagram types you are not touching. The existing tests must keep passing.

---

## 3. Vocabulary

- **Node**: a box (class, state, entity, component). It has a width and height already measured by the existing text-measurement callback.
- **Edge**: a connection from node `from` to node `to`, optionally with a label that also has a measured width and height.
- **Layer** (also called rank): a row of nodes at the same depth. In top-to-bottom direction layers are horizontal rows.
- **Dummy node**: an invisible helper node inserted so a long edge has a slot in every layer it crosses.
- **Crossing**: two edges between adjacent layers that intersect.
- **Reversed edge**: an edge whose direction was flipped temporarily to break a cycle. It is flipped back in the output.

---

## 4. Public API of `layered.rs`

Implement exactly this shape (you may add fields, but do not remove or rename these):

```rust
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

impl Default for LayoutConfig { /* sensible defaults: TopToBottom, 40.0, 60.0, 20.0, 8 */ }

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

pub fn layout(nodes: &[LayoutNode], edges: &[LayoutEdge], cfg: &LayoutConfig) -> LayoutResult;
```

Rules for the API:
- `layout` must be a pure function: no global state, no I/O.
- Output vectors have the same length and order as the inputs. This is how renderers (and click-to-source) map results back to their items.
- For `LeftToRight`, run the whole algorithm as `TopToBottom` with every node's width and height swapped, then swap x and y in every output coordinate at the end.

---

## 5. The algorithm, step by step

Implement these as separate private functions in `layered.rs`, in this order. Each should be unit-tested on its own.

### Step 0: Normalize input
- If `nodes` is empty, return an empty result with `width = height = 2 * margin`.
- Clamp every node width and height to at least 1.0.
- Drop edges whose `from` or `to` is out of range (treat them as routed with two points at the origin to keep output lengths equal, or document your choice).
- **Self-loops** (`from == to`): remove them from the layering graph. After layout, give each one a small loop route on the right side of its node. To leave room, add about 30.0 to that node's width before layout and subtract it afterwards.
- **Duplicate or parallel edges** (same from and to): keep them all. Offset their routes slightly (for example by 8.0 px per extra edge) so they do not overlap.

### Step 1: Cycle removal
Layering needs a DAG (directed graph with no cycles).
1. Build adjacency lists. Each node's outgoing edges are stored in ascending edge-index order.
2. Run an **iterative** depth-first search (a recursive one may overflow the stack on big inputs), starting from nodes in ascending index order.
3. Track which nodes are currently on the DFS stack. An edge pointing to a node on the stack is a back-edge. Mark it `reversed = true` and treat it as running the other way from here on.
4. Keep a `Vec<bool> reversed` indexed by edge.

### Step 2: Layer assignment (longest path)
1. Compute in-degrees on the DAG (using reversed edges as flipped).
2. Process nodes with Kahn's algorithm. The ready queue is a `Vec` or `VecDeque` filled in ascending node-index order.
3. `layer[v] = max(layer[u] + 1)` over all predecessors `u`. Nodes with no predecessors get layer 0.
4. Multiply every layer number by 2. (This leaves an empty layer between every pair of real layers. The empty layers are where edge-label dummies will live. Do not skip this, it is what makes labels reserve space.)

### Step 3: Insert dummy nodes
For each edge, from `a` to `b` (after reversal handling), with `layer[b] - layer[a] = k >= 2`:
- Insert `k - 1` dummy nodes, one in each layer strictly between them, and chain them.
- A dummy has width 0.0 and height 0.0.
- **If the edge has a label**, the dummy in the middle layer (`layer[a] + k / 2`, integer division) gets the label's width and height instead of 0.0. Remember which dummy carries the label; this is where `label_center` comes from.
- Store, for each edge, the ordered list of its dummy node ids so you can build its route later.

Dummy nodes get indexes after all real nodes (`nodes.len() ..`), assigned in the order the edges are processed. This keeps everything deterministic.

### Step 4: Crossing minimization
Goal: choose the left-to-right order of nodes inside every layer so edges cross as little as possible.

1. Build `order: Vec<Vec<usize>>`. `order[layer]` is the list of node ids in that layer. **Initial order** within a layer is ascending node id.
2. Repeat `cfg.sweeps` times:
   - **Down sweep:** for layer 1, 2, 3, ...: for each node compute its barycenter, the average position index of its neighbors in the layer above. Sort the layer by barycenter. Nodes with no upper neighbors keep their current relative position (use their current index as their barycenter value). Ties are broken by the node's previous index in the layer. Use a **stable sort**.
   - **Up sweep:** the same, going from the second-to-last layer back to layer 0, using neighbors in the layer below.
3. After each full down+up pass, count total crossings between all adjacent layer pairs. Keep a copy of the best ordering seen. Replace it only when the count is **strictly lower**. Return the best ordering at the end.

Crossing count between two adjacent layers: for every pair of edges (u1,v1), (u2,v2) between them, they cross if `pos(u1) < pos(u2)` and `pos(v1) > pos(v2)` (or the reverse). An O(E²) loop per layer pair is acceptable for diagram-sized inputs.

### Step 5: Coordinate assignment (simple version)
1. **Layer positions (the "y" axis for TopToBottom):** the thickness of a layer is the maximum height of its nodes (dummies count as 0). Stack layers top to bottom. Between consecutive layers add `cfg.layer_gap / 2.0`. (Because real layers were doubled, a real layer to the next real layer totals about `layer_gap`.)
2. **Initial x:** in each layer place nodes left to right in the chosen order, separated by `cfg.node_gap` (use a smaller gap, e.g. 10.0, next to dummies). Treat nodes as centered at `x + width / 2`.
3. **Alignment passes:** repeat 4 times (fixed):
   - For each layer top to bottom, then bottom to top: move each node's center x toward the average center x of its neighbors in the adjacent layer. Process nodes left to right and never let a node overlap its left neighbor (keep at least `node_gap` between their edges). Never change the left-to-right order.
4. Shift everything so the smallest x is `cfg.margin` and the smallest y is `cfg.margin`. Compute `width` and `height` as max extents plus `cfg.margin`.

(A later upgrade can replace this with the Brandes-Köpf algorithm for straighter edges. That is optional and is not part of Phase 1.)

### Step 6: Edge routing
For each original edge, build `points`:
1. Start point: bottom-center of the source node (top-center if the edge goes upward).
2. One point for the center of each dummy node on the edge, in order.
3. End point: top-center of the target node (bottom-center if upward).
4. If the edge was **reversed** in Step 1, reverse the `points` list so it reads from to-node. The arrow head is then drawn at the correct end.
5. `label_center` is the center of the label dummy, if the edge has a label.
6. Self-loops: a small rectangular loop on the right side of the node (about 4 points).
7. Parallel edges: apply the small offset from Step 0.

Straight segments between points are fine. Do not add curve smoothing in Phase 1.

### Step 7: Direction
If `cfg.direction == LeftToRight`, do the width/height swap at the start and the x/y swap at the end, as noted in section 4.

---

## 6. Wiring into the renderers

Do one diagram type at a time. For each renderer:

1. Keep the parser as it is.
2. Build a `Vec<LayoutNode>` using the **existing measure callback**: measure every text line, take the widest, add the padding the renderer already uses, and compute height from the number of lines. Use the same sizes for layout and for drawing so the text fits its box.
3. Build a `Vec<LayoutEdge>` and include the measured label size when an edge has a label.
4. Call `layered::layout`.
5. Draw each node at `NodePos`. Draw each edge as a polyline through `EdgeRoute.points`.
6. **Draw each edge label on a small rectangle filled with the diagram background color**, centered on `label_center`, then the text on top. This stops lines from running through text.
7. Remove the old grid code that is no longer used. Do not leave dead code.
8. Preserve the click-to-source information on every drawn item. Index `i` in the layout result is the same item as index `i` in the renderer's node list.

Direction: if the source contains `left to right direction`, use `Direction::LeftToRight`. Otherwise use `TopToBottom`. If that directive is not parsed yet, add it to the parser (a plain line check is enough).

---

## 7. Phases

Finish each phase fully (code, tests, `cargo test`, `cargo clippy`) before starting the next.

### Phase 1: Engine plus ER
- Write `layered.rs` (sections 4 and 5), `mod layered;` in `lib.rs`.
- Wire it into `er.rs`.
- Add the tests from section 8.

### Phase 2: Class
- Wire into `class.rs`.
- Separate bug found in this file: the relation model only stores `dashed`, so inheritance, composition and aggregation look identical. Add a relation-kind field to the relation struct (extends, composition, aggregation, association, dependency, realization) and draw the matching end marker (hollow triangle, filled diamond, hollow diamond, open arrow). Do this after the layout works.

### Phase 3: State and component
- Wire into `state.rs` and `component.rs`, flat diagrams only (no nesting yet).
- In `state.rs`, also fix the parser: a line like `state Foo {` currently puts the brace into the state name. Parse it properly (composite states come in Phase 4).

### Phase 4: Compound nodes (packages, composite states)
Use the simple **recursive** approach:
1. Lay out the contents of each cluster on their own first (call `layout` on the inner nodes and edges).
2. The result's `width` and `height` plus a title bar and padding become the size of one `LayoutNode` in the outer layout.
3. After the outer layout, translate the inner results into place.
4. Edges that cross a cluster boundary attach to the cluster's box edge, not to the inner node (a known limitation; document it).

### Phase 5 (separate from the shared engine)
- **Mindmap:** tree layout. Compute each subtree's height bottom-up, stack children vertically, center each parent on its children. About 100 lines.
- **Activity:** structured flow. Each block (action, if/else, while, fork) returns a bounding box and its connection points, and parent blocks compose child boxes. This also needs parser changes (the current parser flattens `if`/`else`). Treat it as its own task.

Do not touch `sequence.rs`, `gantt.rs` or `data.rs`.

---

## 8. Required tests

Put unit tests next to the code (`#[cfg(test)]` in `layered.rs`) and diagram-level tests with the renderers.

Engine tests:
1. Empty graph returns without panic and with sane width/height.
2. Single node.
3. Chain A->B->C: layers strictly increase, same x center (approximately).
4. Diamond A->B, A->C, B->D, C->D: B and C share a layer, D is below both.
5. Cycle A->B->C->A: no panic, every edge has a route of at least 2 points, and the reversed edge's route starts at its `from` node.
6. Self-loop produces a route with at least 3 points.
7. Two parallel edges A->B have different routes.
8. Long edge A->D skipping layers gets intermediate points.
9. Labeled edge: `label_center` is `Some`, and the label box does not overlap any node box.
10. Disconnected graph: both components are drawn, no node boxes overlap.
11. **No overlap:** for a random-looking fixed graph of about 30 nodes, assert that no two node rectangles in the same layer overlap.
12. **Determinism:** run `layout` twice on the same input (and for the diagram renderers, render twice) and assert the results are identical (`format!("{:?}")` equality for the layout, string equality for SVG).
13. **Stability:** in the 30-node graph, adding one leaf node at the end must not change the relative order of the existing nodes within any layer.
14. `LeftToRight` gives the mirrored axis result of `TopToBottom` (x and y roles swapped).
15. No output coordinate is NaN or infinite, even for zero-size or huge inputs.

Renderer tests (for each wired diagram type):
- Renders a 10-to-20 node example without panicking.
- Output starts with `<svg` and is well-formed (matching tags).
- Output contains every node's label text.
- Output is identical across two runs.

---

## 9. Definition of done (per phase)

- `cargo build`, `cargo test`, `cargo clippy -- -D warnings` and `cargo fmt --check` all pass.
- No new dependencies.
- All existing tests still pass.
- The example diagrams in `examples/` for the affected type still render, and the output no longer has text overlapping lines or text outside boxes.
- Rendering the same input twice yields byte-identical output.
- Click-to-source behavior is unchanged.

---

## 10. Common mistakes to avoid

- Using a `HashMap` for node lookup and then iterating it. Use a `Vec` or `BTreeMap`.
- Recursive DFS (stack overflow on deep graphs). Use an explicit stack.
- Sorting with an unstable sort or without a tie-break. Always break ties by original index.
- Letting layout sizes and drawing sizes disagree. Measure text once and use that number in both.
- Forgetting to flip a reversed edge back, which makes arrows point the wrong way.
- Forgetting the self-loop width reservation, which makes the loop overlap the neighbor.
- Using `f64` equality or epsilon-based early exits in loops (breaks determinism). Use fixed counts.
- Rewriting the parsers. For Phases 1 and 2 only the layout and drawing code changes.
- Doing several phases in one change. Keep each phase reviewable on its own.

---

## 11. Rough size expectations

| Piece | Lines (approx.) |
|---|---|
| `layered.rs` core (Steps 0-7) | 550-650 |
| Tests for the engine | about 150 |
| ER adapter | 40-60 |
| Class adapter (plus relation kinds) | 60-80 |
| State adapter (plus parser fix) | 60-80 |
| Component adapter | 60-80 |
| Compound nodes (Phase 4) | 300-500 |
| Mindmap tree layout | 80-120 |
| Activity rewrite | 400-600 |

If your implementation is wildly larger than this, you are probably over-engineering. Ask the maintainer before adding scope.
