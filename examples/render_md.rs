use puml_rs::{DiagramTheme, render_to_svg};
use std::fs;

fn main() {
    let path = std::env::args().nth(1).unwrap_or_else(|| {
        eprintln!("Usage: cargo run --example render_md -- <file.md>");
        std::process::exit(1);
    });
    let source = fs::read_to_string(&path).expect("read markdown file");

    // Extract fenced code blocks: ```plantuml / ```puml / ```mermaid
    let mut blocks: Vec<(usize, String)> = Vec::new();
    let mut in_block = false;
    let mut block_start = 0;
    let mut buf = String::new();
    let lines: Vec<&str> = source.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim();
        if line.starts_with("```") {
            if !in_block {
                let lang = line.trim_start_matches('`').trim();
                if lang == "plantuml" || lang == "puml" || lang == "mermaid" {
                    in_block = true;
                    block_start = i + 1;
                    buf.clear();
                }
            } else if in_block {
                blocks.push((block_start + 1, buf.clone()));
                in_block = false;
            }
        } else if in_block {
            if !buf.is_empty() {
                buf.push('\n');
            }
            buf.push_str(lines[i]);
        }
        i += 1;
    }

    if blocks.is_empty() {
        eprintln!("No plantuml/puml/mermaid blocks found in {}", path);
        std::process::exit(1);
    }

    let base = path.trim_end_matches(".md").trim_end_matches(".markdown");
    for (idx, (line_no, block)) in blocks.iter().enumerate() {
        match render_to_svg(block, &DiagramTheme::default(), None) {
            Ok(svg) => {
                let out = format!("{}_{}.svg", base, idx + 1);
                fs::write(&out, &svg).expect("write svg");
                eprintln!("Rendered diagram {} (line {}) -> {}", idx + 1, line_no, out);
            }
            Err(e) => eprintln!("Diagram {} (line {}) failed: {}", idx + 1, line_no, e),
        }
    }
}
