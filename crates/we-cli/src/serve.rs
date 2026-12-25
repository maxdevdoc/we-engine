//! `we serve`: tiny HTTP/1.1 dev server (std::net, thread per connection, keep-alive), optional TLS (rustls+ring).
//! - GET static files from dist with precompressed `.br`, `Cache-Control: no-store`;
//! - POST /report  -> append JSON to .we/reports.jsonl and .we/runs/<run>.jsonl;
//! - POST /snapshot?pose=&run= (PNG body) -> .we/snapshots/<run>/<pose>.png + .json sidecar;
//! - GET /__we/info, GET /__we/ca.crt (public dev CA for installing on a phone).

use crate::errors::{WeError, WeResult};
use crate::util::{home, sanitize, state_dir, unix_ms};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PORT_RANGE: std::ops::RangeInclusive<u16> = 4350..=4359;
const MAX_HEADER: usize = 64 * 1024;
const MAX_REPORT: usize = 8 * 1024 * 1024;
const MAX_SNAPSHOT: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ServeOpts {
    pub root: PathBuf,
    pub dist: PathBuf,
    pub port: u16,
    pub https: bool,
    pub cert: PathBuf,
    pub key: PathBuf,
    pub quiet: bool,
    /// `--https`: check the leaf covers the current IPs and reissue it with the dev CA if not (crate::cert).
    pub auto_cert: bool,
    /// `--net 20,40`: shape static files like a 20 Mbit/s link with 40 ms latency.
    pub net: Option<NetShape>,
}

impl ServeOpts {
    pub fn defaults(root: &Path) -> Self {
        ServeOpts {
            root: root.to_path_buf(),
            dist: root.join("dist"),
            port: *PORT_RANGE.start(),
            https: false,
            cert: home().join(".we-devcert/lan.crt"),
            key: home().join(".we-devcert/lan.key"),
            quiet: false,
            auto_cert: true,
            net: NET.get().copied(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ServerInfo {
    pub port: u16,
    pub tls: bool,
    pub pid: u32,
    pub dist: PathBuf,
    /// TLS leaf check result (`crate::cert::ensure_leaf`), when this process started the server with --https.
    pub cert: Value,
}

impl ServerInfo {
    pub fn to_json(&self) -> Value {
        let mut v = json!({ "port": self.port, "tls": self.tls, "pid": self.pid, "dist": self.dist });
        if !self.cert.is_null() {
            v["cert"] = self.cert.clone();
        }
        v
    }
}

/// Network shaping for static files (`--net <Mbit/s>[,<ms>]`): one shared link of this bandwidth, plus this
/// latency before every response — a phone on Wi-Fi from a Mac on localhost (ADR 0025 measurements).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetShape {
    pub mbit_s: f64,
    pub latency_ms: u64,
}

impl NetShape {
    pub fn parse(s: &str) -> Option<NetShape> {
        let mut it = s.split(',');
        let mbit_s = it.next()?.trim().parse::<f64>().ok().filter(|x| *x > 0.0)?;
        let latency_ms = match it.next() {
            Some(l) => l.trim().parse().ok()?,
            None => 0,
        };
        Some(NetShape { mbit_s, latency_ms })
    }
}

/// `--net` of `we run` / `we snapshot` / `we report`: the server they start is shaped (a live one is not reused).
pub static NET: std::sync::OnceLock<NetShape> = std::sync::OnceLock::new();

/// The shaped link: time at which it is free again.
struct Link {
    shape: NetShape,
    free_at: Mutex<std::time::Instant>,
}

impl Link {
    /// Latency, then the body in 16 KB chunks, each waiting for its slot on the shared link.
    fn send<S: Write>(&self, s: &mut S, head: &[u8], body: &[u8]) -> std::io::Result<()> {
        std::thread::sleep(Duration::from_millis(self.shape.latency_ms));
        s.write_all(head)?;
        let rate = self.shape.mbit_s * 1e6 / 8.0;
        for chunk in body.chunks(16 << 10) {
            let until = {
                let mut f = self.free_at.lock().unwrap_or_else(|e| e.into_inner());
                let start = (*f).max(std::time::Instant::now());
                *f = start + Duration::from_secs_f64(chunk.len() as f64 / rate);
                *f
            };
            let now = std::time::Instant::now();
            if until > now {
                std::thread::sleep(until - now);
            }
            s.write_all(chunk)?;
        }
        s.flush()
    }
}

struct Ctx {
    net: Option<Link>,
    dist: PathBuf,
    state: PathBuf,
    tls: bool,
    port: u16,
    quiet: bool,
    lock: Mutex<()>,
}

pub fn tls_config(cert: &Path, key: &Path) -> WeResult<Arc<rustls::ServerConfig>> {
    use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert)
        .and_then(|it| it.collect::<Result<Vec<_>, _>>())
        .map_err(|e| WeError::new("WE-0201", format!("cert {}: {e}", cert.display())))?;
    if certs.is_empty() {
        return Err(WeError::new(
            "WE-0201",
            format!("no certificate in {}", cert.display()),
        ));
    }
    let key = PrivateKeyDer::from_pem_file(key)
        .map_err(|e| WeError::new("WE-0201", format!("key {}: {e}", key.display())))?;
    // ring provider: no post-quantum kx (deprecated since rustls 0.23.48) — irrelevant for a LAN dev server,
    // and it avoids aws-lc-rs (cmake + large C build).
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| WeError::new("WE-0201", e.to_string()))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| WeError::new("WE-0201", format!("cert/key mismatch or unsupported: {e}")))?;
    Ok(Arc::new(cfg))
}

