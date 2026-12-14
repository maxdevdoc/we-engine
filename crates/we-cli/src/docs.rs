//! `we docs [--check]`: generates `llms-full.txt` (goal C9: one file a model reads whole, <= 60k tokens) from
//! llms.txt, docs/agent-guide.md, the `we::prelude` API (names, doc comments, signatures, pub fields and
//! inherent methods, read from the sources), docs/errors.md and docs/formats/*.md.
//! `--check` (CI) fails with WE-0112 when the committed file differs from what the sources produce now.

use crate::errors::{WeError, WeResult};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// C9: llms.txt + llms-full.txt <= 60k tokens. Estimated as chars / 4.
pub const TOKEN_BUDGET: usize = 60_000;
pub const OUT: &str = "llms-full.txt";

/// Where the facade's own items are defined (searched in this order).
const SRC_DIRS: &[&str] = &[
    "crates/we/src",
    "crates/we-physics/src",
    "crates/we-probes/src",
    "crates/we-clusters-bevy/src",
    "crates/we-light/src",
    "crates/we-quality/src",
];

pub fn tokens(s: &str) -> usize {
    s.chars().count().div_ceil(4)
}

fn read(root: &Path, rel: &str) -> WeResult<String> {
    std::fs::read_to_string(root.join(rel))
        .map_err(|e| WeError::new("WE-0107", format!("we docs: cannot read {rel}: {e} (run at the engine checkout)")))
}

/// One `pub use` group of the prelude.
struct Group {
    section: String,
    /// true: defined in the engine (doc + signatures extracted); false: Bevy re-export (names only).
    ours: bool,
    cfg: Option<String>,
    /// `use` path (`bevy::light`).
    path: String,
    names: Vec<String>,
}

fn prelude_groups(src: &str) -> Vec<Group> {
    let mut out = vec![];
    let (mut section, mut cfg, mut buf, mut in_use) = (String::new(), None::<String>, String::new(), false);
    for line in src.lines() {
        let t = line.trim();
        if let Some(s) = t.strip_prefix("// ---") {
            section = s.trim().trim_end_matches('-').trim().to_string();
            continue;
        }
        if t.starts_with("#[cfg(") {
            cfg = Some(t.trim_start_matches("#[").trim_end_matches(']').to_string());
            continue;
        }
        let l = t.split("//").next().unwrap_or("").trim();
        if l.starts_with("pub use ") {
            in_use = true;
            buf.clear();
        }
        if !in_use {
            continue;
        }
        buf.push_str(l);
        buf.push(' ');
        if l.ends_with(';') {
            in_use = false;
            let body = buf.trim().trim_start_matches("pub use ").trim_end_matches(';').trim().to_string();
            let (path, list) = match (body.find('{'), body.rfind('}')) {
                (Some(a), Some(b)) => (body[..a].to_string(), body[a + 1..b].to_string()),
                _ => (body.clone(), body.rsplit("::").next().unwrap_or(&body).to_string()),
            };
            let ours = path.starts_with("crate::") || path.starts_with("we_");
            let names = list.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            out.push(Group { section: section.clone(), ours, cfg: cfg.take(), path: path.trim_end_matches("::").to_string(), names });
        }
    }
    out
}

/// Strips string literals and `//` comments (for brace counting).
fn code_part(line: &str) -> String {
    let mut out = String::new();
    let mut in_str = false;
    let mut prev = ' ';
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if in_str {
            if c == '"' && prev != '\\' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
        } else if c == '/' && chars.peek() == Some(&'/') {
            break;
        } else if c == '\'' && matches!(chars.peek(), Some('{' | '}' | '"')) {
            // a char literal of a brace or quote: skip it
            chars.next();
        } else {
            out.push(c);
        }
        prev = c;
    }
    out
}

fn depth_delta(line: &str) -> i32 {
    let c = code_part(line);
    c.matches('{').count() as i32 - c.matches('}').count() as i32
}

