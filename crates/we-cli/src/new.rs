//! `we new <name> [--template walker] [--dir <parent>] [--engine <checkout>] [--force]`: scaffolds a game crate
//! on the `we` facade (src/main.rs, PWA web shell, asset script, README for agents) that builds for wasm and
//! native and runs under `we build web` / `we run` / `we snapshot` with no extra flags.
//!
//! Also: [`project`] — the game crate around the current directory (`[package.metadata.we]` in its Cargo.toml),
//! used for `we build` / `we snapshot` defaults (package, web dir, poses, reference dir, native binary).

use crate::errors::{WeError, WeResult};
use crate::util::{canonical, path_text, which};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const T_MAIN: &str = include_str!("../../we/template/src/main.rs");
const T_INDEX: &str = include_str!("../../we/template/web/index.html");
const T_MANIFEST: &str = include_str!("../../we/template/web/manifest.webmanifest");
const T_SW: &str = include_str!("../../we/template/web/sw.js");
const T_ICON: &str = include_str!("../../we/template/web/icon.svg");
const T_GEN: &str = include_str!("../../we/template/tools/gen-assets.sh");
const T_README: &str = include_str!("../../we/template/README.md");
const T_GITIGNORE: &str = include_str!("../../we/template/gitignore");
const T_ASSETS: &str = include_str!("../../we/template/ASSETS.md");
const POSES: &str = "start,cabin,lake,forest,overview";

/// Engine checkout: `--engine`, `$WE_ENGINE`, else the checkout this CLI was built from.
fn engine_root(flag: Option<&str>) -> PathBuf {
    let p = flag
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("WE_ENGINE").map(PathBuf::from))
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
    canonical(&p)
}

/// Crate names a game cannot take: Rust/Bevy names and every package of the engine workspace (a game named
/// like an engine crate collides with the `we = { path = .. }` dependency graph).
pub fn reserved_names(engine: &Path) -> Vec<String> {
    let mut v: Vec<String> = ["we", "bevy", "std", "core", "alloc", "test", "build", "proc_macro", "wasm-bindgen"].iter().map(|s| s.to_string()).collect();
    if let Ok(root) = std::fs::read_to_string(engine.join("Cargo.toml"))
        && let Some(i) = root.find("members")
        && let Some(list) = root[i..].split_once('[').and_then(|(_, r)| r.split_once(']')).map(|(l, _)| l.to_string())
    {
        for m in list.split(',').map(|x| x.trim().trim_matches('"')).filter(|x| !x.is_empty()) {
            if let Some(n) = std::fs::read_to_string(engine.join(m).join("Cargo.toml")).ok().and_then(|t| toml_str(&t, "[package]", "name")) {
                v.push(n);
            }
        }
    }
    v.sort();
    v.dedup();
    v
}

fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && n.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && !["we", "test", "build", "bevy"].contains(&n)
}