/// Does the (first) certificate in `cert` list `ip` in subjectAltName? Byte search for the iPAddress GeneralName.
pub fn cert_covers_ip(cert: &Path, ip: std::net::Ipv4Addr) -> Option<bool> {
    use rustls_pki_types::{CertificateDer, pem::PemObject};
    let c = CertificateDer::pem_file_iter(cert).ok()?.next()?.ok()?;
    let o = ip.octets();
    let pat = [0x87, 4, o[0], o[1], o[2], o[3]];
    Some(c.as_ref().windows(6).any(|w| w == pat))
}

/// Does the certificate list DNS name `name` in subjectAltName? (dNSName GeneralName, case-insensitive)
pub fn cert_covers_dns(cert: &Path, name: &str) -> Option<bool> {
    use rustls_pki_types::{CertificateDer, pem::PemObject};
    let c = CertificateDer::pem_file_iter(cert).ok()?.next()?.ok()?;
    let n = name.to_ascii_lowercase().into_bytes();
    if n.is_empty() || n.len() > 127 {
        return Some(false);
    }
    let d = c.as_ref();
    Some(
        d.windows(n.len() + 2)
            .any(|w| w[0] == 0x82 && w[1] as usize == n.len() && w[2..].to_ascii_lowercase() == n),
    )
}

