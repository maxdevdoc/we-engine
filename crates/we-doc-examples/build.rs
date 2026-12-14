//! Extracts the Rust examples from the agent docs into `$OUT_DIR/examples.rs`, one module per block.
//! Rules (docs/agent-guide.md, "Examples are tests"): every ```rust block in llms.txt and docs/agent-guide.md is a
//! complete file (its own `use we::prelude::*;`, items, usually `fn main`) and must compile; ```rust,ignore
//! blocks are skipped. The `we new` template (crates/we/template/src/main.rs) is compiled the same way.
use std::fmt::Write as _;
use std::path::Path;

const DOCS: &[&str] = &["llms.txt", "docs/agent-guide.md"];
const TEMPLATE: &str = "crates/we/template/src/main.rs";

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut out = String::new();
    let mut n = 0;
    for doc in DOCS {
        let path = root.join(doc);
        println!("cargo:rerun-if-changed={}", path.display());
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{doc}: {e}"));
        let mut block: Option<(usize, String)> = None;
        for (i, line) in text.lines().enumerate() {
            let t = line.trim_start();
            match &mut block {
                None => {
                    if let Some(info) = t.strip_prefix("```") {
                        let tags: Vec<&str> = info.split(',').map(str::trim).collect();
                        if tags.first() == Some(&"rust") && !tags.contains(&"ignore") {
                            block = Some((i + 2, String::new()));
                        }
                    }
                }
                Some((start, code)) => {
                    if t.starts_with("```") {
                        let name = format!("{}_{}", doc.replace(['/', '.', '-'], "_"), start);
                        writeln!(out, "/// {doc}:{start}\n#[allow(dead_code, unused_imports, unused_variables, unused_mut, clippy::all)]\npub mod {name} {{\n// {doc}:{start}\n{code}}}\n").unwrap();
                        n += 1;
                        block = None;
                    } else {
                        code.push_str(line);
                        code.push('\n');
                    }
                }
            }
        }
        assert!(block.is_none(), "{doc}: unterminated ```rust block");
    }
    let tpath = root.join(TEMPLATE);
    println!("cargo:rerun-if-changed={}", tpath.display());
    let template = std::fs::read_to_string(&tpath).unwrap().replace("{{title}}", "Doc Example");
    // inner `//!` doc comments are only allowed at the top of a module: turn them into plain comments
    let template = template.replace("//!", "//");
    writeln!(out, "#[allow(dead_code, clippy::all)]\npub mod we_new_template {{\n{template}}}\n").unwrap();
    writeln!(out, "pub const DOC_EXAMPLES: usize = {n};").unwrap();
    std::fs::write(Path::new(&std::env::var("OUT_DIR").unwrap()).join("examples.rs"), out).unwrap();
}