fn title_of(n: &str) -> String {
    n.split(['-', '_'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Relative path from `from` (dir) to `to`, both absolute (`to` itself when they share only the root or, on
/// Windows, not even the drive).
fn relative(from: &Path, to: &Path) -> PathBuf {
    let (a, b): (Vec<_>, Vec<_>) = (from.components().collect(), to.components().collect());
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    if common <= 1 {
        return to.to_path_buf(); // only the filesystem root in common: absolute is clearer
    }
    let mut r = PathBuf::new();
    for _ in common..a.len() {
        r.push("..");
    }
    for c in &b[common..] {
        r.push(c);
    }
    r
}

/// First Cargo.toml with `[workspace]` at or above `dir`.
fn enclosing_workspace(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|d| std::fs::read_to_string(d.join("Cargo.toml")).is_ok_and(|s| s.contains("[workspace]")))
        .map(Path::to_path_buf)
}

/// `dir` appears in the `members` list of the workspace at `ws`.
fn listed_member(ws: &Path, dir: &Path) -> bool {
    let rel = path_text(&relative(ws, dir));
    std::fs::read_to_string(ws.join("Cargo.toml")).is_ok_and(|t| t.contains(&format!("\"{rel}\"")))
}

/// Simple app icon: night sky, moon, a dark hill.
fn icon_png(size: u32) -> Vec<u8> {
    let mut px = Vec::with_capacity((size * size * 3) as usize);
    let s = size as f32;
    for y in 0..size {
        for x in 0..size {
            let (u, v) = (x as f32 / s, y as f32 / s);
            let moon = ((u - 0.72).powi(2) + (v - 0.25).powi(2)).sqrt() < 0.09;
            let hill = v > 0.62 + 0.12 * (u * 7.0).sin() * (1.0 - u) * 0.5 + 0.05 * (u * 23.0).sin();
            let beam = v > 0.6 && (u - 0.5).abs() < (v - 0.6) * 0.6;
            let c: [u8; 3] = if moon {
                [207, 216, 255]
            } else if beam {
                [120, 112, 80]
            } else if hill {
                [22, 40, 30]
            } else {
                [5, 6, 12]
            };
            px.extend_from_slice(&c);
        }
    }
    we_snapshot::encode_png(&we_snapshot::Rgb8Image::new(size, size, px))
}

pub fn new_cmd(a: &crate::Args) -> WeResult<Value> {
    let name = a
        .pos
        .get(1)
        .ok_or_else(|| WeError::new("WE-0400", "usage: we new <name> [--template walker] [--dir <parent>]"))?
        .clone();
    if !valid_name(&name) {
        return Err(WeError::new("WE-0400", format!("bad crate name '{name}': lowercase letters, digits, '-' or '_', starting with a letter")));
    }
    let template = a.get("template").unwrap_or_else(|| "walker".into());
    if template != "walker" {
        return Err(WeError::new("WE-0400", format!("unknown template '{template}' (available: walker)")));
    }
    let engine = engine_root(a.get("engine").as_deref());
    let facade = engine.join("crates/we");
    if !facade.join("Cargo.toml").is_file() {
        return Err(WeError::new("WE-0107", format!("engine checkout not found at {} (pass --engine <path> or set WE_ENGINE)", engine.display())));
    }
    let cwd = std::env::current_dir().map_err(|e| WeError::new("WE-0107", e.to_string()))?;
    let parent = a.get("dir").map(PathBuf::from).map(|p| if p.is_absolute() { p } else { cwd.join(p) }).unwrap_or(cwd);
    std::fs::create_dir_all(&parent).map_err(|e| WeError::new("WE-0108", format!("{}: {e}", parent.display())))?;
    let parent = canonical(&parent);
    let dir = parent.join(&name);
    if dir.exists() && std::fs::read_dir(&dir).is_ok_and(|mut d| d.next().is_some()) && !a.has("force") {
        return Err(WeError::new("WE-0400", format!("{} exists and is not empty (use --force to overwrite template files)", dir.display())));
    }
    // Inside another workspace (e.g. the engine checkout) the game is still its own workspace — no edit of
    // the outer Cargo.toml needed — unless the outer workspace already lists it as a member (or `--member`).
    // reserved names (regenerating an engine example in place is the one allowed case)
    let reserved = reserved_names(&engine);
    let taken = [name.clone(), name.replace('_', "-"), name.replace('-', "_")].iter().any(|n| reserved.contains(n));
    if taken && !enclosing_workspace(&parent).is_some_and(|ws| ws == engine && listed_member(&ws, &dir)) {
        return Err(WeError::new("WE-0705", format!("crate name '{name}' is reserved (engine or Rust/Bevy crate)"))
            .detail(json!({ "reserved": reserved, "try": [format!("{name}-game"), format!("my-{name}")] })));
    }
    let workspace = enclosing_workspace(&parent).filter(|ws| a.has("member") || listed_member(ws, &dir));
    let crate_name = name.replace('-', "_");
    let title = title_of(&name);
    let we_path = relative(&dir, &facade);
    let sub = |s: &str| {
        s.replace("{{title}}", &title)
            .replace("{{name}}", &name)
            .replace("{{crate}}", &crate_name)
            .replace("{{engine_rel}}", &path_text(&relative(&dir, &engine)))
            .replace("{{engine}}", &path_text(&engine))
    };
    let mut cargo = format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\npublish = false\n\n\
         # `we build` / `we snapshot` defaults for this crate (poses = PoseCatalog names in src/main.rs)\n\
         [package.metadata.we]\nposes = \"{POSES}\"\n\n[dependencies]\nwe = {{ path = \"{}\", features = [\"audio\"] }}\n# no features: only lets `#[derive(Component)]` / `#[derive(Resource)]` resolve `bevy::ecs` (versions/features come from `we`)\nbevy = {{ version = \"=0.20.1\", default-features = false }}\n",
        path_text(&we_path)
    );
    if workspace.is_none() {
        cargo.push_str(
            "\n# Standalone workspace. Profiles match the engine's so the shared target dir (.cargo/config.toml) reuses its build.\n\
             [workspace]\n\n[profile.dev.package.\"*\"]\nopt-level = 2\n\n\
             [profile.release]\nopt-level = \"z\"\nlto = \"off\"\ncodegen-units = 1\nstrip = false\npanic = \"abort\"\n\n# `we build web` (iteration) uses this; `we build web --release` ships with fat LTO\n[profile.web-fast]\ninherits = \"release\"\nopt-level = \"s\"\nlto = \"off\"\ncodegen-units = 16\nincremental = true\n",
        );
    }
    let mut files: Vec<(String, Vec<u8>)> = vec![
        ("Cargo.toml".into(), cargo.into_bytes()),
        ("src/main.rs".into(), sub(T_MAIN).into_bytes()),
        ("web/index.html".into(), sub(T_INDEX).into_bytes()),
        ("web/manifest.webmanifest".into(), sub(T_MANIFEST).into_bytes()),
        ("web/sw.js".into(), sub(T_SW).into_bytes()),
        ("web/icon.svg".into(), sub(T_ICON).into_bytes()),
        ("web/icon-192.png".into(), icon_png(192)),
        ("web/icon-512.png".into(), icon_png(512)),
        ("web/assets/.gitkeep".into(), vec![]),
        ("tools/gen-assets.sh".into(), sub(T_GEN).into_bytes()),
        ("README.md".into(), sub(T_README).into_bytes()),
        (".gitignore".into(), sub(T_GITIGNORE).into_bytes()),
        ("ASSETS.md".into(), sub(T_ASSETS).into_bytes()),
    ];
    if workspace.is_none() {
        files.push((
            ".cargo/config.toml".into(),
            format!(
                "# Shares the engine's build directory: Bevy and the engine crates compile once for all games.\n# Remove this file for a private target/ (first build then takes much longer).\n[build]\ntarget-dir = \"{}\"\n",
                path_text(&engine.join("target"))
            )
            .into_bytes(),
        ));
    }
    for (rel, data) in &files {
        let p = dir.join(rel);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| WeError::new("WE-0108", format!("{}: {e}", d.display())))?;
        }
        std::fs::write(&p, data).map_err(|e| WeError::new("WE-0108", format!("{}: {e}", p.display())))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir.join("tools/gen-assets.sh"), std::fs::Permissions::from_mode(0o755));
    }
    let mut warnings = vec![];
    let mut lock = Value::Null;
    if workspace.is_none() {
        // Lock exactly the engine's dependency versions (tested together), then add this crate offline.
        let _ = std::fs::copy(engine.join("Cargo.lock"), dir.join("Cargo.lock"));
        let cargo_bin = which("cargo").map(|p| p.display().to_string()).unwrap_or_else(|| "cargo".into());
        let run = |offline: bool| {
            let mut c = Command::new(&cargo_bin);
            c.args(["update", "--workspace"]).current_dir(&dir).stdin(Stdio::null());
            if offline {
                c.arg("--offline");
            }
            c.output()
        };
        let out = run(true).ok().filter(|o| o.status.success()).or_else(|| run(false).ok());
        lock = match out {
            Some(o) if o.status.success() => json!({ "ok": true, "from": engine.join("Cargo.lock") }),
            Some(o) => {
                let e = String::from_utf8_lossy(&o.stderr).lines().rev().take(6).collect::<Vec<_>>().join(" | ");
                warnings.push(WeError::new("WE-0100", format!("cargo update --workspace failed: {e}")).to_json());
                json!({ "ok": false })
            }
            None => json!({ "ok": false }),
        };
    }
    if let Some(ws) = &workspace {
        warnings.push(json!({ "note": format!("{} is inside the workspace {}: add \"{}\" to its [workspace] members", path_text(&dir), path_text(ws), path_text(&relative(ws, &dir))) }));
    }
    Ok(json!({
        "ok": true,
        "name": name,
        "template": template,
        "dir": dir,
        "engine": engine,
        "we_path": we_path,
        "standalone": workspace.is_none(),
        "lockfile": lock,
        "files": files.iter().map(|(f, _)| f.clone()).collect::<Vec<_>>(),
        "poses": POSES.split(',').collect::<Vec<_>>(),
        "next": [
            format!("cd {}", path_text(&dir)),
            "sh tools/gen-assets.sh".to_string(),
            "we build web --json".to_string(),
            format!("we run --device {} --port 4410 --json", crate::run::default_browser()),
            format!("we snapshot --device {} --port 4410 --ref shots/ref --update-ref --json", crate::run::default_browser()),
        ],
        "warnings": warnings,
    }))
}