/// Binds and starts serving in background threads. Returns once the socket is bound.
pub fn start(o: &ServeOpts) -> WeResult<ServerInfo> {
    if !o.dist.join("index.html").is_file() {
        return Err(WeError::new(
            "WE-0202",
            format!("{}/index.html not found", o.dist.display()),
        ));
    }
    let cert = if o.https && o.auto_cert {
        crate::cert::ensure_for_serve(&o.cert, &o.key, o.quiet)?
    } else {
        Value::Null
    };
    let tls = if o.https {
        Some(tls_config(&o.cert, &o.key)?)
    } else {
        None
    };
    let listener = TcpListener::bind(("0.0.0.0", o.port))
        .map_err(|e| WeError::new("WE-0200", format!("bind 0.0.0.0:{}: {e}", o.port)))?;
    let state = state_dir(&o.root);
    let _ = std::fs::create_dir_all(state.join("runs"));
    let ctx = Arc::new(Ctx {
        net: o.net.map(|shape| Link { shape, free_at: Mutex::new(std::time::Instant::now()) }),
        dist: o.dist.clone(),
        state: state.clone(),
        tls: o.https,
        port: o.port,
        quiet: o.quiet,
        lock: Mutex::new(()),
    });
    let info = ServerInfo {
        port: o.port,
        tls: o.https,
        pid: std::process::id(),
        dist: o.dist.clone(),
        cert,
    };
    let mut sj = info.to_json();
    sj["started"] = json!(unix_ms());
    sj["net"] = json!(o.net.map(|n| json!({ "mbit_s": n.mbit_s, "latency_ms": n.latency_ms })));
    let _ = std::fs::write(state.join(format!("serve-{}.json", o.port)), sj.to_string());
    std::thread::spawn(move || {
        for s in listener.incoming() {
            let Ok(s) = s else { continue };
            let ctx = ctx.clone();
            let tls = tls.clone();
            std::thread::spawn(move || {
                let _ = s.set_read_timeout(Some(Duration::from_secs(60)));
                let _ = s.set_nodelay(true);
                let ip = s
                    .peer_addr()
                    .map(|a| a.ip().to_string())
                    .unwrap_or_default();
                match tls {
                    Some(cfg) => {
                        let Ok(conn) = rustls::ServerConnection::new(cfg) else {
                            return;
                        };
                        let mut st = rustls::StreamOwned::new(conn, s);
                        // Handshake first, so a client that rejects our certificate is visible: the browser shows
                        // its warning page and never sends a request (`we run` would only see WE-0308).
                        if let Err(e) = st.conn.complete_io(&mut st.sock) {
                            let ev = json!({ "_t": unix_ms(), "ip": ip, "port": ctx.port, "error": e.to_string() });
                            append(&ctx, "tls-errors.jsonl", &ev.to_string());
                            if !ctx.quiet {
                                eprintln!("we serve: TLS handshake from {ip} failed: {e}");
                            }
                            return;
                        }
                        handle(&ctx, &mut st, &ip);
                        st.conn.send_close_notify();
                        let _ = st.flush();
                    }
                    None => {
                        let mut s: TcpStream = s;
                        handle(&ctx, &mut s, &ip);
                    }
                }
            });
        }
    });
    Ok(info)
}

#[cfg(not(windows))]
fn pid_alive(pid: u64) -> bool {
    std::process::Command::new("kill").args(["-0", &pid.to_string()]).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

#[cfg(windows)]
fn pid_alive(pid: u64) -> bool {
    // tasklist succeeds either way; the row (CSV: "we.exe","1234",...) is there only for a live process
    std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(&format!("\"{pid}\"")))
}

/// Live servers registered in .we/serve-*.json (pid alive and port accepting).
pub fn live_servers(root: &Path) -> Vec<ServerInfo> {
    let mut v = vec![];
    let Ok(rd) = std::fs::read_dir(state_dir(root)) else {
        return v;
    };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if !(n.starts_with("serve-") && n.ends_with(".json")) {
            continue;
        }
        let Ok(j) = std::fs::read_to_string(e.path())
            .map(|s| serde_json::from_str::<Value>(&s).unwrap_or_default())
        else {
            continue;
        };
        let (Some(port), Some(pid)) = (j["port"].as_u64(), j["pid"].as_u64()) else {
            continue;
        };
        let alive = pid as u32 == std::process::id() || pid_alive(pid);
        let open = TcpStream::connect_timeout(
            &([127, 0, 0, 1], port as u16).into(),
            Duration::from_millis(300),
        )
        .is_ok();
        if alive && open {
            v.push(ServerInfo {
                port: port as u16,
                tls: j["tls"].as_bool().unwrap_or(false),
                pid: pid as u32,
                dist: PathBuf::from(j["dist"].as_str().unwrap_or("")),
                cert: Value::Null,
            });
        } else {
            let _ = std::fs::remove_file(e.path());
        }
    }
    v
}

