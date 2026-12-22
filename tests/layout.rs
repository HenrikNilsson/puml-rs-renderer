use puml_rs::{DiagramKind, DiagramTheme, render_with_report};

fn assert_matching_tags(svg: &str) {
    let bytes = svg.as_bytes();
    let mut i = 0;
    let mut stack: Vec<&str> = Vec::new();

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        i += 1;
        let closing = i < bytes.len() && bytes[i] == b'/';
        if closing {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
            i += 1;
        }
        assert!(i > name_start, "malformed tag in SVG: {svg}");
        let name = &svg[name_start..i];

        let mut self_closing = false;
        while i < bytes.len() && bytes[i] != b'>' {
            if bytes[i] == b'/' && bytes.get(i + 1).is_some_and(|b| *b == b'>') {
                self_closing = true;
            }
            i += 1;
        }
        assert!(i < bytes.len(), "unterminated tag in SVG: {svg}");
        i += 1;

        if closing {
            let opened = stack.pop();
            assert_eq!(opened, Some(name), "mismatched closing tag </{name}>");
        } else if !self_closing {
            stack.push(name);
        }
    }

    assert!(stack.is_empty(), "unclosed tags: {stack:?}");
}

fn er_source(direction: bool) -> String {
    let mut source = String::from("@startuml\ntitle Inventory\n");
    for i in 0..12 {
        source.push_str(&format!("entity E{i} {{\nid{i}: Int\n}}\n"));
    }
    for i in 0..11 {
        source.push_str(&format!("E{i} ||--o{{ E{} : rel{i}\n", i + 1));
    }
    if direction {
        source.push_str("left to right direction\n");
    }
    source.push_str("@enduml");
    source
}

#[test]
fn er_large_diagram_renders_deterministically() {
    let source = er_source(false);
    let theme = DiagramTheme::default();

    let first = render_with_report(&source, &theme, None).expect("render ER diagram");
    let second = render_with_report(&source, &theme, None).expect("render ER diagram");

    assert_eq!(first.diagram_kind, DiagramKind::Er);
    assert!(first.svg.starts_with("<svg"));
    assert!(first.svg.ends_with("</svg>\n"));
    assert_matching_tags(&first.svg);
    assert_eq!(first.svg, second.svg);
    assert!(!first.svg.contains("NaN"));
    assert!(!first.svg.contains("inf"));

    for i in 0..12 {
        let name = format!("E{i}");
        assert!(
            first.svg.contains(&format!(">{name}</text>")),
            "missing entity label {name}"
        );
        let attr = format!("id{i}: Int");
        assert!(
            first.svg.contains(&format!(">{attr}</text>")),
            "missing attribute label {attr}"
        );
    }
    for i in 0..11 {
        let label = format!("rel{i}");
        assert!(first.svg.contains(&format!(">{label}</text>")));
    }

    let entities = first
        .elements
        .iter()
        .filter(|element| element.kind == "entity")
        .count();
    let relations = first
        .elements
        .iter()
        .filter(|element| element.kind == "relation")
        .count();
    assert_eq!(entities, 12);
    assert_eq!(relations, 11);
    assert!(
        first
            .elements
            .iter()
            .all(|element| element.bounds.is_some())
    );
}

#[test]
fn er_left_to_right_direction_is_used() {
    let theme = DiagramTheme::default();
    let top_to_bottom = render_with_report(&er_source(false), &theme, None)
        .expect("render top-to-bottom ER diagram");
    let left_to_right = render_with_report(&er_source(true), &theme, None)
        .expect("render left-to-right ER diagram");

    assert_matching_tags(&left_to_right.svg);
    assert_eq!(left_to_right.svg, {
        let again = render_with_report(&er_source(true), &theme, None)
            .expect("render left-to-right ER diagram");
        again.svg
    });
    assert_ne!(top_to_bottom.svg, left_to_right.svg);
    assert!(left_to_right.view_box.is_some());
}

fn class_source(direction: bool) -> String {
    let mut source = String::from("@startuml\ntitle Relations\n");
    for i in 0..12 {
        source.push_str(&format!(
            "class C{i} {{\n+field{i}: Int\n+method{i}()\n}}\n"
        ));
    }
    source.push_str("C0 <|-- C1 : extends\n");
    source.push_str("C1 --|> C0 : extends_end\n");
    source.push_str("C2 *-- C3 : composition\n");
    source.push_str("C4 o-- C5 : aggregation\n");
    source.push_str("C6 --> C7 : association\n");
    source.push_str("C8 ..> C9 : dependency\n");
    source.push_str("C10 ..|> C11 : realization\n");
    if direction {
        source.push_str("left to right direction\n");
    }
    source.push_str("@enduml");
    source
}

