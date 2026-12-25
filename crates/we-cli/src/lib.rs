//! `we`: build, serve and run the engine on real targets; every result is JSON, every failure a `WE-xxxx` code
//! with a fix hint. The `we` binary and the `we-mcp` server both call [`execute`].

pub mod budget;
pub mod build;
pub mod cert;
pub mod docs;
pub mod errors;
pub mod new;
pub mod profile_report;
pub mod run;
pub mod serve;
pub mod snapshot;
pub mod stamp;
pub mod stream;
pub mod util;

use errors::{WeError, WeResult};
use serde_json::Value;
use std::path::PathBuf;

pub const USAGE: &str = "\
we — engine CLI for agents (JSON out, WE-xxxx errors with hints)

  we build web [--debug | --release] [--opt|--no-opt] [--profile <id|file.ron>] [-p <pkg>] [--web <dir>] [--dist <dir>]
         [--no-stream] [--stream-base 0.0625] [--json]
         --release = the shipping artifact: opt-level z, no LTO, wasm-opt -Oz (WE-0801 warning if missing), .br + .gz,
         core size (wasm + JS, brotli) vs the budget (6 MB or the profile's wasm_br_mb); over it -> WE-0800.
         streaming (default): .wecl -> coarse base + one page per finer level, .wetex -> low variant + full one;
         loaded by visibility at runtime (page flag ?stream=0 loads everything up front); --no-stream keeps them whole.
  we serve [--https] [--port 4350] [--cert <crt>] [--key <key>] [--no-auto-cert] [--dist <dir>] [--quiet]
         [--net <Mbit/s>[,<latency ms>]]   shape static files like a phone on Wi-Fi (e.g. --net 20,40); also on run/snapshot
         --https checks the leaf covers this Mac's current IPs (+ localhost, <name>.local) and reissues
         it with the dev CA next to it (ca.crt/ca.key, via openssl) when not; old leaf kept as .bak-<ms>.
  we run --device <mac-chrome|mac-safari|win-chrome|iphone[:<udid|name>]> [--query 'k=v&..'] [--timeout <s>]
         [--port <p>] [--host <ip>] [--dry-run] [--keep-open] [--json]
         (the browser tab it opened is closed after the report unless --keep-open)
  we devices [--json]
  we report [--last | --run <id> | --list] [--raw] [--json]
  we report --profile <id> [--emulate | --device <dev> | --run <id|last>] [--poses a,b] [--skip-flip] [--skip-ms]
         [--frames 300] [--port <p>] [--timeout <s>] [--dist <dir>] [--json]
         the quality compiler report: every substitution vs max quality with bytes, ms saved (toggle runs) and
         FLIP vs the max-quality frame, overall mean FLIP (C5: <= 0.15), budgets, verdict line to paste.
         --emulate = desktop Chrome at the profile's resolution with its start knobs (estimate, no device);
         --run = take the governor's knobs from a finished device run. Mac: 5 poses ~10 min, --poses start ~3 min, --skip-flip ~2 min.
  we errors [<WE-code>]
  we snapshot --device <mac-chrome|mac-safari|win-chrome|iphone|native> [--poses start,cabin,forest] [--ref <dir>]
         [--max-mean 0.001] [--max-p95 X] [--update-ref] [--timeout <s>] [--port <p>] [--host <ip>]
         [--query 'k=v'] [--bin <native binary>] [--keep-open] [--json]
  we new <name> [--template walker] [--dir <parent>] [--engine <checkout>] [--force] [--member] [--json]
         scaffolds a game crate on the `we` facade (src/main.rs, PWA shell in web/, tools/gen-assets.sh, README)
  we docs [--check]
         regenerates llms-full.txt (llms.txt + agent guide + prelude API from the sources + errors + formats,
         <= 60k tokens, C9); --check fails with WE-0112 when the committed file is stale (CI).
  we budget --profile <iphone-15|mac-m1|..|file.ron> --report <run.json|run.jsonl|run-id|last> [--dist <dir>]

env: WE_CARGO (cargo command, e.g. a mirror wrapper), WE_WASM_BINDGEN, WE_WASM_OPT, WE_BROTLI, WE_ROOT
state: <repo>/.we/ (reports.jsonl, runs/<id>.jsonl, snapshots/<run>/<pose>.png+json, serve-<port>.json)
";

/// Minimal flag parser: `--k v`, `--flag`, positionals.
pub struct Args {
    pub pos: Vec<String>,
    flags: Vec<(String, Option<String>)>,
}

const BOOL_FLAGS: &[&str] = &[
    "release", "opt", "json", "https", "dry-run", "last", "list", "raw", "quiet", "help",
    "update-ref", "no-auto-cert", "keep-open", "force", "member", "no-opt", "debug",
    "emulate", "skip-flip", "skip-ms", "check",
];

impl Args {
    pub fn parse(argv: &[String]) -> WeResult<Args> {
        let (mut pos, mut flags) = (vec![], vec![]);
        let mut i = 0;
        while i < argv.len() {
            let a = &argv[i];
            if let Some(k) = a
                .strip_prefix("--")
                .or_else(|| (a == "-p").then_some("package"))
            {
                if let Some((k, v)) = k.split_once('=') {
                    flags.push((k.to_string(), Some(v.to_string())));
                } else if BOOL_FLAGS.contains(&k) {
                    flags.push((k.to_string(), None));
                } else {
                    let v = argv
                        .get(i + 1)
                        .ok_or_else(|| WeError::new("WE-0400", format!("--{k} needs a value")))?;
                    flags.push((k.to_string(), Some(v.clone())));
                    i += 1;
                }
            } else if a == "-h" {
                flags.push(("help".into(), None));
            } else {
                pos.push(a.clone());
            }
            i += 1;
        }
        Ok(Args { pos, flags })
    }
    pub fn has(&self, k: &str) -> bool {
        self.flags.iter().any(|(f, _)| f == k)
    }
    pub fn get(&self, k: &str) -> Option<String> {
        self.flags
            .iter()
            .rev()
            .find(|(f, _)| f == k)
            .and_then(|(_, v)| v.clone())
    }
    fn check(&self, allowed: &[&str]) -> WeResult<()> {
        for (f, _) in &self.flags {
            if !allowed.contains(&f.as_str()) && f != "json" && f != "root" && f != "help" {
                return Err(WeError::new("WE-0400", format!("unknown flag --{f}")));
            }
        }
        Ok(())
    }
    fn num<T: std::str::FromStr>(&self, k: &str) -> WeResult<Option<T>> {
        self.get(k)
            .map(|v| {
                v.parse::<T>()
                    .map_err(|_| WeError::new("WE-0400", format!("--{k}: bad number '{v}'")))
            })
            .transpose()
    }
}

/// Runs a `we` subcommand. `serve` blocks forever (CLI only).
pub fn execute(argv: &[String]) -> WeResult<Value> {
    let a = Args::parse(argv)?;
    if a.pos.first().map(String::as_str) == Some("new") && !a.has("help") {
        return new::new_cmd(&a); // needs no workspace around it
    }
    let root = util::find_root(a.get("root").as_deref().map(std::path::Path::new))?;
    let cmd = a.pos.first().map(String::as_str).unwrap_or("help");
    // `--net <Mbit/s>[,<ms>]` (run, snapshot, report --profile): the server started for it shapes static files
    if cmd != "serve"
        && let Some(n) = a.get("net")
    {
        let shape = serve::NetShape::parse(&n).ok_or_else(|| WeError::new("WE-0400", format!("--net: want <Mbit/s>[,<latency ms>], got '{n}'")))?;
        let _ = serve::NET.set(shape);
    }
    if a.has("help") || cmd == "help" {
        return Ok(Value::String(USAGE.into()));
    }
    let abs = |p: String| {
        let p = PathBuf::from(p);
        if p.is_absolute() {
            p
        } else {
            std::env::current_dir().unwrap_or_default().join(p)
        }
    };
    match cmd {
        "build" => {
            a.check(&["release", "debug", "opt", "no-opt", "profile", "package", "web", "dist", "no-stream", "stream-base"])?;
            match a.pos.get(1).map(String::as_str) {
                Some("web") | None => {}
                Some(t) => {
                    return Err(WeError::new(
                        "WE-0400",
                        format!("unknown build target '{t}' (only: web)"),
                    ));
                }
            }
            let mut o = build::BuildOpts::defaults(&root);
            new::build_defaults(&mut o);
            o.release = a.has("release");
            o.fast = !a.has("debug");
            o.opt = a.has("opt");
            o.no_opt = a.has("no-opt");
            if o.opt && o.no_opt {
                return Err(WeError::new("WE-0400", "--opt and --no-opt contradict each other"));
            }
            o.budget_profile = a.get("profile");
            if a.has("no-stream") {
                o.stream = None;
            } else if let (Some(f), Some(so)) = (a.get("stream-base"), o.stream.as_mut()) {
                so.base_fraction = f.parse::<f64>().ok().filter(|x| *x > 0.0 && *x <= 1.0).ok_or_else(|| WeError::new("WE-0400", format!("--stream-base: want 0 < x <= 1, got '{f}'")))?;
            }
            if let Some(p) = a.get("package") {
                o.package = p;
            }
            if let Some(w) = a.get("web") {
                o.web_dir = abs(w);
            }
            if let Some(d) = a.get("dist") {
                o.dist = abs(d);
            }
            build::build_web(&o)
        }
        "serve" => {
            a.check(&["https", "port", "cert", "key", "dist", "quiet", "no-auto-cert", "net"])?;
            let mut o = serve::ServeOpts::defaults(&root);
            if let Some(n) = a.get("net") {
                o.net = Some(serve::NetShape::parse(&n).ok_or_else(|| WeError::new("WE-0400", format!("--net: want <Mbit/s>[,<latency ms>], got '{n}'")))?);
            }
            o.https = a.has("https");
            o.auto_cert = !a.has("no-auto-cert");
            o.quiet = a.has("quiet");
            if let Some(p) = a.num("port")? {
                o.port = p;
            }
            if let Some(c) = a.get("cert") {
                o.cert = abs(c);
            }
            if let Some(k) = a.get("key") {
                o.key = abs(k);
            }
            if let Some(d) = a.get("dist") {
                o.dist = abs(d);
            }
            let info = serve::start(&o)?;
            let scheme = if info.tls { "https" } else { "http" };
            let lan = run::lan_ip()
                .map(|i| format!(" | {scheme}://{i}:{}/", info.port))
                .unwrap_or_default();
            eprintln!(
                "we serve: {} on {scheme}://localhost:{}/{lan} (0.0.0.0), state {}",
                info.dist.display(),
                info.port,
                util::state_dir(&root).display()
            );
            loop {
                std::thread::park();
            }
        }
        "run" => {
            a.check(&[
                "device", "query", "timeout", "port", "host", "dist", "dry-run", "keep-open", "net",
            ])?;
            let device = a
                .get("device")
                .ok_or_else(|| WeError::new("WE-0400", "--device is required"))?;
            run::run(&run::RunOpts {
                root,
                device,
                query: a.get("query"),
                timeout_s: a.num("timeout")?,
                port: a.num("port")?,
                host: a.get("host"),
                dist: a.get("dist").map(abs),
                dry_run: a.has("dry-run"),
                keep_open: a.has("keep-open"),
            })
        }
        "devices" => {
            a.check(&[])?;
            Ok(run::devices_json(&root))
        }
        "report" if a.has("profile") => {
            a.check(&["profile", "emulate", "device", "run", "poses", "skip-flip", "skip-ms", "frames", "port", "timeout", "dist", "net"])?;
            profile_report::profile_report(&profile_report::ProfOpts {
                root,
                profile: a.get("profile").unwrap_or_default(),
                emulate: a.has("emulate"),
                device: a.get("device"),
                from_run: a.get("run"),
                poses: a.get("poses").map(|p| snapshot::parse_poses(&p)),
                skip_flip: a.has("skip-flip"),
                skip_ms: a.has("skip-ms"),
                frames: a.num("frames")?.unwrap_or(profile_report::DEFAULT_FRAMES).max(60),
                port: a.num("port")?,
                timeout_s: a.num("timeout")?,
                dist: a.get("dist").map(abs),
            })
        }
        "report" => {
            a.check(&["last", "run", "list", "raw"])?;
            run::report(&root, a.get("run").as_deref(), a.has("list"), a.has("raw"))
        }
        "errors" => errors::errors_json(a.pos.get(1).map(String::as_str)),
        "snapshot" => {
            a.check(&[
                "device", "poses", "ref", "max-mean", "max-p95", "update-ref", "timeout", "port", "host",
                "dist", "bin", "query", "keep-open", "net",
            ])?;
            let device = a
                .get("device")
                .ok_or_else(|| WeError::new("WE-0400", "--device is required (mac-chrome|mac-safari|win-chrome|iphone|native)"))?;
            let mut o = snapshot::SnapOpts::defaults(&root, &device);
            new::snapshot_defaults(&mut o);
            if let Some(p) = a.get("poses") {
                o.poses = snapshot::parse_poses(&p);
            }
            if let Some(r) = a.get("ref") {
                o.ref_dir = abs(r);
            }
            if let Some(m) = a.num("max-mean")? {
                o.max_mean = m;
            }
            o.max_p95 = a.num("max-p95")?;
            o.update_ref = a.has("update-ref");
            o.timeout_s = a.num("timeout")?;
            o.port = a.num("port")?;
            o.host = a.get("host");
            o.dist = a.get("dist").map(abs);
            if let Some(b) = a.get("bin") {
                o.bin = Some(abs(b));
            }
            o.query = a.get("query");
            o.keep_open = a.has("keep-open");
            snapshot::snapshot(&o)
        }
        "docs" => {
            a.check(&["check"])?;
            docs::docs_cmd(&root, a.has("check"))
        }
        "budget" => {
            a.check(&["profile", "report", "dist"])?;
            let profile = a
                .get("profile")
                .ok_or_else(|| WeError::new("WE-0400", "--profile is required"))?;
            let report = a.get("report").unwrap_or_else(|| "last".into());
            budget::budget(&root, &profile, &report, a.get("dist").map(abs).as_deref())
        }
        c => Err(WeError::new("WE-0400", format!("unknown command '{c}'"))),
    }
}