struct Req {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut o = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(x) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            o.push(x);
            i += 3;
            continue;
        }
        o.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&o).into_owned()
}

pub fn parse_query(q: &str) -> HashMap<String, String> {
    q.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (
                pct_decode(&k.replace('+', " ")),
                pct_decode(&v.replace('+', " ")),
            )
        })
        .collect()
}

/// Reads one request; Ok(None) on clean EOF.
fn read_req<S: Read>(s: &mut S, buf: &mut Vec<u8>) -> std::io::Result<Option<Req>> {
    let mut tmp = [0u8; 16384];
    let hend = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() > MAX_HEADER {
            return Err(std::io::Error::other("header too large"));
        }
        let n = s.read(&mut tmp)?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..hend]).into_owned();
    let mut lines = head.split("\r\n");
    let rl = lines.next().unwrap_or("");
    let mut parts = rl.split(' ');
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    let mut headers = HashMap::new();
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let (p, q) = target.split_once('?').unwrap_or((&target, ""));
    let len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let max = if p == "/snapshot" {
        MAX_SNAPSHOT
    } else {
        MAX_REPORT
    };
    if len > max {
        return Err(std::io::Error::other("body too large"));
    }
    buf.drain(..hend + 4);
    while buf.len() < len {
        let n = s.read(&mut tmp)?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let body: Vec<u8> = buf.drain(..len).collect();
    Ok(Some(Req {
        method,
        path: pct_decode(p),
        query: parse_query(q),
        headers,
        body,
    }))
}

fn mime(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        "css" => "text/css; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "svg" => "image/svg+xml",
        "ktx2" => "image/ktx2",
        "mp3" => "audio/mpeg",
        "m4a" | "aac" => "audio/mp4",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "glb" => "model/gltf-binary",
        "gltf" => "model/gltf+json",
        "wgsl" | "txt" | "md" => "text/plain; charset=utf-8",
        "crt" | "pem" => "application/x-x509-ca-cert",
        _ => "application/octet-stream",
    }
}

fn respond<S: Write>(
    s: &mut S,
    code: u16,
    ctype: &str,
    extra: &[(&str, &str)],
    body: &[u8],
    head_only: bool,
) -> std::io::Result<()> {
    let reason = match code {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Internal Server Error",
    };
    let mut h = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nAccess-Control-Allow-Origin: *\r\nConnection: keep-alive\r\n",
        body.len()
    );
    for (k, v) in extra {
        h.push_str(&format!("{k}: {v}\r\n"));
    }
    h.push_str("\r\n");
    s.write_all(h.as_bytes())?;
    if !head_only {
        s.write_all(body)?;
    }
    s.flush()
}

/// A 200 static file: through the shaped link when `--net` is set.
fn respond_static<S: Write>(ctx: &Ctx, s: &mut S, ctype: &str, extra: &[(&str, &str)], body: &[u8], head_only: bool) -> std::io::Result<()> {
    let Some(link) = &ctx.net else {
        return respond(s, 200, ctype, extra, body, head_only);
    };
    let mut h = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nAccess-Control-Allow-Origin: *\r\nConnection: keep-alive\r\n",
        body.len()
    );
    for (k, v) in extra {
        h.push_str(&format!("{k}: {v}\r\n"));
    }
    h.push_str("\r\n");
    link.send(s, h.as_bytes(), if head_only { &[] } else { body })
}

fn json_resp<S: Write>(s: &mut S, code: u16, v: &Value) -> std::io::Result<()> {
    respond(
        s,
        code,
        "application/json",
        &[],
        v.to_string().as_bytes(),
        false,
    )
}