/// A `we` game crate found from the current directory upward (first Cargo.toml with `[package.metadata.we]`).
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub name: String,
    pub dir: PathBuf,
    pub poses: Option<String>,
    /// `build.target-dir` from the crate's .cargo/config.toml.
    pub target_dir: Option<PathBuf>,
}

fn toml_str(src: &str, section: &str, key: &str) -> Option<String> {
    let mut in_sec = false;
    for line in src.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            in_sec = l == section;
            continue;
        }
        if in_sec && let Some((k, v)) = l.split_once('=') && k.trim() == key {
            return Some(v.trim().trim_matches('"').to_string());
        }
    }
    None
}

pub fn project() -> Option<Project> {
    let cwd = std::env::current_dir().ok()?;
    for d in cwd.ancestors() {
        let Ok(src) = std::fs::read_to_string(d.join("Cargo.toml")) else { continue };
        if !src.contains("[package.metadata.we]") {
            if src.contains("[package]") || src.contains("[workspace]") {
                return None;
            }
            continue;
        }
        let target_dir = std::fs::read_to_string(d.join(".cargo/config.toml")).ok().and_then(|c| toml_str(&c, "[build]", "target-dir")).map(PathBuf::from);
        return Some(Project {
            name: toml_str(&src, "[package]", "name")?,
            dir: d.to_path_buf(),
            poses: toml_str(&src, "[package.metadata.we]", "poses"),
            target_dir,
        });
    }
    None
}

