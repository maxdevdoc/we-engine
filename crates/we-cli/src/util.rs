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

pub fn which(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        let p = PathBuf::from(name);
        return p.is_file().then_some(p);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    if let Some(h) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(&h).join(".cargo/bin"));
    }
    dirs.push("/opt/homebrew/bin".into());
    dirs.push("/usr/local/bin".into());
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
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