#[test]
fn class_large_diagram_renders_relation_kinds_deterministically() {
    let source = class_source(false);
    let theme = DiagramTheme::default();

    let first = render_with_report(&source, &theme, None).expect("render class diagram");
    let second = render_with_report(&source, &theme, None).expect("render class diagram");

    assert_eq!(first.diagram_kind, DiagramKind::Class);
    assert!(first.svg.starts_with("<svg"));
    assert_matching_tags(&first.svg);
    assert_eq!(first.svg, second.svg);
    assert!(!first.svg.contains("NaN"));
    assert!(!first.svg.contains("inf"));

    for i in 0..12 {
        assert!(first.svg.contains(&format!(">C{i}</text>")));
        assert!(first.svg.contains(&format!(">+field{i}: Int</text>")));
        assert!(first.svg.contains(&format!(">+method{i}()</text>")));
    }
    for label in [
        "extends",
        "extends_end",
        "composition",
        "aggregation",
        "association",
        "dependency",
        "realization",
    ] {
        assert!(
            first.svg.contains(&format!(">{label}</text>")),
            "missing relation label {label}"
        );
    }

    assert!(
        first
            .svg
            .contains(r#"marker-start="url(#puml-class-triangle)""#)
    );
    assert!(
        first
            .svg
            .contains(r#"marker-start="url(#puml-class-diamond-filled)""#)
    );
    assert!(
        first
            .svg
            .contains(r#"marker-start="url(#puml-class-diamond-open)""#)
    );
    assert!(
        first
            .svg
            .contains(r#"marker-end="url(#puml-class-triangle)""#)
    );
    assert!(
        first
            .svg
            .contains(r#"marker-end="url(#puml-class-arrow-open)""#)
    );
    assert_eq!(first.svg.matches(r#"stroke-dasharray="5 4""#).count(), 2);

    assert_eq!(
        first
            .elements
            .iter()
            .filter(|element| element.kind == "class")
            .count(),
        12
    );
    assert_eq!(
        first
            .elements
            .iter()
            .filter(|element| element.kind == "relation")
            .count(),
        7
    );
}

#[test]
fn class_left_to_right_direction_is_used() {
    let theme = DiagramTheme::default();
    let top_to_bottom = render_with_report(&class_source(false), &theme, None)
        .expect("render top-to-bottom class diagram");
    let left_to_right = render_with_report(&class_source(true), &theme, None)
        .expect("render left-to-right class diagram");

    assert_matching_tags(&left_to_right.svg);
    assert_eq!(left_to_right.svg, {
        let again = render_with_report(&class_source(true), &theme, None)
            .expect("render left-to-right class diagram");
        again.svg
    });
    assert_ne!(top_to_bottom.svg, left_to_right.svg);
    assert!(left_to_right.view_box.is_some());
}

fn state_source(direction: bool) -> String {
    let mut source = String::from("@startuml\ntitle Workflow\n");
    for i in 0..11 {
        source.push_str(&format!("state S{i} {{\n"));
        source.push_str("}\n");
    }
    source.push_str("[*] --> S0\n");
    for i in 0..10 {
        source.push_str(&format!("S{i} --> S{} : step{i}\n", i + 1));
    }
    if direction {
        source.push_str("left to right direction\n");
    }
    source.push_str("@enduml");
    source
}

#[test]
fn state_large_diagram_renders_deterministically() {
    let source = state_source(false);
    let theme = DiagramTheme::default();

    let first = render_with_report(&source, &theme, None).expect("render state diagram");
    let second = render_with_report(&source, &theme, None).expect("render state diagram");

    assert_eq!(first.diagram_kind, DiagramKind::State);
    assert!(first.svg.starts_with("<svg"));
    assert_matching_tags(&first.svg);
    assert_eq!(first.svg, second.svg);
    assert!(!first.svg.contains("NaN"));
    assert!(!first.svg.contains("inf"));
    assert!(!first.svg.contains("S0 {"));

    for i in 0..11 {
        assert!(first.svg.contains(&format!(">S{i}</text>")));
    }
    for i in 0..10 {
        assert!(first.svg.contains(&format!(">step{i}</text>")));
    }
    assert_eq!(
        first
            .elements
            .iter()
            .filter(|element| element.kind == "state")
            .count(),
        12
    );
    assert_eq!(
        first
            .elements
            .iter()
            .filter(|element| element.kind == "transition")
            .count(),
        11
    );
}

#[test]
fn state_composite_header_does_not_enter_state_name() {
    let source = "@startuml\nstate Foo {\n[*] --> Foo\n}\n@enduml";
    let report = render_with_report(source, &DiagramTheme::default(), None).expect("render");
    assert!(report.svg.contains(">Foo</text>"));
    assert!(!report.svg.contains("Foo {"));
    assert!(
        report
            .elements
            .iter()
            .any(|element| element.label.as_deref() == Some("Foo"))
    );
}

#[test]
fn state_left_to_right_direction_is_used() {
    let theme = DiagramTheme::default();
    let top_to_bottom = render_with_report(&state_source(false), &theme, None)
        .expect("render top-to-bottom state diagram");
    let left_to_right = render_with_report(&state_source(true), &theme, None)
        .expect("render left-to-right state diagram");

    assert_matching_tags(&left_to_right.svg);
    assert_eq!(left_to_right.svg, {
        let again = render_with_report(&state_source(true), &theme, None)
            .expect("render left-to-right state diagram");
        again.svg
    });
    assert_ne!(top_to_bottom.svg, left_to_right.svg);
}

fn component_source(direction: bool) -> String {
    let mut source = String::from("@startuml\ntitle Services\n");
    source.push_str("component C0\n");
    source.push_str("usecase U1\n");
    for i in 2..12 {
        if i % 4 == 2 {
            source.push_str(&format!("component [C{i}]\n"));
        } else if i % 4 == 3 {
            source.push_str(&format!("database D{i}\n"));
        } else if i % 4 == 0 {
            source.push_str(&format!("actor A{i}\n"));
        } else {
            source.push_str(&format!("node N{i}\n"));
        }
    }
    let names = [
        "C0", "U1", "C2", "D3", "A4", "N5", "C6", "D7", "A8", "N9", "C10", "D11",
    ];
    for pair in names.windows(2) {
        source.push_str(&format!("{} --> {} : call{}\n", pair[0], pair[1], pair[0]));
    }
    if direction {
        source.push_str("left to right direction\n");
    }
    source.push_str("@enduml");
    source
}

#[test]
fn component_large_diagram_renders_deterministically() {
    let source = component_source(false);
    let theme = DiagramTheme::default();

    let first = render_with_report(&source, &theme, None).expect("render component diagram");
    let second = render_with_report(&source, &theme, None).expect("render component diagram");

    assert_eq!(first.diagram_kind, DiagramKind::Component);
    assert!(first.svg.starts_with("<svg"));
    assert_matching_tags(&first.svg);
    assert_eq!(first.svg, second.svg);
    assert!(!first.svg.contains("NaN"));
    assert!(!first.svg.contains("inf"));

    for label in [
        "C0", "U1", "C2", "D3", "A4", "N5", "C6", "D7", "A8", "N9", "C10", "D11",
    ] {
        assert!(
            first.svg.contains(&format!(">{label}</text>")),
            "missing node label {label}"
        );
    }
    assert_eq!(
        first
            .elements
            .iter()
            .filter(|element| element.kind == "node")
            .count(),
        12
    );
    assert_eq!(
        first
            .elements
            .iter()
            .filter(|element| element.kind == "edge")
            .count(),
        11
    );
}

#[test]
fn component_left_to_right_direction_is_used() {
    let theme = DiagramTheme::default();
    let top_to_bottom = render_with_report(&component_source(false), &theme, None)
        .expect("render top-to-bottom component diagram");
    let left_to_right = render_with_report(&component_source(true), &theme, None)
        .expect("render left-to-right component diagram");

    assert_matching_tags(&left_to_right.svg);
    assert_eq!(left_to_right.svg, {
        let again = render_with_report(&component_source(true), &theme, None)
            .expect("render left-to-right component diagram");
        again.svg
    });
    assert_ne!(top_to_bottom.svg, left_to_right.svg);
}

#[test]
fn class_packages_layout_nested_contents() {
    let source = "@startuml\ntitle Packages\npackage Front {\n  class UI\n  class View\n  UI --> View : renders\n}\npackage Back {\n  class API\n  class DB\n  API --> DB : queries\n}\nView --> API : calls\n@enduml";
    let theme = DiagramTheme::default();

    let first = render_with_report(source, &theme, None).expect("render class packages");
    let second = render_with_report(source, &theme, None).expect("render class packages");

    assert_eq!(first.diagram_kind, DiagramKind::Class);
    assert!(first.svg.starts_with("<svg"));
    assert_matching_tags(&first.svg);
    assert_eq!(first.svg, second.svg);
    assert!(!first.svg.contains("NaN"));
    assert!(!first.svg.contains("inf"));
    for label in [
        "Front", "Back", "UI", "View", "API", "DB", "renders", "queries", "calls",
    ] {
        assert!(
            first.svg.contains(&format!(">{label}</text>")),
            "missing label {label}"
        );
    }
    assert_eq!(
        first
            .elements
            .iter()
            .filter(|element| element.kind == "package")
            .count(),
        2
    );
    assert_eq!(
        first
            .elements
            .iter()
            .filter(|element| element.kind == "class")
            .count(),
        4
    );
    assert_eq!(
        first
            .elements
            .iter()
            .filter(|element| element.kind == "relation")
            .count(),
        3
    );
    assert!(
        first
            .elements
            .iter()
            .any(|element| element.kind == "package" && element.label.as_deref() == Some("Front"))
    );
}

#[test]
fn class_example_still_renders() {
    let source = include_str!("../examples/class.puml");
    let report =
        render_with_report(source, &DiagramTheme::default(), None).expect("render example");
    assert_eq!(report.diagram_kind, DiagramKind::Class);
    assert!(report.svg.starts_with("<svg"));
    assert_matching_tags(&report.svg);
    assert!(!report.svg.contains("NaN"));
    assert!(!report.svg.contains("inf"));
    assert!(report.svg.contains("Repository</text>"));
    assert!(report.svg.contains(">User</text>"));
    assert!(report.svg.contains(">implements</text>"));
}

#[test]
fn state_composite_layout_nests_and_routes_boundary_edges() {
    let source = "@startuml\nstate Outer {\n  [*] --> A\n  A --> B : inner\n}\nstate Done\nOuter --> Done : outer\n@enduml";
    let theme = DiagramTheme::default();

    let first = render_with_report(source, &theme, None).expect("render composite state");
    let second = render_with_report(source, &theme, None).expect("render composite state");

    assert_eq!(first.diagram_kind, DiagramKind::State);
    assert!(first.svg.starts_with("<svg"));
    assert_matching_tags(&first.svg);
    assert_eq!(first.svg, second.svg);
    assert!(!first.svg.contains("NaN"));
    assert!(!first.svg.contains("inf"));
    for label in ["Outer", "A", "B", "Done", "inner", "outer"] {
        assert!(
            first.svg.contains(&format!(">{label}</text>")),
            "missing label {label}"
        );
    }
    assert_eq!(
        first
            .elements
            .iter()
            .filter(|element| element.kind == "state")
            .count(),
        5
    );
    assert_eq!(
        first
            .elements
            .iter()
            .filter(|element| element.kind == "transition")
            .count(),
        3
    );
    assert!(
        first
            .elements
            .iter()
            .any(|element| element.label.as_deref() == Some("Outer"))
    );
}

#[test]
fn state_nested_composites_are_deterministic() {
    let source = "@startuml\nstate Outer {\n  state Inner {\n    X --> Y : deep\n  }\n  Inner --> Z : middle\n}\nstate Fin\nOuter --> Fin : last\n@enduml";
    let theme = DiagramTheme::default();

    let first = render_with_report(source, &theme, None).expect("render nested states");
    let second = render_with_report(source, &theme, None).expect("render nested states");

    assert_eq!(first.svg, second.svg);
    assert_matching_tags(&first.svg);
    for label in [
        "Outer", "Inner", "X", "Y", "Z", "Fin", "deep", "middle", "last",
    ] {
        assert!(
            first.svg.contains(&format!(">{label}</text>")),
            "missing label {label}"
        );
    }
    assert_eq!(
        first
            .elements
            .iter()
            .filter(|element| element.kind == "state")
            .count(),
        6
    );
    assert_eq!(
        first
            .elements
            .iter()
            .filter(|element| element.kind == "transition")
            .count(),
        3
    );
}
