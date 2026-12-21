# puml-rs

[![CI](https://github.com/HenrikNilsson/puml-rs-renderer/actions/workflows/ci.yml/badge.svg)](https://github.com/HenrikNilsson/puml-rs-renderer/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-edition%202024-orange.svg)](https://www.rust-lang.org/)

Zero-dependency, pure-Rust PlantUML to resvg-safe SVG renderer designed for native integration in editors like [Zed](https://github.com/zed-industries/zed).

## Supported Diagram Families

- **Sequence** (`@startuml`): participants/actors/databases/collections with aliases, message arrows (`->`, `-->`, `->>`, `-->>`, `<-`, `<--`, `<<-`, `-x`, `--x`, `<->`), self-messages, `note left/right/over`, frames (`alt`/`else`/`opt`/`loop`/`par`/`break`/`critical`/`group`/`end`)
- **Class** (`@startuml`): `class`, `interface`, `enum`, `abstract class`, fields/methods blocks, relations (`--`, `-->`, `..>`, `<|--`, `--|>`, `..|>`, `<|..`, `*--`, `o--`)
- **State** (`@startuml`): `[*]`, `state ... as ...`, transitions (`-->`), minimal composite state blocks (`state "Name" as S { ... }`)
- **Activity** (`@startuml`): `start`, `:action;`, `if (...) then (...)` / `else`, `endif`, `stop`/`end`
- **Component / Deployment / Use Case / Object** (`@startuml`): `component`, `node`, `cloud`, `database`, `actor`, `usecase`, `object`, labeled edges
- **Entity-Relationship (ER)** (`@startuml`): `entity { ... }`, cardinality relations (`||--o{`, `}|..|{`, etc.)
- **Mindmap & WBS** (`@startmindmap`, `@startwbs`): indented `*` hierarchy
- **Gantt** (`@startgantt`): tasks, `lasts N days`, `starts at [Task]'s end`
- **JSON & YAML** (`@startjson`, `@startyaml`): nested object/array visualization

Common `@startuml` directives like `title`, `skinparam`, and `hide` are accepted/ignored where applicable.

## Usage

```rust
use puml_rs::{render_to_svg, DiagramTheme};

let source = r#"
@startuml
Alice -> Bob: Hello
Bob --> Alice: Hi!
@enduml
"#;

let svg = render_to_svg(source, &DiagramTheme::default(), None)?;
# Ok::<(), puml_rs::RenderError>(())
```

To use a host editor's text measurement (such as GPUI's `SvgRenderer`), pass `Some(&measure_fn)` as the third argument to `render_to_svg`.

### Editor integration API (additive)

For editor integrations (e.g. Zed), `render_with_report` returns SVG plus metadata:

```rust
use puml_rs::{render_with_report, DiagramTheme};

let report = render_with_report("@startuml\nAlice -> Bob: Hi\n@enduml", &DiagramTheme::default(), None)?;
// report.svg
// report.diagram_kind
// report.warnings
// report.elements (stable IDs/kind/label/source line/bounds)
// report.view_box (SVG user-coordinate size for scaling bounds to display pixels)
# Ok::<(), puml_rs::RenderError>(())
```

Each reported element with bounds also emits matching `data-puml-id`, `data-puml-kind`, and (when known) `data-puml-line` attributes on its primary SVG shape. Element metadata is populated for sequence, class, state, component/usecase/object, ER, and activity diagrams; mindmap, gantt, and data diagrams currently return no elements.

`render_to_svg` remains unchanged.

## Examples

See [`examples/all_diagrams.md`](examples/all_diagrams.md) for a ready-to-preview showcase covering supported diagram families.

## Development

```bash
cargo test
cargo fmt --check
cargo clippy --all-targets -- -D warnings
```

## License

Licensed under the [MIT License](LICENSE).
