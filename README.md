# puml-rs

[![CI](https://github.com/HenrikNilsson/puml-rs-renderer/actions/workflows/ci.yml/badge.svg)](https://github.com/HenrikNilsson/puml-rs-renderer/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-edition%202024-orange.svg)](https://www.rust-lang.org/)

Zero-dependency, pure-Rust PlantUML to resvg-safe SVG renderer designed for native integration in editors like [Zed](https://github.com/zed-industries/zed).

## Supported Diagram Families

- **Sequence** (`@startuml`, participants, actors, databases, aliases, `->`, `-->`, `<-`, `<--`, self-messages, `note left/right/over`, `alt`/`else`/`opt`/`loop`/`end`)
- **Class** (`class`, `interface`, `enum`, `abstract class`, fields, methods, relations)
- **State** (`[*]`, `state ... as ...`, transitions)
- **Activity** (`start`, `:action;`, `if (...)`, `else`, `endif`, `stop`)
- **Component / Deployment / Use Case / Object** (`component`, `node`, `cloud`, `usecase`, `object`, edges)
- **Entity-Relationship (ER)** (`entity`, cardinality relations)
- **Mindmap & WBS** (`@startmindmap`, `@startwbs`)
- **Gantt** (`@startgantt`, `lasts N days`, `starts at [...]`)
- **JSON & YAML** (`@startjson`, `@startyaml`)

## Usage

```rust
use puml_rs::{DiagramTheme, render_to_svg};

let source = r#"
@startuml
Alice -> Bob: Hello
Bob --> Alice: Hi!
@enduml
"#;

let svg = render_to_svg(source, &DiagramTheme::default(), None)?;
```

To use a host editor's text measurement (such as GPUI's `SvgRenderer`), pass `Some(&measure_fn)` as the third argument to `render_to_svg`.

## Examples

See [`examples/all_diagrams.md`](examples/all_diagrams.md) for a ready-to-preview showcase covering all supported diagram families.

## Development

```bash
cargo test
cargo fmt --check
cargo clippy --all-targets -- -D warnings
```

## License

Licensed under the [MIT License](LICENSE).
