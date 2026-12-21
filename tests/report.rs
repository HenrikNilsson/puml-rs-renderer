use puml_rs::{DiagramKind, DiagramTheme, render_with_report};

#[test]
fn sequence_report_has_elements_and_source_lines() {
    let src = "@startuml\nAlice -> Bob: Hi\nBob --> Alice: Ok\n@enduml";
    let report = render_with_report(src, &DiagramTheme::default(), None).expect("render");
    assert_eq!(report.diagram_kind, DiagramKind::Sequence);
    assert!(report.elements.iter().any(|e| e.kind == "participant"
        && e.label.as_deref() == Some("Alice")
        && e.source_line == Some(2)));
    assert!(report.elements.iter().any(|e| e.kind == "message"
        && e.label.as_deref() == Some("Hi")
        && e.source_line == Some(2)));
}

#[test]
fn class_report_has_elements() {
    let src = "@startuml\nclass User {\n+name: String\n}\nUser --> Role\n@enduml";
    let report = render_with_report(src, &DiagramTheme::default(), None).expect("render");
    assert_eq!(report.diagram_kind, DiagramKind::Class);
    let kinds: Vec<_> = report
        .elements
        .iter()
        .map(|e| (e.kind.clone(), e.label.clone(), e.source_line))
        .collect();
    assert!(
        report.elements.iter().any(|e| e.kind == "class"
            && e.label.as_deref() == Some("User")
            && e.source_line == Some(2)),
        "elements={:?}",
        kinds
    );
    assert!(
        report
            .elements
            .iter()
            .any(|e| e.kind == "relation" && e.source_line == Some(5))
    );
}

#[test]
fn state_report_has_elements() {
    let src = "@startuml\n[*] --> Idle\nIdle --> Running : go\n@enduml";
    let report = render_with_report(src, &DiagramTheme::default(), None).expect("render");
    assert_eq!(report.diagram_kind, DiagramKind::State);
    assert!(
        report
            .elements
            .iter()
            .any(|e| e.kind == "state" && e.label.as_deref() == Some("Idle"))
    );
    assert!(report.elements.iter().any(|e| e.kind == "transition"
        && e.label.as_deref() == Some("go")
        && e.source_line == Some(3)));
}

#[test]
fn component_report_has_elements() {
    let src = "@startuml\ncomponent API\n[Client] --> API : calls\n@enduml";
    let report = render_with_report(src, &DiagramTheme::default(), None).expect("render");
    assert_eq!(report.diagram_kind, DiagramKind::Component);
    assert!(report.elements.iter().any(|e| e.kind == "node"
        && e.label.as_deref() == Some("API")
        && e.source_line == Some(2)));
    assert!(report.elements.iter().any(|e| e.kind == "edge"
        && e.label.as_deref() == Some("calls")
        && e.source_line == Some(3)));
}

#[test]
fn er_report_has_elements() {
    let src = "@startuml\nentity User {\nid: int\n}\nUser ||--o{ Post : has\n@enduml";
    let report = render_with_report(src, &DiagramTheme::default(), None).expect("render");
    assert_eq!(report.diagram_kind, DiagramKind::Er);
    assert!(
        report
            .elements
            .iter()
            .any(|e| e.kind == "entity" && e.label.as_deref() == Some("User"))
    );
    assert!(
        report
            .elements
            .iter()
            .any(|e| e.kind == "relation" && e.label.as_deref() == Some("has"))
    );
}

#[test]
fn report_elements_have_bounds_and_matching_svg_attrs() {
    let cases = [
        (
            "@startuml\nAlice -> Bob: Hi\nnote right of Alice: remember\n@enduml",
            DiagramKind::Sequence,
        ),
        (
            "@startuml\nclass User {\n+name: String\n}\nUser --> Role\n@enduml",
            DiagramKind::Class,
        ),
        (
            "@startuml\n[*] --> Idle\nIdle --> Running : go\n@enduml",
            DiagramKind::State,
        ),
        (
            "@startuml\ncomponent API\n[Client] --> API : calls\n@enduml",
            DiagramKind::Component,
        ),
        (
            "@startuml\nentity User {\nid: int\n}\nUser ||--o{ Post : has\n@enduml",
            DiagramKind::Er,
        ),
        (
            "@startuml\nstart\n:open file;\nif (valid?) then (yes)\nstop\n@enduml",
            DiagramKind::Activity,
        ),
    ];

    for (source, kind) in cases {
        let report = render_with_report(source, &DiagramTheme::default(), None).expect("render");
        assert_eq!(report.diagram_kind, kind, "source={source}");
        assert!(!report.elements.is_empty(), "source={source}");
        let view_box = report.view_box.expect("view box");
        assert!(view_box.width > 0.0 && view_box.height > 0.0);

        for element in &report.elements {
            let bounds = element
                .bounds
                .unwrap_or_else(|| panic!("missing bounds for {:?} in {source}", element.id));
            assert!(
                bounds.width > 0.0 && bounds.height > 0.0,
                "bounds={bounds:?}"
            );
            assert!(
                report
                    .svg
                    .contains(&format!("data-puml-id=\"{}\"", element.id)),
                "missing id attr for {} in source={source}",
                element.id
            );
            assert!(
                report
                    .svg
                    .contains(&format!("data-puml-kind=\"{}\"", element.kind)),
                "missing kind attr for {} in source={source}",
                element.kind
            );
            if let Some(line) = element.source_line {
                assert!(
                    report.svg.contains(&format!("data-puml-line=\"{line}\"")),
                    "missing line attr {line} in source={source}"
                );
            }
        }
    }
}

#[test]
fn report_warns_about_ignored_autonumber() {
    let src = "@startuml\nautonumber\nAlice -> Bob: Hi\n@enduml";
    let report = render_with_report(src, &DiagramTheme::default(), None).expect("render");
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.source_line == Some(2) && w.message.contains("autonumber")),
        "warnings={:?}",
        report.warnings
    );
}
