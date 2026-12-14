//! Engine source stamp: which engine sources a wasm was compiled from.
//!
//! Why: cargo keys the artifacts of path packages by their path *relative to the workspace root* and decides
//! freshness by file mtimes. Two checkouts of the engine (git worktrees) that share one `CARGO_TARGET_DIR`
//! therefore map to the same artifact files, and a checkout whose sources are older than the other's last
//! build is "Fresh": cargo silently links the other branch's engine crates (docs/decisions/0016-water-cost.md).
//!
//! Fix, in three parts:
//! * `we build` hashes the engine crates' files into `WE_ENGINE_REV` (env for cargo). Every engine crate reads
//!   it with `option_env!` (`ENGINE_REV`), so cargo's env tracking recompiles each crate whose stamp differs —
//!   whatever the mtimes say. The page reports `engine_rev` (`mixed:…` if the crates disagree).
//! * The game crate itself does not read the stamp: `we build` keeps `<target>/we-build-owners.json`
//!   (package/profile → package dir) and runs `cargo clean -p <package>` when another checkout built that
//!   package last.
//! * `dist/we-build.json` records the stamp; `we run` fails with WE-0110 when the page reports another one
//!   (stale crates, an old dist from another checkout, a cached page) and warns with WE-0111 when the engine
//!   sources changed after the build.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Engine crates compiled into a game's wasm (each has `pub const ENGINE_REV`).
pub const ENGINE_CRATES: &[&str] =
    &["we", "we-light", "we-clusters-bevy", "we-quality", "we-compat", "we-physics", "we-probes", "we-snapshot"];

/// Engine checkout used by the package whose web shell is `web_dir` (its Cargo.toml's `we = { path = .. }`),
/// else `root` when it is the engine workspace itself.
pub fn engine_dir(root: &Path, web_dir: &Path) -> Option<PathBuf> {
    let pkg = web_dir.parent()?;
    if let Ok(src) = std::fs::read_to_string(pkg.join("Cargo.toml")) {
        for line in src.lines() {
            let l = line.trim();
            if !(l.starts_with("we ") || l.starts_with("we=")) {
                continue;
            }
            if let Some(i) = l.find("path") {
                let rest = &l[i + 4..];
                let p = rest.split('"').nth(1)?;
                let we = pkg.join(p);
                if let Some(e) = we.parent().and_then(|c| c.parent()) {
                    return Some(e.canonicalize().unwrap_or_else(|_| e.to_path_buf()));
                }
            }
        }
    }
    root.join("crates/we/Cargo.toml").is_file().then(|| root.to_path_buf())
}

fn fnv(h: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *h ^= *b as u64;
        *h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

fn walk(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name();
        let n = name.to_string_lossy();
        if n.starts_with('.') || n == "target" {
            continue;
        }
        if p.is_dir() {
            walk(&p, base, out);
        } else if let Ok(r) = p.strip_prefix(base) {
            out.push(r.to_path_buf());
        }
    }
}

/// Content hash (16 hex) of the engine crates' files (paths relative to the engine dir + contents).
pub fn engine_stamp(engine: &Path) -> String {
    let mut files = vec![];
    for c in ENGINE_CRATES {
        walk(&engine.join("crates").join(c), engine, &mut files);
    }
    files.sort();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for f in &files {
        fnv(&mut h, f.to_string_lossy().as_bytes());
        fnv(&mut h, &[0]);
        if let Ok(b) = std::fs::read(engine.join(f)) {
            fnv(&mut h, &(b.len() as u64).to_le_bytes());
            fnv(&mut h, &b);
        }
    }
    format!("{h:016x}")
}