impl Project {
    /// Newest native build of the game binary (debug or release), for `we snapshot --device native`.
    pub fn native_bin(&self, root: &Path) -> Option<PathBuf> {
        let dirs = [self.target_dir.clone(), Some(self.dir.join("target")), Some(root.join("target"))];
        dirs.iter()
            .flatten()
            .flat_map(|t| ["debug", "release"].map(|p| t.join(p).join(format!("{}{}", self.name, std::env::consts::EXE_SUFFIX))))
            .filter(|p| p.is_file())
            .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
    }
}

/// Inside a `we new` game crate: build that package with its web/ shell (flags still override).
pub fn build_defaults(o: &mut crate::build::BuildOpts) {
    if let Some(p) = project() {
        o.package = p.name.clone();
        o.web_dir = p.dir.join("web");
    }
}

/// Inside a `we new` game crate: its poses, `shots/ref` references and native binary (flags still override).
pub fn snapshot_defaults(o: &mut crate::snapshot::SnapOpts) {
    if let Some(p) = project() {
        if let Some(poses) = &p.poses {
            o.poses = crate::snapshot::parse_poses(poses);
        }
        o.ref_dir = p.dir.join("shots/ref");
        o.bin = p.native_bin(&o.root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_paths_toml() {
        assert!(valid_name("night-walk") && valid_name("demo2") && !valid_name("Demo") && !valid_name("2x") && !valid_name("we"));
        let r = reserved_names(&engine_root(None));
        assert!(r.contains(&"we".to_string()) && r.contains(&"we-cli".to_string()) && r.contains(&"walker-template".to_string()), "{r:?}");
        assert_eq!(title_of("night-walk_x"), "Night Walk X");
        assert_eq!(relative(Path::new("/a/b/c"), Path::new("/a/x/y")), PathBuf::from("../../x/y"));
        let t = "[package]\nname = \"demo\"\n[package.metadata.we]\nposes = \"a,b\"\n[dependencies]\nname = \"no\"\n";
        assert_eq!(toml_str(t, "[package]", "name").as_deref(), Some("demo"));
        assert_eq!(toml_str(t, "[package.metadata.we]", "poses").as_deref(), Some("a,b"));
        assert!(icon_png(16).starts_with(&[0x89, b'P', b'N', b'G']));
    }

    #[test]
    fn templates_have_placeholders_filled() {
        for t in [T_MAIN, T_INDEX, T_MANIFEST, T_README, T_GEN] {
            assert!(t.contains("{{"), "template without placeholders?");
        }
        assert!(T_INDEX.contains("{{crate}}_bg.wasm"));
        assert!(T_MAIN.contains("we::app(\"{{title}}\")"));
    }
}