/// Doc comments and derives directly above line `i`.
fn leading_docs(lines: &[&str], i: usize) -> Vec<String> {
    let mut v = vec![];
    let mut j = i;
    while j > 0 {
        j -= 1;
        let t = lines[j].trim();
        if t.starts_with("///") || t.starts_with("#[derive") {
            v.push(t.to_string());
        } else if t.starts_with("#[") {
            continue;
        } else {
            break;
        }
    }
    v.reverse();
    v
}

fn ident_after<'a>(t: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = t.strip_prefix(prefix)?;
    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
    Some(&rest[..end])
}

const KINDS: &[&str] = &["pub struct ", "pub enum ", "pub fn ", "pub trait ", "pub type ", "pub const "];

/// Signature of a fn starting at line `i` (up to its body), as `...;`.
fn fn_sig(lines: &[&str], i: usize) -> (String, usize) {
    let mut sig = String::new();
    let mut j = i;
    loop {
        let t = lines[j].trim();
        let c = code_part(t);
        if let Some(p) = c.find('{').filter(|_| !c.trim_end().ends_with(';') || c.contains("where")) {
            sig.push_str(c[..p].trim_end());
            break;
        }
        sig.push_str(c.trim_end());
        if c.trim_end().ends_with(';') || j + 1 >= lines.len() {
            break;
        }
        sig.push(' ');
        j += 1;
    }
    let sig = sig.replace("(mut self", "(self").replace("( ", "(").replace(", )", ")").replace(",)", ")");
    (format!("{};", sig.trim_end_matches(';').trim_end()), j)
}

/// The definition of `name` at line `i`: docs + declaration (pub fields only for structs).
fn definition(lines: &[&str], i: usize) -> String {
    let mut out: Vec<String> = leading_docs(lines, i);
    let t = lines[i].trim();
    if t.starts_with("pub fn ") {
        out.push(fn_sig(lines, i).0);
        return out.join("\n");
    }
    if t.starts_with("pub const ") {
        out.push(format!("{};", code_part(t).split('=').next().unwrap_or(t).trim_end()));
        return out.join("\n");
    }
    out.push(t.to_string());
    let mut depth = depth_delta(t);
    if depth <= 0 {
        return out.join("\n");
    }
    let is_struct = t.starts_with("pub struct ");
    let header = out.len() - 1;
    let mut docs: Vec<String> = vec![];
    let mut j = i + 1;
    while j < lines.len() && depth > 0 {
        let raw = lines[j];
        let tt = raw.trim();
        let d = depth_delta(raw);
        if depth + d <= 0 {
            if is_struct && out.len() == header + 1 {
                out.last_mut().unwrap().push_str(" /* private fields */ }");
            } else {
                out.push("}".into());
            }
            break;
        }
        if depth == 1 {
            if tt.starts_with("///") {
                docs.push(format!("    {tt}"));
            } else if tt.starts_with("//") || tt.starts_with("#[") || tt.is_empty() {
            } else {
                if !is_struct || tt.starts_with("pub ") {
                    out.append(&mut docs);
                    out.push(format!("    {tt}"));
                }
                docs.clear();
            }
        } else if !is_struct {
            out.push(format!("    {tt}"));
        }
        depth += d;
        j += 1;
    }
    out.join("\n")
}