/// `{stamp, git, dirty, engine}`: the stamp plus the engine checkout's commit (informational).
pub fn engine_info(engine: &Path) -> Value {
    let git = |args: &[&str]| {
        Command::new("git").arg("-C").arg(engine).args(args).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let sha = git(&["rev-parse", "--short=12", "HEAD"]);
    let dirty = git(&["status", "--porcelain", "--", "crates"]).map(|s| !s.is_empty());
    json!({ "stamp": engine_stamp(engine), "git": sha, "dirty": dirty, "engine": engine })
}

/// The cargo target dir a build in `root` uses (env, then `.cargo/config.toml` of the package or root).
pub fn target_dir(root: &Path, pkg_dir: Option<&Path>) -> PathBuf {
    for k in ["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"] {
        if let Ok(v) = std::env::var(k)
            && !v.is_empty()
        {
            return PathBuf::from(v);
        }
    }
    for d in pkg_dir.into_iter().chain(std::iter::once(root)) {
        if let Ok(src) = std::fs::read_to_string(d.join(".cargo/config.toml")) {
            for line in src.lines() {
                if let Some((k, v)) = line.split_once('=')
                    && k.trim() == "target-dir"
                {
                    let p = PathBuf::from(v.trim().trim_matches('"'));
                    return if p.is_absolute() { p } else { d.join(p) };
                }
            }
        }
    }
    root.join("target")
}

/// Records that `pkg_dir` builds `package`/`profile` into `target`; returns the previous owner when it was
/// another directory (the package's cached artifacts may then be from that checkout).
pub fn claim_target(target: &Path, package: &str, profile: &str, pkg_dir: &Path) -> Option<String> {
    let f = target.join("we-build-owners.json");
    let mut v: Value = std::fs::read_to_string(&f).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| json!({}));
    let key = format!("{package}/{profile}");
    let me = pkg_dir.display().to_string();
    let prev = v[&key].as_str().map(String::from);
    v[&key] = json!(me);
    let _ = std::fs::create_dir_all(target);
    let _ = std::fs::write(&f, serde_json::to_string_pretty(&v).unwrap_or_default());
    prev.filter(|p| *p != me)
}

/// Does the wasm contain the stamp bytes (the engine crates were compiled with it)?
pub fn wasm_has_stamp(wasm: &Path, stamp: &str) -> Option<bool> {
    let b = std::fs::read(wasm).ok()?;
    let s = stamp.as_bytes();
    Some(b.windows(s.len()).any(|w| w == s))
}

/// `we run` check of the page's `engine_rev` against `dist/we-build.json` and the current sources.
/// Returns (error, warning).
pub fn check_run(dist: &Path, page_rev: Option<&str>) -> (Option<crate::errors::WeError>, Option<Value>) {
    use crate::errors::WeError;
    let Ok(txt) = std::fs::read_to_string(dist.join("we-build.json")) else { return (None, None) };
    let Ok(b) = serde_json::from_str::<Value>(&txt) else { return (None, None) };
    let Some(built) = b["engine_rev"]["stamp"].as_str() else { return (None, None) };
    let mut err = None;
    if let Some(page) = page_rev
        && page != built
    {
        err = Some(
            WeError::new(
                "WE-0110",
                format!("the page runs engine_rev {page}, but dist/we-build.json says this dist was built from {built}"),
            )
            .detail(json!({ "page": page, "dist": built, "dist_dir": dist })),
        );
    }
    let mut warn = None;
    if let Some(engine) = b["engine_rev"]["engine"].as_str() {
        let now = engine_stamp(Path::new(engine));
        if now != built {
            warn = Some(
                WeError::new("WE-0111", format!("engine sources changed since this dist was built ({built} -> {now}): numbers are from the old build"))
                    .to_json(),
            );
        }
    }
    (err, warn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_follows_content_and_engine_dir_resolves() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
        let a = engine_stamp(&root);
        assert_eq!(a.len(), 16);
        assert_eq!(a, engine_stamp(&root));
        let e = engine_dir(&root, &root.join("examples/walker-template/web")).unwrap();
        assert_eq!(e, root);
        let tmp = std::env::temp_dir().join(format!("we-stamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("crates/we/src")).unwrap();
        std::fs::write(tmp.join("crates/we/src/lib.rs"), "a").unwrap();
        let s1 = engine_stamp(&tmp);
        std::fs::write(tmp.join("crates/we/src/lib.rs"), "b").unwrap();
        assert_ne!(s1, engine_stamp(&tmp));
        assert_eq!(claim_target(&tmp, "g", "release", Path::new("/x")), None);
        assert_eq!(claim_target(&tmp, "g", "release", Path::new("/x")), None);
        assert_eq!(claim_target(&tmp, "g", "release", Path::new("/y")).as_deref(), Some("/x"));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