fn handle<S: Read + Write>(ctx: &Ctx, s: &mut S, ip: &str) {
    let mut buf = Vec::new();
    loop {
        let req = match read_req(s, &mut buf) {
            Ok(Some(r)) => r,
            Ok(None) => return,
            Err(e) => {
                let _ = json_resp(s, 400, &WeError::new("WE-0400", e.to_string()).to_json());
                return;
            }
        };
        let r = route(ctx, s, &req, ip);
        let close = req
            .headers
            .get("connection")
            .is_some_and(|c| c.eq_ignore_ascii_case("close"));
        if r.is_err() || close {
            return;
        }
    }
}

/// run id: body.run, else ?run=, else from the page URL in Referer.
fn run_of(req: &Req, body: &Value) -> Option<String> {
    body["run"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| req.query.get("run").filter(|s| !s.is_empty()).cloned())
        .or_else(|| {
            let r = req.headers.get("referer")?;
            let q = r.split_once('?')?.1.split('#').next()?;
            parse_query(q).get("run").filter(|s| !s.is_empty()).cloned()
        })
        .map(|r| sanitize(&r))
}

fn append(ctx: &Ctx, rel: &str, line: &str) {
    let _g = ctx.lock.lock();
    let p = ctx.state.join(rel);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
    {
        let _ = f.write_all(line.as_bytes());
        let _ = f.write_all(b"\n");
    }
}

/// Server-side beacons for `we run` diagnosis (the page itself may never get to report): the page request
/// (`?run=` in its URL) -> stage `served`; the engine's `.wasm` and any missing file requested by a run page
/// (run from the Referer) -> `served` / `not-found`.
fn served_beacon(ctx: &Ctx, req: &Req, rel: &str, ip: &str) {
    let Some(run) = run_of(req, &Value::Null) else { return };
    let page = req.query.contains_key("run");
    let mut f = ctx.dist.join(rel);
    if rel.is_empty() || f.is_dir() {
        f = f.join("index.html");
    }
    let exists = f.is_file();
    if !(page || !exists || rel.ends_with(".wasm")) {
        return;
    }
    let ev = json!({
        "stage": if exists { "served" } else { "not-found" },
        "path": format!("/{rel}"),
        "t": if page { json!(0.0) } else { Value::Null },
        "run": run, "ua": req.headers.get("user-agent"), "_ip": ip, "_t": unix_ms(),
    });
    append(ctx, &format!("runs/{run}.jsonl"), &ev.to_string());
}

/// A run page is requested once. A second request of the same `?run=` page later than this is a tab the browser
/// restored: iOS Safari reopens its tabs on every `devicectl ... --terminate-existing` launch, so the tab of a run
/// that never got to close itself (died or timed out while loading) reloads the whole game next to every later
/// run (found 2026-12-14: one such tab had reloaded 52 times during a review session, ADR 0027).
const STALE_RELOAD_MS: u64 = 30_000;
/// What a stale run tab gets instead of the game: it reports and closes itself.
const STALE_TAB_HTML: &str = "<!doctype html><meta charset=utf-8><title>we: finished run</title><body style=\"background:#111;color:#888;font:14px system-ui\">This run is over (stale tab).<script>\
const q=new URLSearchParams(location.search);const b=JSON.stringify({stage:'stale-tab-close',run:q.get('run'),history:history.length});\
fetch('/report',{method:'POST',body:b}).catch(()=>{}).then(()=>{try{window.close()}catch(e){}});</script>";

/// The run id when this request is a reload of a run page long after its first load (see [`STALE_RELOAD_MS`]).
/// Not for snapshot pages (they reload per pose with `&then=`) nor `&keep=1` (`--keep-open`: a person debugging).
fn stale_run_page(ctx: &Ctx, req: &Req, rel: &str) -> Option<String> {
    if !(rel.is_empty() || rel == "index.html") || ["keep", "snapshot", "then"].iter().any(|k| req.query.contains_key(*k)) {
        return None;
    }
    let run = sanitize(req.query.get("run").filter(|s| !s.is_empty())?);
    let now = unix_ms();
    let log = std::fs::read_to_string(ctx.state.join(format!("runs/{run}.jsonl"))).ok()?;
    log.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .any(|l| l["stage"] == "served" && l["path"] == "/" && l["_t"].as_u64().is_some_and(|t| now.saturating_sub(t) > STALE_RELOAD_MS))
        .then_some(run)
}

