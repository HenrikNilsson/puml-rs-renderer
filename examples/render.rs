use puml_rs::{DiagramTheme, render_to_svg};
use std::io::Read;

fn main() {
    let source = if let Some(path) = std::env::args().nth(1) {
        if path == "-" {
            let mut buf = String::new();
            std::io::stdin()
                .read_to_string(&mut buf)
                .expect("read stdin");
            buf
        } else {
            std::fs::read_to_string(&path).expect("read source file")
        }
    } else {
        eprintln!("Usage: cargo run --example render -- <input.puml>");
        eprintln!("  Reads PlantUML source, writes SVG to stdout.");
        std::process::exit(1);
    };

    match render_to_svg(&source, &DiagramTheme::default(), None) {
        Ok(svg) => print!("{}", svg),
        Err(e) => {
            eprintln!("Error: {}", e);
            std::process::exit(1);
        }
    }
}