/// `impl Name { pub fn ... }` blocks: method/const docs + signatures; `impl Trait for Name`: trait names.
fn impls(lines: &[&str], name: &str) -> (Vec<String>, Vec<String>) {
    let (mut methods, mut traits) = (vec![], vec![]);
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim();
        if !t.starts_with("impl") || lines[i].starts_with(' ') {
            i += 1;
            continue;
        }
        let head = code_part(t);
        let head = head.trim_end_matches('{').trim();
        // drop `impl<...>` generics
        let mut rest = head.trim_start_matches("impl").trim_start();
        if rest.starts_with('<') {
            let mut d = 0;
            let mut cut = 0;
            for (k, c) in rest.char_indices() {
                match c {
                    '<' => d += 1,
                    '>' => {
                        d -= 1;
                        if d == 0 {
                            cut = k + 1;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            rest = rest[cut..].trim_start();
        }
        let ty_of = |s: &str| -> String {
            s.split(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or("").to_string()
        };
        if let Some((tr, ty)) = rest.split_once(" for ") {
            if ty_of(ty.trim()) == name {
                let tr = tr.trim().to_string();
                if !traits.contains(&tr) {
                    traits.push(tr);
                }
            }
            i += 1;
            continue;
        }
        if ty_of(rest) != name {
            i += 1;
            continue;
        }
        let mut depth = depth_delta(lines[i]);
        let mut j = i + 1;
        while j < lines.len() && depth > 0 {
            let tt = lines[j].trim();
            if depth == 1 && (tt.starts_with("pub fn ") || tt.starts_with("pub const fn ") || tt.starts_with("pub const ")) {
                let mut item: Vec<String> = leading_docs(lines, j).into_iter().map(|d| format!("    {d}")).collect();
                if tt.starts_with("pub const ") && !tt.starts_with("pub const fn ") {
                    item.push(format!("    {};", code_part(tt).split('=').next().unwrap_or(tt).trim_end()));
                } else {
                    item.push(format!("    {}", fn_sig(lines, j).0));
                }
                methods.push(item.join("\n"));
            }
            depth += depth_delta(lines[j]);
            j += 1;
        }
        i = j;
    }
    (methods, traits)
}

struct SrcFile {
    rel: String,
    text: String,
}

fn rs_files(root: &Path) -> Vec<SrcFile> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        v.sort();
        for p in v {
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|e| e == "rs") {
                out.push(p);
            }
        }
    }
    let mut files = vec![];
    for d in SRC_DIRS {
        let mut ps = vec![];
        walk(&root.join(d), &mut ps);
        for p in ps {
            if let Ok(text) = std::fs::read_to_string(&p) {
                let rel = p.strip_prefix(root).unwrap_or(&p).to_string_lossy().replace('\\', "/");
                files.push(SrcFile { rel, text });
            }
        }
    }
    files
}

/// Top-level definition of `name` in `f` (line index).
fn find_def(f: &SrcFile, name: &str) -> Option<usize> {
    f.text.lines().position(|l| !l.starts_with(' ') && KINDS.iter().any(|k| ident_after(l.trim(), k) == Some(name)))
}

/// File a `use` path points at: `we_light::ocean` -> crates/we-light/src/ocean.rs, `ocean` (in crate `we`) ->
/// crates/we/src/ocean.rs.
fn module_file(root: &Path, krate: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = path.split("::").filter(|p| !p.is_empty()).collect();
    let mut krate = krate.to_string();
    if let Some(first) = parts.first() {
        if *first == "crate" || *first == "self" {
            parts.remove(0);
        } else if first.starts_with("we_") {
            krate = first.replace('_', "-");
            parts.remove(0);
        }
    }
    let dir = format!("crates/{krate}/src");
    let cands = if parts.is_empty() {
        vec![format!("{dir}/lib.rs")]
    } else {
        let m = parts.join("/");
        vec![format!("{dir}/{m}.rs"), format!("{dir}/{m}/mod.rs")]
    };
    cands.into_iter().find(|c| root.join(c).is_file())
}

/// Follows `pub use path::{.., name, ..}` re-exports from crates/we/src/lib.rs to the defining file.
fn resolve(root: &Path, files: &[SrcFile], name: &str) -> Option<(usize, usize)> {
    let mut file = "crates/we/src/lib.rs".to_string();
    for _ in 0..4 {
        let fi = files.iter().position(|f| f.rel == file)?;
        if let Some(i) = find_def(&files[fi], name) {
            return Some((fi, i));
        }
        let krate = file.split('/').nth(1)?.to_string();
        let text = files[fi].text.replace('\n', " ");
        let next = text.split(';').map(str::trim).filter_map(|st| {
            let body = st.rsplit("pub use ").next().filter(|_| st.contains("pub use "))?.trim();
            let (path, list) = match (body.find('{'), body.rfind('}')) {
                (Some(a), Some(b)) => (body[..a].trim_end_matches("::"), &body[a + 1..b]),
                _ => (body.rsplit_once("::")?.0, body.rsplit("::").next()?),
            };
            list.split(',').any(|n| n.trim() == name).then(|| module_file(root, &krate, path)).flatten()
        }).next()?;
        file = next;
    }
    None
}

/// The API reference section for every engine item in the prelude.
fn api_reference(root: &Path) -> WeResult<(String, usize, Vec<String>)> {
    let prelude = read(root, "crates/we/src/prelude.rs")?;
    let groups = prelude_groups(&prelude);
    let files = rs_files(root);
    let mut md = String::new();
    let mut count = 0;
    let mut missing = vec![];
    let mut bevy: Vec<(String, Vec<String>)> = vec![];
    let mut open: Option<String> = None;
    for g in &groups {
        count += g.names.len();
        if !g.ours {
            // a Bevy re-export inside an engine section: label it by its path
            let label = if g.section.starts_with("we:") { format!("`{}`", g.path) } else { g.section.clone() };
            match bevy.iter_mut().find(|(s, _)| *s == label) {
                Some((_, v)) => v.extend(g.names.iter().cloned()),
                None => bevy.push((label, g.names.clone())),
            }
            continue;
        }
        let cfg = g.cfg.as_ref().map(|c| format!(" (`{c}`)")).unwrap_or_default();
        let title = format!("{}{cfg}", g.section);
        if open.as_ref() != Some(&title) {
            if open.is_some() {
                md = md.trim_end().to_string();
                md.push_str("\n```\n");
            }
            md.push_str(&format!("\n### {title}\n\n```rust\n"));
            open = Some(title);
        }
        for name in &g.names {
            let found = resolve(root, &files, name)
                .or_else(|| files.iter().enumerate().find_map(|(fi, f)| find_def(f, name).map(|i| (fi, i))));
            let Some((fi, i)) = found else {
                missing.push(name.clone());
                continue;
            };
            let f = &files[fi];
            let lines: Vec<&str> = f.text.lines().collect();
            md.push_str(&format!("// {}\n", f.rel));
            md.push_str(&definition(&lines, i));
            md.push('\n');
            let (methods, traits) = impls(&lines, name);
            if !methods.is_empty() {
                md.push_str(&format!("impl {name} {{\n{}\n}}\n", methods.join("\n")));
            }
            if !traits.is_empty() {
                md.push_str(&format!("// impl {} for {name}\n", traits.join(", ")));
            }
            md.push('\n');
        }
    }
    if open.is_some() {
        md = md.trim_end().to_string();
        md.push_str("\n```\n");
    }
    md.push_str("\n### Bevy re-exports (docs: docs.rs/bevy/0.20.1; everything else: `we::bevy::…`)\n\n");
    for (s, names) in bevy {
        md.push_str(&format!("- {}: {}\n", s.trim_start_matches("Bevy: "), names.join(", ")));
    }
    Ok((md, count, missing))
}

/// Builds the whole llms-full.txt text.
pub fn generate(root: &Path) -> WeResult<(String, Value)> {
    let llms = read(root, "llms.txt")?;
    let guide = read(root, "docs/agent-guide.md")?;
    let errors = read(root, "docs/errors.md")?;
    let (api, items, missing) = api_reference(root)?;
    if !missing.is_empty() {
        return Err(WeError::new(
            "WE-0112",
            format!("we docs: prelude names without a definition in {SRC_DIRS:?}: {missing:?}"),
        ));
    }
    let mut formats: Vec<PathBuf> = std::fs::read_dir(root.join("docs/formats"))
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "md")).collect())
        .unwrap_or_default();
    formats.sort();

    let shift = |md: &str| -> String {
        // demote headings one level so every source sits under its own `#` part
        let mut in_code = false;
        md.lines()
            .map(|l| {
                if l.starts_with("```") {
                    in_code = !in_code;
                }
                if !in_code && l.starts_with('#') { format!("#{l}") } else { l.to_string() }
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut out = String::new();
    out.push_str("<!-- GENERATED by `we docs` from llms.txt, docs/agent-guide.md, crates/we/src/prelude.rs (+ the item sources),\n");
    out.push_str("     docs/errors.md, docs/formats/*.md. Do not edit: edit those and run `we docs` (CI: `we docs --check`). -->\n\n");
    out.push_str("# Part 1. llms.txt (the map)\n\n");
    out.push_str(&shift(llms.trim()));
    out.push_str("\n\n# Part 2. docs/agent-guide.md (walkthrough)\n\n");
    out.push_str(&shift(guide.trim()));
    out.push_str(&format!(
        "\n\n# Part 3. API: `use we::prelude::*;` ({items} names; generated from the sources)\n\n\
         Engine items with their doc comments, derives, public fields, inherent methods and trait impls.\n\
         Private fields are omitted (build such structs with their constructors or `..default()`).\n"
    ));
    out.push_str(&api);
    out.push_str("\n# Part 4. docs/errors.md (every WE-xxxx code)\n\n");
    out.push_str(&shift(errors.trim()));
    for f in &formats {
        let rel = f.strip_prefix(root).unwrap_or(f).to_string_lossy().replace('\\', "/");
        let text = std::fs::read_to_string(f).unwrap_or_default();
        out.push_str(&format!("\n\n# Part 5. {rel} (file format)\n\n"));
        out.push_str(&shift(text.trim()));
    }
    out.push('\n');
    let full_t = tokens(&out);
    let llms_t = tokens(&llms);
    let info = json!({
        "prelude_items": items,
        "chars": out.chars().count(),
        "tokens_est": full_t,
        "llms_txt_tokens_est": llms_t,
        "budget_tokens": TOKEN_BUDGET,
        "token_estimate": "chars / 4",
    });
    Ok((out, info))
}

/// `we docs [--check]`.
pub fn docs_cmd(root: &Path, check: bool) -> WeResult<Value> {
    let (text, mut info) = generate(root)?;
    let path = root.join(OUT);
    let total = info["tokens_est"].as_u64().unwrap_or(0) as usize;
    if total > TOKEN_BUDGET {
        return Err(WeError::new(
            "WE-0112",
            format!("llms-full.txt would be ~{total} tokens > {TOKEN_BUDGET} (C9): shorten the sources or drop a part"),
        )
        .detail(info));
    }
    if check {
        let current = std::fs::read_to_string(&path).unwrap_or_default();
        if current != text {
            let line = current.lines().zip(text.lines()).position(|(a, b)| a != b).map(|n| n + 1);
            info["first_diff_line"] = json!(line.or(Some(current.lines().count().min(text.lines().count()) + 1)));
            return Err(WeError::new(
                "WE-0112",
                format!("{OUT} is stale: its sources changed; run `we docs` and commit {OUT}"),
            )
            .detail(info));
        }
        info["ok"] = json!(true);
        info["stale"] = json!(false);
        return Ok(info);
    }
    std::fs::write(&path, &text).map_err(|e| WeError::new("WE-0107", format!("cannot write {}: {e}", path.display())))?;
    info["ok"] = json!(true);
    info["written"] = json!(path.display().to_string());
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn generates_within_budget_and_finds_every_item() {
        let (text, info) = generate(&root()).expect("generate");
        assert!(info["tokens_est"].as_u64().unwrap() as usize <= TOKEN_BUDGET, "{info}");
        for name in ["pub struct Atmosphere", "pub fn moonlight", "pub struct ClusterMaterial", "pub struct PhysMaterial", "pub struct Ocean"] {
            assert!(text.contains(name), "{name} missing from the API part");
        }
        assert!(text.contains("pub fog_height: Option<f32>"), "pub fields of Atmosphere missing");
    }

    #[test]
    fn committed_llms_full_is_fresh() {
        let (text, _) = generate(&root()).expect("generate");
        let committed = std::fs::read_to_string(root().join(OUT)).unwrap_or_default();
        assert!(committed == text, "llms-full.txt is stale: run `we docs` (cargo run -p we-cli --bin we -- docs) and commit it");
    }
}
