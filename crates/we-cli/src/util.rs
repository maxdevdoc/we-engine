use crate::errors::{WeError, WeResult};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Run id: short, unique enough per Mac, URL- and filename-safe.
pub fn nonce() -> String {
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let mut x = t.as_nanos() as u64 ^ ((std::process::id() as u64) << 32);
    // splitmix64 for spread
    x = x.wrapping_add(0x9E3779B97F4A7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^= z >> 31;
    format!("r{:x}", z & 0xffff_ffff_ffff)
}

/// Keep [A-Za-z0-9._-], max 64 chars. Used for run ids and snapshot poses (they become file names).
pub fn sanitize(s: &str) -> String {
    let o: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(64)
        .collect();
    if o.is_empty() || o.chars().all(|c| c == '.') {
        "_".into()
    } else {
        o
    }
}

/// Walks up from `start` to the first Cargo.toml containing `[workspace]`.
pub fn find_root(start: Option<&Path>) -> WeResult<PathBuf> {
    if let Ok(r) = std::env::var("WE_ROOT") {
        return Ok(PathBuf::from(r));
    }
    let cwd = std::env::current_dir().map_err(|e| WeError::new("WE-0107", e.to_string()))?;
    let mut d = start.map(|p| p.to_path_buf()).unwrap_or(cwd);
    loop {
        let c = d.join("Cargo.toml");
        if let Ok(s) = std::fs::read_to_string(&c)
            && s.contains("[workspace]")
        {
            return Ok(d);
        }
        if !d.pop() {
            return Err(WeError::new(
                "WE-0107",
                "no Cargo.toml with [workspace] above the current directory",
            ));
        }
    }
}

/// `.we/` state dir under the root: reports, run logs, snapshots, serve.json.
pub fn state_dir(root: &Path) -> PathBuf {
    root.join(".we")
}

/// File names a program may have on disk: Windows has `wasm-bindgen.exe` and `npx.cmd` (next to a shell script `npx`
/// that Windows cannot start, so the bare name comes last there).
fn exe_names(name: &str, windows: bool) -> Vec<String> {
    let mut v = vec![name.to_string()];
    if windows && Path::new(name).extension().is_none_or(|e| !["exe", "cmd", "bat"].iter().any(|x| e.eq_ignore_ascii_case(x))) {
        v.splice(0..0, ["exe", "cmd", "bat"].map(|x| format!("{name}.{x}")));
    }
    v
}

/// A path as text for TOML files, scripts and commands: forward slashes and no `\\?\` prefix (what `canonicalize`
/// returns on Windows; cargo, sh and TOML strings cannot take it). Unchanged elsewhere.
pub fn path_text(p: &Path) -> String {
    let s = p.display().to_string();
    if cfg!(windows) { win_path_text(&s) } else { s }
}

/// `canonicalize` in the [`path_text`] form (git, cargo and sh get these paths); the path itself when it does not exist.
pub fn canonical(p: &Path) -> PathBuf {
    p.canonicalize().map(|c| PathBuf::from(path_text(&c))).unwrap_or_else(|_| p.to_path_buf())
}

fn win_path_text(s: &str) -> String {
    let s = match s.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => s.strip_prefix(r"\\?\").unwrap_or(s).to_string(),
    };
    s.replace('\\', "/")
}

pub fn which(name: &str) -> Option<PathBuf> {
    let names = exe_names(name, cfg!(windows));
    if name.contains('/') || (cfg!(windows) && name.contains('\\')) {
        return names.into_iter().map(PathBuf::from).find(|p| p.is_file());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    dirs.push(home().join(".cargo/bin"));
    dirs.push("/opt/homebrew/bin".into());
    dirs.push("/usr/local/bin".into());
    dirs.iter().flat_map(|d| names.iter().map(|n| d.join(n))).find(|p| p.is_file())
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE")) // Windows outside Git Bash
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// Splits an env override like `WE_CARGO="/path/cargo-mirror.sh"` or `npx --prefix x wasm-opt` into program + args.
pub fn env_cmd(var: &str, default: &str) -> Vec<String> {
    let s = std::env::var(var)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default.to_string());
    s.split_whitespace().map(String::from).collect()
}

pub fn file_len(p: &Path) -> u64 {
    std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

pub fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_programs_and_paths() {
        assert_eq!(exe_names("wasm-bindgen", true), ["wasm-bindgen.exe", "wasm-bindgen.cmd", "wasm-bindgen.bat", "wasm-bindgen"]);
        assert_eq!(exe_names("E:/bin/brotli.EXE", true), ["E:/bin/brotli.EXE"]);
        assert_eq!(exe_names("wasm-bindgen", false), ["wasm-bindgen"]);
        assert_eq!(win_path_text(r"\\?\E:\we-engine\target"), "E:/we-engine/target");
        assert_eq!(win_path_text(r"\\?\UNC\nas\we"), "//nas/we");
        assert_eq!(win_path_text(r"..\..\we-engine\crates\we"), "../../we-engine/crates/we");
        assert!(which("cargo").is_some(), "cargo runs this test, so it is findable");
    }
}
