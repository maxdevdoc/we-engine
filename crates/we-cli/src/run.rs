//! `we devices`, `we run`, `we report`: open the page on a real target, correlate reports by run nonce,
//! summarise frame numbers, errors (with WE codes) and the stage timeline.

use crate::errors::{WeError, WeResult};
use crate::serve::{self, ServeOpts, ServerInfo, cert_covers_ip};
use crate::util::{nonce, round1, sanitize, state_dir, unix_ms};
use serde_json::{Value, json};
use std::net::{Ipv4Addr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- devices

#[derive(Debug, Clone)]
pub enum Device {
    MacChrome,
    MacSafari,
    WinChrome,
    Iphone {
        identifier: String,
        udid: String,
        name: String,
        model: String,
        os: String,
    },
}

impl Device {
    pub fn name(&self) -> String {
        match self {
            Device::MacChrome => "mac-chrome".into(),
            Device::MacSafari => "mac-safari".into(),
            Device::WinChrome => "win-chrome".into(),
            Device::Iphone { udid, .. } => format!("iphone:{udid}"),
        }
    }
    pub fn needs_tls(&self) -> bool {
        matches!(self, Device::Iphone { .. })
    }
}

/// The Chrome of this machine as a device name (default of commands that take an optional `--device`).
pub fn default_browser() -> &'static str {
    if cfg!(windows) { "win-chrome" } else { "mac-chrome" }
}

/// chrome.exe: `WE_CHROME`, else the usual install folders (all users, then this user).
fn win_chrome_exe() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("WE_CHROME").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|d| PathBuf::from(d).join("Google/Chrome/Application/chrome.exe"))
        .find(|p| p.is_file())
}

/// The Chrome started by this process for `win-chrome` (see [`launch`] and [`close_tabs`]).
static WIN_CHROME: std::sync::Mutex<Option<std::process::Child>> = std::sync::Mutex::new(None);

/// Raw `xcrun devicectl list devices` (JSON output) -> iOS devices.
pub fn ios_devices() -> WeResult<Vec<Value>> {
    let tmp = std::env::temp_dir().join(format!("we-devicectl-{}.json", std::process::id()));
    let st = Command::new("xcrun")
        .args(["devicectl", "list", "devices", "--json-output"])
        .arg(&tmp)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| WeError::new("WE-0306", format!("xcrun: {e}")))?;
    let txt = std::fs::read_to_string(&tmp).unwrap_or_default();
    let _ = std::fs::remove_file(&tmp);
    if !st.success() && txt.is_empty() {
        return Err(WeError::new(
            "WE-0306",
            "xcrun devicectl list devices failed",
        ));
    }
    let v: Value = serde_json::from_str(&txt).unwrap_or_default();
    let mut out = vec![];
    for d in v["result"]["devices"].as_array().into_iter().flatten() {
        let hw = &d["hardwareProperties"];
        if hw["platform"].as_str() != Some("iOS") {
            continue;
        }
        let cp = &d["connectionProperties"];
        let dp = &d["deviceProperties"];
        let tunnel = cp["tunnelState"].as_str().unwrap_or("");
        let devmode = dp["developerModeStatus"].as_str().unwrap_or("");
        let paired = cp["pairingState"].as_str() == Some("paired");
        let available = paired && devmode == "enabled" && tunnel != "unavailable";
        out.push(json!({
            "name": format!("iphone:{}", hw["udid"].as_str().unwrap_or("")),
            "kind": "ios-safari",
            "label": dp["name"], "model": hw["marketingName"], "os": dp["osVersionNumber"],
            "udid": hw["udid"], "identifier": d["identifier"],
            "transport": cp["transportType"], "tunnel": tunnel, "paired": paired, "developer_mode": devmode,
            "available": available,
            "why_unavailable": if available { Value::Null } else if !paired { json!("not paired") }
                else if devmode != "enabled" { json!("Developer Mode off") } else { json!("not reachable (cable/Wi-Fi, unlock)") },
        }));
    }
    Ok(out)
}

pub fn devices_json(root: &Path) -> Value {
    let app = |p: &str| Path::new(p).is_dir();
    if cfg!(windows) {
        let exe = win_chrome_exe();
        return json!({
            "devices": [{ "name": "win-chrome", "kind": "windows-browser", "app": "Google Chrome", "available": exe.is_some(), "path": exe }],
            "lan_ip": lan_ip().map(|i| i.to_string()),
            "servers": serve::live_servers(root).iter().map(|s| s.to_json()).collect::<Vec<_>>(),
            "errors": [],
        });
    }
    let mut list = vec![
        json!({ "name": "mac-chrome", "kind": "mac-browser", "app": "Google Chrome", "available": app("/Applications/Google Chrome.app") }),
        json!({ "name": "mac-safari", "kind": "mac-browser", "app": "Safari", "available": app("/Applications/Safari.app") }),
    ];
    let mut errs = vec![];
    match ios_devices() {
        Ok(v) => list.extend(v),
        Err(e) => errs.push(e.to_json()),
    }
    json!({
        "devices": list,
        "lan_ip": lan_ip().map(|i| i.to_string()),
        "servers": serve::live_servers(root).iter().map(|s| s.to_json()).collect::<Vec<_>>(),
        "errors": errs,
    })
}

/// How long `resolve_device` waits for an iPhone that is paired but not reachable right now (locked, Wi-Fi
/// asleep: `tunnel unavailable`). `WE_DEVICE_WAIT_S` overrides (0 = fail at once).
const DEVICE_WAIT_S: u64 = 45;

pub fn resolve_device(name: &str) -> WeResult<Device> {
    match name {
        "chrome" => resolve_device(default_browser()),
        "win-chrome" if cfg!(windows) => match win_chrome_exe() {
            Some(_) => Ok(Device::WinChrome),
            None => Err(WeError::new("WE-0303", "chrome.exe not found in Program Files or LocalAppData (set WE_CHROME to its path)")),
        },
        "mac-chrome" | "mac-safari" | "safari" if cfg!(windows) => Err(WeError::new("WE-0300", format!("'{name}' needs a Mac; on Windows use win-chrome"))),
        "mac-chrome" => Ok(Device::MacChrome),
        "mac-safari" | "safari" => Ok(Device::MacSafari),
        n if n == "iphone" || n.starts_with("iphone:") => {
            let want = n.strip_prefix("iphone:").unwrap_or("").to_lowercase();
            let wait = std::env::var("WE_DEVICE_WAIT_S").ok().and_then(|v| v.parse().ok()).unwrap_or(DEVICE_WAIT_S);
            let t0 = Instant::now();
            let mut tries = 0u32;
            loop {
                tries += 1;
                let devs = ios_devices()?;
                match pick_iphone(&want, &devs) {
                    Ok(d) => {
                        if tries > 1 {
                            log(&format!("iPhone reachable after {:.0} s", t0.elapsed().as_secs_f32()));
                        }
                        return Ok(d);
                    }
                    Err((e, transient)) => {
                        if !transient || t0.elapsed().as_secs() >= wait {
                            let e = if transient && tries > 1 {
                                let m = format!("{} (still unreachable after waiting {} s: unlock the iPhone, keep Safari/Wi-Fi awake)", e.message, t0.elapsed().as_secs());
                                WeError { message: m, ..e }
                            } else {
                                e
                            };
                            return Err(e);
                        }
                        if tries == 1 {
                            log(&format!("{}: waiting up to {wait} s; unlock the iPhone (screen on), same Wi-Fi as this Mac", e.message));
                        }
                        // a devicectl request to the device itself often brings its tunnel back (Wi-Fi asleep)
                        if let Some(id) = devs.iter().find(|d| d["available"] != true && d["paired"] == true).and_then(|d| d["identifier"].as_str()) {
                            wake_tunnel(id);
                        }
                        std::thread::sleep(Duration::from_secs(3));
                    }
                }
            }
        }
        _ => Err(WeError::new("WE-0300", format!("unknown device '{name}'"))),
    }
}