fn route<S: Read + Write>(ctx: &Ctx, s: &mut S, req: &Req, ip: &str) -> std::io::Result<()> {
    match (req.method.as_str(), req.path.as_str()) {
        ("OPTIONS", _) => respond(
            s,
            204,
            "text/plain",
            &[
                ("Access-Control-Allow-Methods", "GET, POST, OPTIONS"),
                ("Access-Control-Allow-Headers", "*"),
            ],
            b"",
            false,
        ),
        ("POST", "/report") => {
            let mut v: Value = serde_json::from_slice(&req.body)
                .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&req.body) }));
            if !v.is_object() {
                v = json!({ "raw": v });
            }
            let run = run_of(req, &v);
            v["_t"] = json!(unix_ms());
            v["_ip"] = json!(ip);
            if let Some(r) = &run {
                v["run"] = json!(r);
            }
            let line = v.to_string();
            append(ctx, "reports.jsonl", &line);
            if let Some(r) = &run {
                append(ctx, &format!("runs/{r}.jsonl"), &line);
            }
            if !ctx.quiet {
                let what = v["stage"].as_str().map(String::from).unwrap_or_else(|| {
                    if v.get("frame_ms_p50").is_some() {
                        "FINAL".into()
                    } else {
                        "report".into()
                    }
                });
                eprintln!(
                    "we serve: report run={} {what} {}",
                    run.as_deref().unwrap_or("-"),
                    line.chars().take(160).collect::<String>()
                );
            }
            respond(s, 204, "text/plain", &[], b"", false)
        }
        ("POST", "/snapshot") => {
            let b = &req.body;
            if b.len() < 24 || &b[..8] != b"\x89PNG\r\n\x1a\n" {
                return json_resp(
                    s,
                    400,
                    &WeError::new("WE-0204", "body is not a PNG").to_json(),
                );
            }
            let w = u32::from_be_bytes([b[16], b[17], b[18], b[19]]);
            let h = u32::from_be_bytes([b[20], b[21], b[22], b[23]]);
            let pose = sanitize(
                req.query
                    .get("pose")
                    .map(String::as_str)
                    .unwrap_or("default"),
            );
            let run = run_of(req, &Value::Null);
            let dir = ctx
                .state
                .join("snapshots")
                .join(run.as_deref().unwrap_or("norun"));
            let _ = std::fs::create_dir_all(&dir);
            let png = dir.join(format!("{pose}.png"));
            if let Err(e) = std::fs::write(&png, b) {
                return json_resp(s, 500, &json!({ "error": e.to_string() }));
            }
            let side = json!({
                "pose": pose, "run": run, "bytes": b.len(), "width": w, "height": h, "t": unix_ms(), "ip": ip,
                "ua": req.headers.get("user-agent"), "path": png, "query": req.query,
            });
            let _ = std::fs::write(
                dir.join(format!("{pose}.json")),
                serde_json::to_string_pretty(&side).unwrap_or_default(),
            );
            if let Some(r) = &run {
                let ev = json!({ "stage": "snapshot", "pose": pose, "path": png, "width": w, "height": h, "bytes": b.len(), "run": r, "_t": unix_ms() });
                append(ctx, &format!("runs/{r}.jsonl"), &ev.to_string());
            }
            if !ctx.quiet {
                eprintln!(
                    "we serve: snapshot run={} pose={pose} {w}x{h} -> {}",
                    run.as_deref().unwrap_or("-"),
                    png.display()
                );
            }
            json_resp(
                s,
                201,
                &json!({ "ok": true, "path": png, "width": w, "height": h }),
            )
        }
        ("GET" | "HEAD", "/__we/info") => json_resp(
            s,
            200,
            &json!({ "we": env!("CARGO_PKG_VERSION"), "tls": ctx.tls, "port": ctx.port, "dist": ctx.dist }),
        ),
        ("GET" | "HEAD", "/__we/ca.crt") => {
            let p = home().join(".we-devcert/ca.crt");
            match std::fs::read(&p) {
                Ok(d) => respond(
                    s,
                    200,
                    "application/x-x509-ca-cert",
                    &[],
                    &d,
                    req.method == "HEAD",
                ),
                Err(_) => respond(s, 404, "text/plain", &[], b"no dev CA", false),
            }
        }
        ("GET" | "HEAD", p) => {
            let head = req.method == "HEAD";
            let rel = p.trim_start_matches('/');
            if let Some(run) = stale_run_page(ctx, req, rel) {
                let ev = json!({ "stage": "stale-tab", "run": run, "ua": req.headers.get("user-agent"), "_ip": ip, "_t": unix_ms() });
                append(ctx, &format!("runs/{run}.jsonl"), &ev.to_string());
                return respond(s, 200, "text/html", &[("Cache-Control", "no-store")], STALE_TAB_HTML.as_bytes(), head);
            }
            served_beacon(ctx, req, rel, ip);
            // `\` and `:` separate path parts on Windows (`..\secret`, `C:secret`); no file of a dist has them
            if rel.contains(['\\', ':']) || rel.split('/').any(|seg| {
                seg == ".." || seg.starts_with('.') && seg.len() > 1 && seg != ".well-known"
            }) {
                return respond(s, 403, "text/plain", &[], b"forbidden", head);
            }
            let mut f = ctx.dist.join(rel);
            if rel.is_empty() || f.is_dir() {
                f = f.join("index.html");
            }
            // Precompressed siblings from `we build web`: .br first, .gz (release builds) as the fallback.
            let accepts = req.headers.get("accept-encoding").cloned().unwrap_or_default();
            for enc in ["br", "gzip"] {
                let ext = if enc == "br" { "br" } else { "gz" };
                let cf = PathBuf::from(format!("{}.{ext}", f.display()));
                if accepts.split(',').any(|a| a.trim().split(';').next() == Some(enc))
                    && cf.is_file()
                    && let Ok(d) = std::fs::read(&cf)
                {
                    return respond_static(
                        ctx,
                        s,
                        mime(&f),
                        &[("Content-Encoding", enc), ("Vary", "Accept-Encoding")],
                        &d,
                        head,
                    );
                }
            }
            match std::fs::read(&f) {
                Ok(d) => respond_static(ctx, s, mime(&f), &[], &d, head),
                Err(_) => respond(
                    s,
                    404,
                    "text/plain",
                    &[],
                    format!("not found: /{rel}").as_bytes(),
                    head,
                ),
            }
        }
        _ => respond(s, 405, "text/plain", &[], b"method not allowed", false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(port: u16, raw: &[u8]) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(raw).unwrap();
        let mut out = vec![];
        let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
        let _ = s.read_to_end(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn serves_files_reports_and_snapshots() {
        // WE_TEST_PORT: run next to a live `we serve` on 4359 without a bind clash.
        let port: u16 = std::env::var("WE_TEST_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(4359);
        let root = std::env::temp_dir().join(format!("we-serve-test-{}", std::process::id()));
        let dist = root.join("dist");
        std::fs::create_dir_all(&dist).unwrap();
        std::fs::write(dist.join("index.html"), "<h1>hi</h1>").unwrap();
        std::fs::write(dist.join("a.wasm"), "raw").unwrap();
        std::fs::write(dist.join("a.wasm.br"), "BR").unwrap();
        std::fs::write(dist.join("a.wasm.gz"), "GZ").unwrap();
        let mut o = ServeOpts::defaults(&root);
        o.dist = dist;
        o.port = port;
        o.quiet = true;
        start(&o).unwrap();
        let r = req(port, b"GET /?run=x HTTP/1.1\r\nConnection: close\r\n\r\n");
        assert!(
            r.starts_with("HTTP/1.1 200") && r.contains("no-store") && r.ends_with("<h1>hi</h1>"),
            "{r}"
        );
        // a reload right away is still the game; the reload of a run page first served long ago is a restored tab
        assert!(req(port, b"GET /?run=x HTTP/1.1\r\nConnection: close\r\n\r\n").ends_with("<h1>hi</h1>"));
        let old = json!({ "stage": "served", "path": "/", "run": "old", "_t": unix_ms() - STALE_RELOAD_MS - 1000 });
        std::fs::write(root.join(".we/runs/old.jsonl"), format!("{old}\n")).unwrap();
        let r = req(port, b"GET /?run=old&profile=iphone-11 HTTP/1.1\r\nConnection: close\r\n\r\n");
        assert!(r.starts_with("HTTP/1.1 200") && r.contains("stale tab") && r.contains("window.close()") && !r.contains("<h1>hi</h1>"), "{r}");
        assert!(std::fs::read_to_string(root.join(".we/runs/old.jsonl")).unwrap().contains("\"stage\":\"stale-tab\""));
        for q in ["keep=1", "snapshot=1&pose=a&then=b"] {
            let r = req(port, format!("GET /?run=old&{q} HTTP/1.1\r\nConnection: close\r\n\r\n").as_bytes());
            assert!(r.ends_with("<h1>hi</h1>"), "{q}: {r}");
        }
        let r = req(
            port,
            b"GET /a.wasm HTTP/1.1\r\nAccept-Encoding: gzip, br\r\nConnection: close\r\n\r\n",
        );
        assert!(
            r.contains("Content-Encoding: br")
                && r.contains("application/wasm")
                && r.ends_with("BR"),
            "{r}"
        );
        let r = req(port, b"GET /a.wasm HTTP/1.1\r\nAccept-Encoding: gzip;q=1, deflate\r\nConnection: close\r\n\r\n");
        assert!(r.contains("Content-Encoding: gzip") && r.ends_with("GZ"), "{r}");
        assert!(
            req(
                port,
                b"GET /../secret HTTP/1.1\r\nConnection: close\r\n\r\n"
            )
            .starts_with("HTTP/1.1 403")
        );
        for p in ["..%5Csecret", "C:secret"] {
            assert!(req(port, format!("GET /{p} HTTP/1.1\r\nConnection: close\r\n\r\n").as_bytes()).starts_with("HTTP/1.1 403"), "{p}");
        }
        assert_eq!(live_servers(&root).len(), 1, "this process is alive and listening");
        assert!(pid_alive(std::process::id() as u64) && !pid_alive(999_999_999));
        let body = br#"{"stage":"boot","t":1}"#;
        let raw = format!(
            "POST /report HTTP/1.1\r\nReferer: http://localhost:{port}/?run=abc&q=1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let mut m = raw.into_bytes();
        m.extend_from_slice(body);
        assert!(req(port, &m).starts_with("HTTP/1.1 204"));
        let log = std::fs::read_to_string(root.join(".we/runs/abc.jsonl")).unwrap();
        assert!(
            log.contains("\"stage\":\"boot\"") && log.contains("\"run\":\"abc\""),
            "{log}"
        );
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x02\0\0\0\x03".to_vec();
        png.extend_from_slice(&[0; 8]);
        let mut m = format!("POST /snapshot?pose=front&run=abc HTTP/1.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", png.len()).into_bytes();
        m.extend_from_slice(&png);
        assert!(req(port, &m).starts_with("HTTP/1.1 201"));
        let side: Value = serde_json::from_str(
            &std::fs::read_to_string(root.join(".we/snapshots/abc/front.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            (side["width"].as_u64(), side["height"].as_u64()),
            (Some(2), Some(3))
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