/// Asks devicectl for the device's details (bounded to 10 s): establishes the CoreDevice tunnel when it can.
fn wake_tunnel(identifier: &str) {
    let Ok(mut c) = Command::new("xcrun")
        .args(["devicectl", "device", "info", "details", "--device", identifier])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(10) {
        if c.try_wait().ok().flatten().is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let _ = c.kill();
    let _ = c.wait();
}

/// The iPhone `want` names (empty: the first available one) among `devs` (`ios_devices`). Err: the WE-0301 and
/// whether waiting may help (paired, Developer Mode on, only the tunnel is down).
pub fn pick_iphone(want: &str, devs: &[Value]) -> Result<Device, (WeError, bool)> {
    let matches = |d: &&Value| {
        let hay = [&d["udid"], &d["identifier"], &d["label"], &d["model"]];
        want.is_empty() || hay.iter().any(|h| h.as_str().is_some_and(|s| s.to_lowercase() == want || s.to_lowercase().contains(want)))
    };
    let m = devs.iter().filter(matches).find(|d| want.is_empty() && d["available"] == true || !want.is_empty());
    let reachable_later = |d: &Value| d["paired"] == true && d["developer_mode"] == "enabled";
    let Some(d) = m else {
        // nothing available: waiting helps when a paired phone with Developer Mode is merely unreachable
        let transient = want.is_empty() && devs.iter().any(reachable_later);
        return Err((
            WeError::new("WE-0301", format!("no {} iPhone among {} known", if want.is_empty() { "available" } else { want }, devs.len()))
                .detail(json!({ "devices": devs })),
            transient,
        ));
    };
    if d["available"] != true {
        return Err((
            WeError::new("WE-0301", format!("{} {}: {}", d["label"], d["model"], d["why_unavailable"])).detail(d.clone()),
            reachable_later(d),
        ));
    }
    let s = |k: &str| d[k].as_str().unwrap_or("").to_string();
    Ok(Device::Iphone { identifier: s("identifier"), udid: s("udid"), name: s("label"), model: s("model"), os: s("os") })
}

/// LAN IPv4 that phones on the same Wi-Fi can reach.
/// Order: `WE_LAN_IP` env → physical interfaces (en0, en1, … via `ipconfig getifaddr`, see
/// [`crate::cert::physical_ipv4s`]) → default-route lookup. The route lookup alone is wrong when a VPN
/// (utun*) owns the default route: phones on the LAN cannot reach the VPN address.
pub fn lan_ip() -> Option<Ipv4Addr> {
    if let Some((_, ip)) = crate::cert::physical_ipv4s().into_iter().next() {
        return Some(ip);
    }
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    match s.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// macOS Bonjour name (`scutil --get LocalHostName`).
pub fn local_hostname() -> Option<String> {
    let o = Command::new("scutil")
        .args(["--get", "LocalHostName"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let h = String::from_utf8_lossy(&o.stdout).trim().to_string();
    (o.status.success() && !h.is_empty()).then_some(h)
}

// ---------------------------------------------------------------- run

#[derive(Debug, Clone)]
pub struct RunOpts {
    pub root: PathBuf,
    pub device: String,
    pub query: Option<String>,
    pub timeout_s: Option<u64>,
    pub port: Option<u16>,
    pub host: Option<String>,
    pub dist: Option<PathBuf>,
    pub dry_run: bool,
    /// leave the browser tab open after the report (default: close it)
    pub keep_open: bool,
}

fn log(m: &str) {
    eprintln!("we run: {m}");
}

/// Reuse a live `we serve` with the right scheme, else start one in this process.
/// https: the TLS leaf is checked first (reissued for the current network if needed, see crate::cert);
/// a live server is not reused after a reissue (it still serves the old leaf).
pub fn ensure_server(
    root: &Path,
    port: Option<u16>,
    dist: Option<&Path>,
    tls: bool,
) -> WeResult<(ServerInfo, bool)> {
    let mut so = ServeOpts::defaults(root);
    let mut reissued = false;
    let mut cert = Value::Null;
    if tls {
        cert = crate::cert::ensure_for_serve(&so.cert, &so.key, true)?;
        reissued = cert["status"] == "reissued";
        so.auto_cert = false;
    }
    if let Some(mut s) = serve::live_servers(root)
        .into_iter()
        .find(|s| s.tls == tls && port.is_none_or(|p| p == s.port))
        .filter(|_| !reissued && serve::NET.get().is_none())
    {
        s.cert = cert;
        return Ok((s, false));
    }
    so.https = tls;
    so.quiet = true;
    if let Some(d) = dist {
        so.dist = d.to_path_buf();
    }
    let ports: Vec<u16> = match port {
        Some(p) => vec![p],
        None => serve::PORT_RANGE.collect(),
    };
    let mut last = None;
    for p in ports {
        so.port = p;
        match serve::start(&so) {
            Ok(mut i) => {
                i.cert = cert;
                return Ok((i, true));
            }
            Err(e) if e.code == "WE-0200" => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| WeError::new("WE-0200", "no free port")))
}

/// Host for the page URL. Mac browsers: localhost. iPhone: `--host` if given, else the IP literal of the
/// first physical interface (the phone must be on that network; it may not resolve `<name>.local`).
/// Warns WE-0203 when the TLS leaf does not list that IP.
pub fn pick_host(root: &Path, dev: &Device, host: Option<&str>, warnings: &mut Vec<Value>) -> WeResult<String> {
    if let Some(h) = host {
        return Ok(h.to_string());
    }
    if !dev.needs_tls() {
        return Ok("localhost".into());
    }
    let ip = lan_ip().ok_or_else(|| WeError::new("WE-0304", "no LAN IPv4"))?;
    let cert = ServeOpts::defaults(root).cert;
    if cert_covers_ip(&cert, ip) == Some(false) {
        warnings.push(
            WeError::new("WE-0203", format!("{ip} not in subjectAltName of {}", cert.display())).to_json(),
        );
    }
    Ok(ip.to_string())
}

/// Command that opens `url` on the device.
pub fn launch_cmd(dev: &Device, url: &str) -> Vec<String> {
    let url = url.to_string();
    match dev {
        // WE_CHROME_PROFILE=<dir>: a separate Chrome instance with its own profile and no background throttling
        // (occluded/hidden windows keep rendering at full rate): measurements on a Mac shared with other
        // windows or agents. Without it: the user's Chrome.
        Device::MacChrome => match std::env::var("WE_CHROME_PROFILE").ok().filter(|d| !d.is_empty()) {
            Some(dir) => vec![
                "open".into(),
                "-n".into(),
                "-a".into(),
                "Google Chrome".into(),
                "--args".into(),
                format!("--user-data-dir={dir}"),
                "--no-first-run".into(),
                "--no-default-browser-check".into(),
                "--disable-backgrounding-occluded-windows".into(),
                "--disable-renderer-backgrounding".into(),
                "--disable-background-timer-throttling".into(),
                url,
            ],
            None => vec!["open".into(), "-a".into(), "Google Chrome".into(), url],
        },
        Device::MacSafari => vec!["open".into(), "-a".into(), "Safari".into(), url],
        // Its own profile and process: `close_tabs` can end it without touching the user's Chrome, and a covered
        // window keeps its frame rate (Chrome gives a covered window about 1 frame/s, too few to finish loading).
        Device::WinChrome => {
            let profile = std::env::var("WE_CHROME_PROFILE").ok().filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("we-chrome-profile"));
            vec![
                win_chrome_exe().unwrap_or_else(|| "chrome.exe".into()).display().to_string(),
                format!("--user-data-dir={}", profile.display()),
                "--no-first-run".into(),
                "--no-default-browser-check".into(),
                "--disable-backgrounding-occluded-windows".into(),
                "--disable-renderer-backgrounding".into(),
                "--disable-background-timer-throttling".into(),
                "--new-window".into(),
                url,
            ]
        }
        Device::Iphone { identifier, .. } => vec![
            "xcrun".into(),
            "devicectl".into(),
            "device".into(),
            "process".into(),
            "launch".into(),
            "--device".into(),
            identifier.clone(),
            "--terminate-existing".into(),
            "--payload-url".into(),
            url,
            "com.apple.mobilesafari".into(),
        ],
    }
}

pub fn shell_join(cmd: &[String]) -> String {
    cmd.iter()
        .map(|a| if a.contains([' ', '?', '&']) { format!("'{a}'") } else { a.clone() })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Closes the browser tabs this run opened (URL contains `run=<id>` exactly). Best-effort, never blocks
/// more than 5 s: Chrome and Safari via AppleScript (only if the app is already running); iPhone: nothing
/// (the next launch uses --terminate-existing). Returns `{closed}` or a WE-0307 warning.
pub fn close_tabs(dev: &Device, run_id: &str) -> Value {
    let app = match dev {
        Device::MacChrome => "Google Chrome",
        Device::MacSafari => "Safari",
        Device::WinChrome => return close_win_chrome(),
        Device::Iphone { .. } => return json!({ "closed": 0, "skipped": "iphone" }),
    };
    let id = sanitize(run_id);
    let script = format!(
        r#"set n to 0
if application "{app}" is running then
  tell application "{app}"
    repeat with w in (every window)
      repeat with i from (count of tabs of w) to 1 by -1
        set u to URL of tab i of w
        if u is not missing value and ((u contains "run={id}&") or (u contains "run={id}#") or (u ends with "run={id}")) then
          close tab i of w
          set n to n + 1
        end if
      end repeat
    end repeat
  end tell
end if
return n"#
    );
    let warn = |m: String| json!({ "closed": 0, "warning": WeError::new("WE-0307", m).to_json() });
    let child = Command::new("osascript")
        .args(["-e", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return warn(format!("osascript: {e}")),
    };
    let t = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if t.elapsed() < Duration::from_secs(5) => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return warn(format!("osascript to {app} did not finish in 5 s (automation permission prompt?)"));
            }
        }
    }
    let o = match child.wait_with_output() {
        Ok(o) => o,
        Err(e) => return warn(e.to_string()),
    };
    if !o.status.success() {
        return warn(format!("{app}: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    json!({ "closed": String::from_utf8_lossy(&o.stdout).trim().parse::<u64>().unwrap_or(0) })
}

/// Ends the Chrome that [`launch`] started. Without `/F` Chrome closes its windows itself and keeps the profile (and
/// with it the shader cache) intact; the hard way follows after 5 s.
fn close_win_chrome() -> Value {
    let Some(mut c) = WIN_CHROME.lock().unwrap().take() else { return json!({ "closed": 0 }) };
    let pid = c.id().to_string();
    let taskkill = |force: bool| {
        let mut k = Command::new("taskkill");
        k.args(["/PID", &pid, "/T"]).stdout(Stdio::null()).stderr(Stdio::null());
        if force {
            k.arg("/F");
        }
        let _ = k.status();
    };
    taskkill(false);
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(5) {
        if let Ok(Some(_)) = c.try_wait() {
            return json!({ "closed": 1 });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    taskkill(true);
    let _ = c.wait();
    json!({ "closed": 1, "forced": true })
}

/// Runs the launch command; WE-0303 on failure. `devicectl` sometimes reports CoreDeviceError 10004 ("the process
/// identifier of the launched application could not be determined") right after Safari closed its last tab; the
/// same command a few seconds later works, so that one is retried (up to 3 attempts).
pub fn launch(cmd: &[String]) -> WeResult<()> {
    let shell = shell_join(cmd);
    if cfg!(windows) {
        // chrome.exe is the browser itself and runs until its window closes: start it and go on
        let child = Command::new(&cmd[0]).args(&cmd[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        let child = child.map_err(|e| WeError::new("WE-0303", format!("{}: {e}", cmd[0])).detail(json!({ "cmd": shell })))?;
        *WIN_CHROME.lock().unwrap() = Some(child);
        return Ok(());
    }
    let mut attempt = 0;
    let out = loop {
        attempt += 1;
        let out = Command::new(&cmd[0])
            .args(&cmd[1..])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| WeError::new("WE-0303", format!("{}: {e}", cmd[0])).detail(json!({ "cmd": shell })))?;
        if out.status.success() || attempt >= 3 || !String::from_utf8_lossy(&out.stderr).contains("10004") {
            break out;
        }
        eprintln!("we run: devicectl CoreDeviceError 10004 (attempt {attempt}), retrying in 3 s");
        std::thread::sleep(Duration::from_secs(3));
    };
    if !out.status.success() {
        return Err(WeError::new("WE-0303", format!("launch failed ({})", out.status))
            .detail(json!({ "cmd": shell, "stderr": String::from_utf8_lossy(&out.stderr).chars().take(2000).collect::<String>() })));
    }
    Ok(())
}

/// Tabs the page closed itself (iPhone Safari tabs are out of AppleScript's reach): `tab-close` beacons
/// without a `tab-still-open` beacon (sent 1.2 s after `window.close()` if the page is still alive).
pub fn page_closed_tabs(log_path: &Path) -> usize {
    let count = |st: &str| read_lines(log_path).iter().filter(|l| l["stage"] == st).count();
    let t = Instant::now();
    while count("tab-close") == 0 && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(200));
    }
    if count("tab-close") == 0 {
        return 0;
    }
    std::thread::sleep(Duration::from_millis(2000));
    count("tab-close").saturating_sub(count("tab-still-open"))
}

/// How long to wait for the device to request the page after `devicectl` returned.
const SERVED_WAIT: Duration = Duration::from_secs(15);
const MAX_LAUNCHES: usize = 3;

fn current_port(attempts: &[Value], default: u16) -> u16 {
    attempts.last().and_then(|a| a["port"].as_u64()).map(|p| p as u16).unwrap_or(default)
}

fn served_in(log_path: &Path) -> bool {
    read_lines(log_path).iter().any(|l| matches!(l["stage"].as_str(), Some("served" | "shell" | "boot")))
}

/// TLS handshakes on `port` that the client aborted since `since_ms` (the browser rejected our certificate).
pub fn tls_rejections(root: &Path, port: u16, since_ms: u64) -> Vec<Value> {
    read_lines(&state_dir(root).join("tls-errors.jsonl"))
        .into_iter()
        // only certificate alerts count: resets/EOFs happen when Safari is killed by --terminate-existing or
        // when `we` probes its own server from 127.0.0.1
        .filter(|l| l["port"].as_u64() == Some(port as u64) && l["_t"].as_u64().unwrap_or(0) >= since_ms)
        .filter(|l| l["error"].as_str().is_some_and(|e| e.contains("alert")) && l["ip"] != "127.0.0.1")
        .collect()
}

/// https ports on which this device has loaded a page before (newest first): Safari keeps a per-origin
/// certificate exception when the dev CA itself is not trusted, so these keep working while new ports fail.
pub fn good_ports(root: &Path, device: &str) -> Vec<u16> {
    let p = state_dir(root).join("device-origins.json");
    let mut v: Vec<u16> = std::fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|j| j[device].as_array().map(|a| a.iter().filter_map(|x| x.as_u64().map(|x| x as u16)).collect()))
        .unwrap_or_default();
    if v.is_empty() {
        // bootstrap from past run logs
        let mut found: Vec<(std::time::SystemTime, u16)> = vec![];
        for (id, mtime) in list_runs(root) {
            let lines = read_lines(&state_dir(root).join("runs").join(format!("{id}.jsonl")));
            let Some(meta) = lines.iter().find(|l| l["stage"] == "we-run") else { continue };
            if meta["device"].as_str() != Some(device) {
                continue;
            }
            let url = meta["url"].as_str().unwrap_or("");
            let port = url.strip_prefix("https://").and_then(|r| r.split(['/', '?']).next()).and_then(|h| h.rsplit(':').next()).and_then(|p| p.parse::<u16>().ok());
            if let Some(port) = port
                && lines.iter().any(|l| matches!(l["stage"].as_str(), Some("served" | "shell" | "boot")))
            {
                found.push((mtime, port));
            }
        }
        found.sort_by_key(|x| std::cmp::Reverse(x.0));
        for (_, p) in found {
            if !v.contains(&p) {
                v.push(p);
            }
        }
    }
    v
}

fn remember_good_port(root: &Path, device: &str, port: u16) {
    let p = state_dir(root).join("device-origins.json");
    let mut j: Value = std::fs::read_to_string(&p).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| json!({}));
    let mut v = good_ports(root, device);
    v.retain(|x| *x != port);
    v.insert(0, port);
    v.truncate(8);
    j[device] = json!(v);
    let _ = std::fs::write(&p, j.to_string());
}

/// Launches the page and, on iPhone, confirms the device actually requested it (`served`). Relaunches when
/// nothing arrived; when Safari rejected the certificate on this port (TLS alert), moves to a port where this
/// device loaded pages before (`we run --port` is then overridden, with a warning) or fails with WE-0311.
#[allow(clippy::too_many_arguments)]
pub fn launch_confirmed(root: &Path, dist: Option<&Path>, dev: &Device, url: &str, port: u16, log_path: &Path, warnings: &mut Vec<Value>) -> WeResult<Vec<Value>> {
    if !dev.needs_tls() {
        launch(&launch_cmd(dev, url))?;
        return Ok(vec![]);
    }
    let mut attempts: Vec<Value> = vec![];
    let (mut url, mut port) = (url.to_string(), port);
    let mut tried_ports = vec![port];
    for n in 1..=MAX_LAUNCHES {
        let since = unix_ms();
        let t = Instant::now();
        launch(&launch_cmd(dev, &url))?;
        let launch_ms = t.elapsed().as_millis() as u64;
        let deadline = Instant::now() + SERVED_WAIT;
        let mut outcome = "no-request";
        while Instant::now() < deadline {
            if served_in(log_path) {
                outcome = "served";
                break;
            }
            if !tls_rejections(root, port, since).is_empty() {
                outcome = "certificate-rejected";
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        attempts.push(json!({ "n": n, "port": port, "launch_ms": launch_ms, "result": outcome, "wait_ms": t.elapsed().as_millis() as u64 }));
        log(&format!("launch {n}: port {port}: {outcome} ({} ms)", t.elapsed().as_millis()));
        match outcome {
            "served" => return Ok(attempts),
            "certificate-rejected" => {
                let next = good_ports(root, &dev.name()).into_iter().find(|p| !tried_ports.contains(p));
                let Some(next) = next else {
                    return Err(WeError::new(
                        "WE-0311",
                        format!("{} rejected the dev TLS certificate on port {port} (TLS alert) and no port has worked on this device before", dev.name()),
                    )
                    .detail(json!({ "launch_attempts": attempts, "tls": tls_rejections(root, port, since) })));
                };
                ensure_server(root, Some(next), dist, true)?;
                warnings.push(
                    WeError::new("WE-0311", format!("certificate rejected on port {port}; switched to port {next}, where this device loaded pages before"))
                        .to_json(),
                );
                url = url.replacen(&format!(":{port}/"), &format!(":{next}/"), 1);
                port = next;
                tried_ports.push(next);
            }
            _ => {} // relaunch the same URL
        }
    }
    Ok(attempts)
}

pub fn run(o: &RunOpts) -> WeResult<Value> {
    let dev = resolve_device(&o.device)?;
    let tls = dev.needs_tls();
    let mut warnings = vec![];
    let run_id = nonce();
    let (server, started) = if o.dry_run {
        match serve::live_servers(&o.root)
            .into_iter()
            .find(|s| s.tls == tls)
        {
            Some(s) => (s, false),
            None => {
                let free = |p: &u16| std::net::TcpListener::bind(("0.0.0.0", *p)).is_ok();
                let port = o
                    .port
                    .or_else(|| serve::PORT_RANGE.into_iter().find(free))
                    .unwrap_or(*serve::PORT_RANGE.start());
                (
                    ServerInfo {
                        port,
                        tls,
                        pid: 0,
                        dist: PathBuf::new(),
                        cert: Value::Null,
                    },
                    false,
                )
            }
        }
    } else {
        ensure_server(&o.root, o.port, o.dist.as_deref(), tls)?
    };
    let host = pick_host(&o.root, &dev, o.host.as_deref(), &mut warnings)?;
    let scheme = if tls { "https" } else { "http" };
    let mut url = format!("{scheme}://{host}:{}/?run={run_id}", server.port);
    if let Some(q) = o
        .query
        .as_deref()
        .map(|q| q.trim_start_matches(['?', '&']))
        .filter(|q| !q.is_empty())
    {
        url.push('&');
        url.push_str(q);
    }
    if o.keep_open {
        url.push_str("&keep=1"); // the page would otherwise close its own tab after the report
    }
    let cmd = launch_cmd(&dev, &url);
    let shell = shell_join(&cmd);
    if o.dry_run {
        return Ok(json!({
            "ok": true, "dry_run": true, "run": run_id, "device": dev.name(), "url": url, "cmd": shell,
            "server": { "port": server.port, "tls": tls, "running": server.pid != 0,
                        "start_with": if server.pid == 0 { json!(format!("we serve{} --port {}", if tls { " --https" } else { "" }, server.port)) } else { Value::Null } },
            "host_candidates": crate::cert::physical_ipv4s().iter().map(|(i, ip)| json!({ "if": i, "ip": ip.to_string() })).collect::<Vec<_>>(),
            "warnings": warnings,
        }));
    }
    let state = state_dir(&o.root);
    let log_path = state.join("runs").join(format!("{run_id}.jsonl"));
    let _ = std::fs::create_dir_all(state.join("runs"));
    let meta = json!({ "stage": "we-run", "run": run_id, "device": dev.name(), "url": url, "cmd": shell, "_t": unix_ms(),
                       "server": server.to_json(), "server_started_here": started });
    if server.cert["status"] == "reissued" {
        warnings.push(json!({ "code": "info", "message": format!("TLS leaf reissued for this network, added {}", server.cert["added"]) }));
    }
    let _ = std::fs::write(&log_path, format!("{meta}\n"));
    log(&format!("{} -> {shell}", dev.name()));
    let t0 = Instant::now();
    let attempts = launch_confirmed(&o.root, o.dist.as_deref(), &dev, &url, server.port, &log_path, &mut warnings)?;
    let timeout = Duration::from_secs(o.timeout_s.unwrap_or(if tls { 120 } else { 60 }));
    log(&format!(
        "waiting for report run={run_id} (timeout {}s)",
        timeout.as_secs()
    ));
    loop {
        let lines = read_lines(&log_path);
        let s = summarize(&run_id, &lines);
        if s["done"] == true || t0.elapsed() > timeout {
            let mut s = s;
            s["wall_ms"] = json!(t0.elapsed().as_millis() as u64);
            if dev.needs_tls() {
                s["launch_attempts"] = json!(attempts);
                if s["stages"].as_array().is_some_and(|a| a.iter().any(|x| x["stage"] == "served")) {
                    remember_good_port(&o.root, &dev.name(), current_port(&attempts, server.port));
                }
            }
            if !o.keep_open {
                let c = close_tabs(&dev, &run_id);
                if !c["warning"].is_null() {
                    log(&format!("{}", c["warning"]["message"]));
                    warnings.push(c["warning"].clone());
                }
                s["tabs_closed"] = c["closed"].clone();
                if dev.needs_tls() {
                    s["tabs_closed"] = json!(page_closed_tabs(&log_path));
                }
            }
            // Engine stamp: is the page running what dist/we-build.json says was built? (crate::stamp)
            if s["done"] == true && !server.dist.as_os_str().is_empty() {
                let page = s["engine_rev"].as_str().map(String::from);
                let (err, warn) = crate::stamp::check_run(&server.dist, page.as_deref());
                if let Some(w) = warn {
                    warnings.push(w);
                }
                if let Some(e) = err {
                    s["ok"] = json!(false);
                    s["fatal"] = e.to_json();
                }
            }
            if !warnings.is_empty() {
                s["warnings"] = json!(warnings);
            }
            let _ = std::fs::write(
                state.join("runs").join(format!("{run_id}.result.json")),
                s.to_string(),
            );
            if s["ok"] == true {
                return Ok(s);
            }
            if s["done"] != true {
                return Err(no_report_error(&s, timeout.as_secs()).detail(s));
            }
            let code = s["fatal"]["code"]
                .as_str()
                .and_then(crate::errors::lookup)
                .map(|e| e.0)
                .unwrap_or("WE-0005");
            let msg = s["fatal"]["message"]
                .as_str()
                .unwrap_or("page failed")
                .to_string();
            return Err(WeError::new(code, msg).detail(s));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Timeout without a final report, classified by how far the page got:
/// WE-0308 the browser never requested the page, WE-0309 the page was served but none of its JS reported
/// (no `shell`/`boot` beacon), else WE-0302 (look at the last stage).
pub fn no_report_error(s: &Value, timeout_s: u64) -> WeError {
    let stages: Vec<&str> = s["stages"].as_array().into_iter().flatten().filter_map(|x| x["stage"].as_str()).collect();
    let has = |n: &str| stages.contains(&n);
    if stages.is_empty() || !(has("served") || has("shell") || has("boot")) {
        return WeError::new(
            "WE-0308",
            format!("the browser never requested the page within {timeout_s}s (no `served` stage): it did not open the URL"),
        );
    }
    if !has("shell") && !has("boot") {
        return WeError::new(
            "WE-0309",
            format!("the page was served but its JS never reported within {timeout_s}s (no `shell`/`boot` beacon)"),
        );
    }
    let last = stages.iter().rev().find(|x| !matches!(**x, "served" | "not-found")).copied().unwrap_or("");
    // rAF per second of page time from the last heartbeat: a hidden/occluded tab gets ~0 (browsers pause rAF)
    let hb = &s["last_heartbeat"];
    let fps = hb["raf"].as_f64().zip(hb["t"].as_f64()).map(|(r, t)| r / (t / 1000.0).max(1.0));
    let why = match (hb["vis"].as_str(), fps) {
        (Some("hidden"), _) => " — the tab was hidden (rAF paused): keep the browser window visible / the iPhone unlocked".to_string(),
        (_, Some(f)) if f < 2.0 => format!(" — only {f:.1} rAF/s: tab throttled (window covered, minimized, other Space) or the build is far too slow (debug wasm in Safari)"),
        _ => String::new(),
    };
    WeError::new("WE-0302", format!("no final report after {timeout_s}s; last stage: \"{last}\"{why}"))
}

pub fn read_lines(p: &Path) -> Vec<Value> {
    std::fs::read_to_string(p)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn f(v: &Value) -> Value {
    v.as_f64().map(|x| json!(round1(x))).unwrap_or(Value::Null)
}

/// Classifies one report line into an error (code + message), if it is one.
fn classify(l: &Value) -> Option<(Value, bool)> {
    let st = l["stage"].as_str().unwrap_or("");
    let s = |k: &str| l[k].as_str().unwrap_or("").to_string();
    let (code, msg, fatal) = match st {
        "shader-error" => {
            let msgs = l["msgs"].to_string();
            let c = if msgs.contains("cannot be used as the type of a 'let'") {
                "WE-0002"
            } else {
                "WE-0003"
            };
            (
                c,
                format!(
                    "shader {} {}",
                    s("label"),
                    l["msgs"][0].as_str().unwrap_or("")
                ),
                false,
            )
        }
        "gpu-error" => ("WE-0006", s("error"), false),
        // engine warnings with their own code (physics WE-09xx): listed, not fatal
        "warning" if l["code"].is_string() => {
            let c = crate::errors::lookup(&s("code")).map(|e| e.0).unwrap_or("WE-0005");
            (c, s("error"), false)
        }
        "stall" => (
            "WE-0310",
            format!(
                "engine not started {}s after load (document {}, {}); resources: {}",
                l["after_s"], s("ready"), s("visible"), l["resources"].to_string().chars().take(400).collect::<String>()
            ),
            false,
        ),
        "shell-error" => ("WE-0005", format!("{} at {}:{}", s("error"), s("file"), l["line"]), false),
        "mapped-range-short" => (
            "WE-0008",
            format!(
                "getMappedRange gave {} of {} bytes{} (buffer {} B, usage {}, mapState {}, destroyed by {}, mappedAtCreation {}, label '{}'); GPU live ~{} MB",
                l["got"], l["want"], if l["err"].is_string() { format!(" [{}]", s("err")) } else { String::new() },
                if l["size"].is_null() { &l["buffer_size"] } else { &l["size"] }, l["usage"], l["map_state"], l["destroyed_by"],
                l["mapped_at_creation"], s("label"), if l["live_mb"].is_null() { &l["gpu_live_mb"] } else { &l["live_mb"] }
            ),
            false,
        ),
        "page-error" => (
            "WE-0005",
            format!("{} at {}:{}:{} (GPU live ~{} MB, raf {}) {}", s("error"), s("file"), l["line"], l["col"], if l["live_mb"].is_null() { &l["gpu_live_mb"] } else { &l["live_mb"] }, l["raf"], s("stack")),
            false,
        ),
        "console-error" => ("WE-0005", s("msg"), false),
        "unhandledrejection" => ("WE-0005", s("error"), false),
        "device-lost" if s("reason") != "destroyed" => {
            ("WE-0004", format!("{} {}", s("reason"), s("message")), true)
        }
        "adapter" if l["error"].is_string() => {
            ("WE-0001", format!("adapter: {}", s("error")), true)
        }
        "" if l["code"].is_string() || l["error"].is_string() => {
            let c = l["code"]
                .as_str()
                .or_else(|| s("error").contains("WE-0001").then_some("WE-0001"))
                .unwrap_or("WE-0005");
            let c = crate::errors::lookup(c).map(|e| e.0).unwrap_or("WE-0005");
            (c, s("error"), true)
        }
        _ => return None,
    };
    let mut e = json!({ "code": code, "message": msg.chars().take(600).collect::<String>(), "hint": crate::errors::hint(code), "t": f(&l["t"]) });
    for k in ["msgs", "ctx"] {
        if !l[k].is_null() {
            e[k] = l[k].clone();
        }
    }
    Some((e, fatal))
}

/// Where the time to the first frame went, from the stage beacons (page clock, ms): wasm download (resource
/// timing), wasm compile + instantiate (download end → Rust `main`), app build (→ the engine's adapter request),
/// adapter and device requests, and device → first frame (Startup systems, first pipelines).
fn startup(stages: &[Value]) -> Value {
    let at = |name: &str| stages.iter().find(|s| s["stage"] == name);
    let t = |name: &str| at(name).and_then(|s| s["t"].as_f64());
    let main = at("main");
    let wasm = main.map(|m| &m["wasm"]).filter(|w| w.is_object()).or_else(|| at("adapter-engine").map(|a| &a["wasm"]).filter(|w| w.is_object()));
    let (ws, we) = (wasm.and_then(|w| w["fetch_start"].as_f64()), wasm.and_then(|w| w["response_end"].as_f64()));
    let adapter_req = at("adapter-engine").and_then(|a| a["request_t"].as_f64());
    let d = |a: Option<f64>, b: Option<f64>| a.zip(b).map(|(a, b)| ((b - a).max(0.0)).round());
    json!({
        "js_boot_ms": t("boot"),
        "wasm_download_ms": d(ws, we),
        "wasm_bytes": wasm.map(|w| w["transfer"].clone()),
        "wasm_compile_ms": d(we, t("main")),
        "app_build_ms": d(t("main"), adapter_req),
        "adapter_ms": at("adapter-engine").and_then(|a| a["ms"].as_f64()),
        "device_request_ms": at("device").and_then(|a| a["request_ms"].as_f64()),
        "app_finish_ms": d(t("device"), t("wasm-start")),
        "to_first_frame_ms": d(t("wasm-start"), t("first-frame")),
        "device_at_ms": t("device"),
        "first_frame_ms": t("first-frame"),
        "note": "page clock from navigation; wasm_compile_ms = download end -> Rust main (compile + instantiate); app_build_ms = main -> engine requestAdapter; adapter/device = await times",
    })
}

/// Compact run summary from the run log lines.
pub fn summarize(run: &str, lines: &[Value]) -> Value {
    let meta = lines.iter().find(|l| l["stage"] == "we-run");
    let fin = lines.iter().find(|l| l.get("frame_ms_p50").is_some());
    let mut errors = vec![];
    let mut fatal = Value::Null;
    let mut stages = vec![];
    let mut hb = 0;
    let mut last_hb = Value::Null;
    let mut snaps = vec![];
    let mut adapter = Value::Null;
    for l in lines {
        if let Some((e, is_fatal)) = classify(l) {
            if is_fatal && fatal.is_null() {
                fatal = e.clone();
            }
            if errors.len() < 20 {
                errors.push(e);
            }
        }
        match l["stage"].as_str() {
            Some("heartbeat") => {
                hb += 1;
                last_hb = json!({ "t": f(&l["t"]), "raf": l["raf"], "canvas": l["canvas"], "fixed": l["fixed"], "vis": l["vis"], "focus": l["focus"] });
            }
            Some("we-run") => {}
            Some("snapshot") => snaps.push(json!({ "pose": l["pose"], "path": l["path"], "width": l["width"], "height": l["height"] })),
            Some(st) => {
                if st == "adapter" {
                    adapter = json!({ "features": l["features"], "limits": l["limits"], "info": l["info"] });
                }
                let mut e = json!({ "stage": st, "t": f(&l["t"]) });
                // what each governor decision changed (every knob, old -> new) and the startup timeline details
                for k in ["line", "wasm", "request_ms", "request_t", "ms", "required_limits"] {
                    if !l[k].is_null() && matches!(st, "governor-decision" | "main" | "adapter-engine" | "device") {
                        e[k] = l[k].clone();
                    }
                }
                stages.push(e)
            }
            None => {}
        }
    }
    if let Some(fl) = fin {
        stages.push(json!({ "stage": "first-frame", "t": f(&fl["first_frame_ms"]) }));
        // final report has no page clock: place it by server receive time relative to the boot beacon
        if let Some(b) = lines.iter().find(|l| l["stage"] == "boot")
            && let (Some(bt), Some(b0), Some(ft)) =
                (b["t"].as_f64(), b["_t"].as_f64(), fl["_t"].as_f64())
        {
            stages.push(json!({ "stage": "final-report", "t": round1(bt + ft - b0) }));
        }
    }
    stages.sort_by(|a, b| {
        a["t"]
            .as_f64()
            .unwrap_or(f64::MAX)
            .total_cmp(&b["t"].as_f64().unwrap_or(f64::MAX))
    });
    let done = fin.is_some() || !fatal.is_null();
    let ok = fin.is_some() && fatal.is_null();
    let mut out = json!({
        "ok": ok, "done": done, "run": run,
        "device": meta.map(|m| m["device"].clone()).unwrap_or(Value::Null),
        "url": meta.map(|m| m["url"].clone()).unwrap_or(Value::Null),
        "errors": errors, "stages": stages, "heartbeats": hb, "last_heartbeat": last_hb,
    });
    if !fatal.is_null() {
        out["fatal"] = fatal;
    }
    if !snaps.is_empty() {
        out["snapshots"] = json!(snaps);
    }
    if let Some(r) = fin {
        out["frame_ms"] = json!({ "p50": f(&r["frame_ms_p50"]), "p95": f(&r["frame_ms_p95"]), "max": f(&r["frame_ms_max"]) });
        for k in ["first_frame_ms", "steady_frame_ms", "load_ms", "scene_ready_ms"] {
            if !r[k].is_null() || k != "scene_ready_ms" {
                out[k] = f(&r[k]);
            }
        }
        // Page-specific numbers (e.g. cluster-forest: source/drawn triangles) pass through as-is.
        for k in ["scene", "wgsl_compat", "cpu_ms", "cpu_phases_ms", "cpu_render_split_ms", "physics", "gpu_passes_ms", "gpu_passes_p95_ms", "frame_pace", "engine_rev"] {
            if r[k].is_object() || r[k].is_string() {
                out[k] = r[k].clone();
            }
        }
        // we-quality: GPU timestamps and the governor (compact; full log in `we report --raw`).
        if r["gpu_ms"].is_object() {
            let g = &r["gpu_ms"];
            out["gpu_ms"] = json!({ "p50": g["p50"], "p95": g["p95"], "max": g["max"], "samples": g["samples"],
                                    "source": g["source"], "reason": g["reason"] });
        }
        out["startup"] = startup(&stages);
        if r["governor"].is_object() {
            let g = &r["governor"];
            let n = g["decision_count"].as_u64().or_else(|| g["decisions"].as_array().map(|a| a.len() as u64));
            out["governor"] = json!({ "profile": g["profile"], "level": g["level"], "max_level": g["max_level"],
                                      "decisions": n, "vs_start": g["vs_start"], "p95_ms": g["p95_ms"],
                                      "budget_ms": g["budget_ms"], "source": g["source"],
                                      "last_decision": g["decisions"].as_array().and_then(|a| a.last()).cloned(),
                                      // every decision on the page clock: "t_ms: down 10→11: fog medium→off (reason)"
                                      "log": stages.iter().filter(|s| s["stage"] == "governor-decision" && s["line"].is_string())
                                          .map(|s| json!(format!("{} ms: {}", s["t"], s["line"].as_str().unwrap_or("")))).collect::<Vec<_>>() });
        }
        for k in [
            "frames",
            "wasm_bytes",
            "webgpu",
            "dpr",
            "physical",
            "scale_factor",
            "wgsl_fixes",
            "ua",
            "render_size",
            "settle_ms",
            "bound",
            "bound_hint",
            "frame_budget_ms",
            "present_ms",
            "hitches",
            "ready_hitches",
            "after_ready",
            "draw_calls",
            "gpu_memory_mb",
            "frame_pipeline",
        ] {
            if !r[k].is_null()
                || !matches!(
                    k,
                    "render_size" | "settle_ms" | "bound" | "bound_hint" | "frame_budget_ms" | "present_ms" | "hitches" | "ready_hitches" | "after_ready" | "draw_calls" | "gpu_memory_mb" | "frame_pipeline"
                )
            {
                out[k] = r[k].clone();
            }
        }
        if r["frame_ms_p50"].is_null() {
            out["ok"] = json!(false);
            out["fatal"] = WeError::new("WE-0007", "final report without frame_ms_p50").to_json();
        }
    } else if let Some(ua) = lines.iter().find_map(|l| l["ua"].as_str()) {
        out["ua"] = json!(ua);
    }
    if !adapter.is_null() {
        out["adapter"] = adapter;
    }
    out
}

// ---------------------------------------------------------------- report

pub fn list_runs(root: &Path) -> Vec<(String, std::time::SystemTime)> {
    let mut v = vec![];
    if let Ok(rd) = std::fs::read_dir(state_dir(root).join("runs")) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if let Some(id) = n.strip_suffix(".jsonl") {
                let t = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                v.push((id.to_string(), t));
            }
        }
    }
    v.sort_by_key(|b| std::cmp::Reverse(b.1));
    v
}

/// `we report [--last | --run id | --list] [--raw]`.
pub fn report(root: &Path, run: Option<&str>, list: bool, raw: bool) -> WeResult<Value> {
    let runs = list_runs(root);
    if list {
        let items: Vec<Value> = runs.iter().take(30).map(|(id, _)| {
            let s = summarize(id, &read_lines(&state_dir(root).join("runs").join(format!("{id}.jsonl"))));
            json!({ "run": id, "device": s["device"], "ok": s["ok"], "done": s["done"], "frame_ms": s["frame_ms"], "errors": s["errors"].as_array().map(|a| a.len()) })
        }).collect();
        return Ok(json!({ "runs": items }));
    }
    let id = match run {
        Some(r) => sanitize(r),
        None => runs
            .first()
            .map(|r| r.0.clone())
            .ok_or_else(|| WeError::new("WE-0305", "no runs yet"))?,
    };
    let p = state_dir(root).join("runs").join(format!("{id}.jsonl"));
    if !p.is_file() {
        return Err(WeError::new("WE-0305", format!("run {id} not found")));
    }
    let lines = read_lines(&p);
    let mut s = summarize(&id, &lines);
    if raw {
        s["raw"] = json!(lines);
    }
    Ok(s)
}

#[cfg(test)]
mod tests {

    #[test]
    fn iphone_off_wifi_is_waited_for() {
        let dev = |avail: bool, paired: bool, dm: &str| json!({ "udid": "U1", "identifier": "I1", "label": "Max's iPhone", "model": "iPhone 11",
            "available": avail, "paired": paired, "developer_mode": dm, "why_unavailable": if avail { Value::Null } else { json!("not reachable (cable/Wi-Fi, unlock)") } });
        assert!(pick_iphone("", &[dev(true, true, "enabled")]).is_ok());
        // tunnel down on a paired phone: transient (wait), by name or as "any iPhone"
        let (e, wait) = pick_iphone("", &[dev(false, true, "enabled")]).unwrap_err();
        assert!(wait && e.code == "WE-0301");
        assert!(pick_iphone("iphone 11", &[dev(false, true, "enabled")]).unwrap_err().1);
        // not paired / Developer Mode off / unknown name: fail at once
        assert!(!pick_iphone("", &[dev(false, false, "enabled")]).unwrap_err().1);
        assert!(!pick_iphone("", &[dev(false, true, "disabled")]).unwrap_err().1);
        assert!(!pick_iphone("pixel", &[dev(true, true, "enabled")]).unwrap_err().1);
    }

    use super::*;

    #[test]
    fn summarize_final_and_errors() {
        let lines = vec![
            json!({ "stage": "we-run", "device": "mac-chrome", "url": "http://localhost:4350/?run=r1" }),
            json!({ "stage": "boot", "t": 1.24 }),
            json!({ "stage": "shader-error", "t": 50.0, "msgs": ["3:5 'texture_2d<f32>' cannot be used as the type of a 'let'"], "ctx": "let t = tex;" }),
            json!({ "stage": "heartbeat", "t": 5000.0, "raf": 300 }),
            json!({ "frame_ms_p50": 8.3, "frame_ms_p95": 10.1, "frame_ms_max": 10.4, "first_frame_ms": 389.4, "frames": 300 }),
        ];
        let s = summarize("r1", &lines);
        assert_eq!(s["done"], true);
        assert_eq!(s["device"], "mac-chrome");
        assert_eq!(s["frame_ms"]["p95"], 10.1);
        assert_eq!(s["errors"][0]["code"], "WE-0002");
        assert_eq!(s["heartbeats"], 1);
    }

    #[test]
    fn summarize_quality_fields() {
        let lines = vec![json!({
            "frame_ms_p50": 16.7, "frame_ms_p95": 17.1, "frame_ms_max": 25.0, "first_frame_ms": 400.0,
            "gpu_ms": { "p50": 6.1, "p95": 7.0, "max": 9.2, "samples": 812, "window": 300, "source": "timestamp-query", "reason": null, "invalid": 0 },
            "governor": { "profile": "mac-m1", "level": 2, "max_level": 5, "knobs": {}, "decision_count": 3,
                          "vs_start": { "changes": ["msaa 4 -> 1"], "pixel_ratio": 0.81 },
                          "decisions": [{ "knob": "msaa" }, { "knob": "resolution_scale" }] },
            "wgsl_compat": { "hook": true, "shaders_seen": 30, "shaders_fixed": 2 },
            "scene": { "source_triangles": 1000 },
        })];
        let s = summarize("r3", &lines);
        assert_eq!(s["gpu_ms"]["p95"], 7.0);
        assert!(s["gpu_ms"]["reason"].is_null() && s["gpu_ms"].get("window").is_none());
        assert_eq!(s["governor"]["level"], 2);
        assert_eq!(s["governor"]["decisions"], 3);
        assert_eq!(s["governor"]["vs_start"]["pixel_ratio"], 0.81);
        assert_eq!(s["governor"]["last_decision"]["knob"], "resolution_scale");
        assert_eq!(s["wgsl_compat"]["shaders_fixed"], 2);
        assert_eq!(s["scene"]["source_triangles"], 1000);
        let s = summarize("r4", &[json!({ "frame_ms_p50": 8.0, "gpu_ms": { "p50": null, "p95": null, "reason": "no-timestamp-query" } })]);
        assert_eq!(s["gpu_ms"]["reason"], "no-timestamp-query");
        assert!(s.get("governor").is_none());
    }

    #[test]
    fn startup_breakdown_and_decision_log() {
        let lines = vec![
            json!({ "stage": "boot", "t": 200.0 }),
            json!({ "stage": "main", "t": 2600.0, "wasm": { "fetch_start": 210, "response_end": 1900, "transfer": 4000000 } }),
            json!({ "stage": "adapter-engine", "t": 3000.0, "request_t": 2900, "ms": 100 }),
            json!({ "stage": "device", "t": 3150.0, "request_t": 3010, "request_ms": 140 }),
            json!({ "stage": "wasm-start", "t": 3300.0 }),
            json!({ "stage": "governor-decision", "t": 9000.0, "line": "down 10→11: fog medium→off (p95 GPU 30 ms > 28 ms)" }),
            json!({ "frame_ms_p50": 30.0, "first_frame_ms": 3400.0, "governor": { "level": 11, "decision_count": 1, "decisions": [] },
                    "draw_calls": { "p50": 80 }, "gpu_memory_mb": { "live": 200, "peak": 260 }, "after_ready": { "over_100ms": 0 } }),
        ];
        let s = summarize("r5", &lines);
        assert_eq!(s["startup"]["wasm_download_ms"], 1690.0);
        assert_eq!(s["startup"]["wasm_compile_ms"], 700.0);
        assert_eq!(s["startup"]["app_build_ms"], 300.0);
        assert_eq!(s["startup"]["device_request_ms"], 140.0);
        assert_eq!(s["startup"]["to_first_frame_ms"], 100.0);
        assert!(s["governor"]["log"][0].as_str().unwrap().contains("fog medium→off"));
        assert_eq!(s["draw_calls"]["p50"], 80);
        assert_eq!(s["gpu_memory_mb"]["peak"], 260);
        assert_eq!(s["after_ready"]["over_100ms"], 0);
    }

    #[test]
    fn no_report_is_classified_by_how_far_the_page_got() {
        let meta = json!({ "stage": "we-run", "device": "mac-safari", "url": "http://localhost:4450/?run=r1" });
        let s = summarize("r1", &[meta.clone()]);
        assert_eq!(no_report_error(&s, 60).code, "WE-0308");
        let served = json!({ "stage": "served", "path": "/", "t": 0.0 });
        let s = summarize("r1", &[meta.clone(), served.clone()]);
        assert_eq!(no_report_error(&s, 60).code, "WE-0309");
        let stall = json!({ "stage": "stall", "t": 15000.0, "after_s": 15, "ready": "complete", "visible": "visible", "resources": [["x_bg.wasm", 900, 5000000]] });
        let lines = [meta, served, json!({ "stage": "shell", "t": 30.0 }), stall];
        let s = summarize("r1", &lines);
        assert_eq!(no_report_error(&s, 60).code, "WE-0302");
        assert!(no_report_error(&s, 60).message.contains("stall"));
        assert_eq!(s["errors"][0]["code"], "WE-0310");
    }

    #[test]
    fn summarize_fatal_no_webgpu() {
        let lines = vec![json!({ "error": "WE-0001 WebGPU недоступен", "code": "WE-0001" })];
        let s = summarize("r2", &lines);
        assert_eq!(s["done"], true);
        assert_eq!(s["ok"], false);
        assert_eq!(s["fatal"]["code"], "WE-0001");
    }

    /// iPhone 11 night-light crash (wk6): short mapped range -> RangeError in wgpu -> mutex panic next frame.
    #[test]
    fn summarize_short_mapped_range_crash() {
        let lines = vec![
            json!({ "stage": "device", "t": 1524.0 }),
            json!({ "stage": "gpu-big-alloc", "t": 2000.0, "kind": "texture", "mb": 40, "live_mb": 180 }),
            json!({ "stage": "mapped-range-short", "t": 25900.0, "want": 65536, "got": 0, "buffer_size": 65536, "mapped_at_creation": true, "label": "mesh_view_uniforms", "live_mb": 610, "wasm_mb": 300 }),
            json!({ "stage": "page-error", "t": 25950.0, "error": "RangeError: Length out of range of buffer", "file": "night_light.js", "line": 825, "col": 25, "stack": "__wbg_new_with_byte_offset_and_length@night_light.js:825:25", "live_mb": 610, "wasm_mb": 300, "raf": 3 }),
            json!({ "stage": "console-error", "t": 25963.0, "msg": "panicked at no_threads.rs:22:9: cannot recursively acquire mutex" }),
        ];
        let s = summarize("r5", &lines);
        assert_eq!(s["done"], false);
        assert_eq!(s["errors"][0]["code"], "WE-0008");
        assert!(s["errors"][0]["message"].as_str().unwrap().contains("0 of 65536"));
        assert_eq!(s["errors"][1]["code"], "WE-0005");
        assert!(s["errors"][1]["message"].as_str().unwrap().contains("night_light.js:825"));
        assert!(crate::errors::lookup("WE-0008").is_some());
    }
}
