//! Run configuration: page URL query (web) or `--k v` args / `WE_QUERY` (native), device profile choice.

use crate::error::WeError;
use crate::web;
use bevy::prelude::*;
use we_quality::DeviceProfile;

/// Device profile the quality governor and budgets target (`crates/we-quality/profiles/*.ron`).
/// `Auto`: `?profile=<id>` if given, else `iphone-15` on iPhone/iPad user agents, `android-mid` on Android,
/// `mac-m1` otherwise.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Profile {
    #[default]
    Auto,
    IPhone15,
    IPhone11,
    IPhone16e,
    MacM1,
    DesktopMid,
    AndroidMid,
    /// A built-in id or a path to a `.ron` profile (native only).
    Custom(String),
}

impl Profile {
    /// Profile id as used by `we budget --profile` and `?profile=`.
    pub fn id(&self) -> String {
        match self {
            Profile::Auto => Profile::detect(&web::query(), &web::user_agent()).id(),
            Profile::IPhone15 => "iphone-15".into(),
            Profile::IPhone11 => "iphone-11".into(),
            Profile::IPhone16e => "iphone-16e".into(),
            Profile::MacM1 => "mac-m1".into(),
            Profile::DesktopMid => "desktop-mid".into(),
            Profile::AndroidMid => "android-mid".into(),
            Profile::Custom(s) => s.clone(),
        }
    }

    /// `?profile=` wins, then the user agent.
    pub fn detect(query: &str, ua: &str) -> Profile {
        if let Some(p) = web::query_get(query, "profile") {
            return Profile::Custom(p);
        }
        if ua.contains("iPhone") || ua.contains("iPad") {
            Profile::IPhone15
        } else if ua.contains("Android") {
            Profile::AndroidMid
        } else {
            Profile::MacM1
        }
    }

    pub(crate) fn load(&self) -> Result<DeviceProfile, WeError> {
        let id = self.id();
        DeviceProfile::load(&id).map_err(|e| WeError::UnknownProfile { id, detail: e })
    }
}

/// Parsed run options. Read it in your systems (`Res<RunConfig>`) for your own `?k=v` flags via [`RunConfig::get`].
#[derive(Resource, Clone, Debug)]
pub struct RunConfig {
    /// Raw query string (`?a=1&b=2`; native: built from args).
    pub query: String,
    /// `we run` nonce (`?run=`): present = automated measurement run.
    pub run: Option<String>,
    /// Pinned pose (`?pose=` / `--pose`): camera fixed there, controls off, fixed time step.
    pub pose: Option<String>,
    /// Capture a PNG at the pose (`?snapshot=1`, native `--out file.png`).
    pub snapshot: bool,
    /// Native snapshot output path.
    pub out: Option<String>,
    /// Snapshot size (`?w=&h=`, default 640×360).
    pub size: UVec2,
    /// Automated tour through the pose catalog while measuring (default on when `run` is set; `?tour=0`).
    pub tour: bool,
    /// Frames sampled for the final report after the scene is ready (`?frames=`, default 600).
    pub frames: usize,
    /// Show the stats HUD (`?hud=1`; on by default in automated runs).
    pub hud: bool,
    /// Governor on (`?gov=0` measures only).
    pub governor: bool,
    /// Start rung of the degrade ladder (`?level=N`).
    pub level: usize,
    /// Pinned quality knobs (`?knobs=res:0.75,lod:2,shadow:1024,casc:2,fog:medium,msaa:4,refl:medium`, any
    /// subset; the rest from the profile start): no governor, and snapshots honour them (resolution, fog,
    /// reflections) instead of their fixed mid settings. Used by `we report --profile`.
    pub knobs: Option<String>,
    /// Pinned physics knobs (`?phys=hz:60,sub:6,it:3,def:4,freeze:40`).
    pub phys: Option<String>,
    /// Native offline video (`--video out.mp4 --fps 30 --secs 20 --w 1920 --h 1080`): fixed virtual step of
    /// 1/fps, every frame of the snapshot camera piped to ffmpeg (H.264), then exit. `--stills 90,300` also
    /// writes those frames as PNG next to the video.
    pub video: Option<String>,
    pub video_fps: u32,
    pub video_secs: f32,
    /// Emulated canvas in physical pixels (`?emu=828x1792`): a desktop browser renders at a phone's
    /// resolution (`we report --profile <id> --emulate`).
    pub emu: Option<UVec2>,
}

impl RunConfig {
    pub fn from_query(q: &str) -> RunConfig {
        let g = |k: &str| web::query_get(q, k);
        let on = |k: &str, d: bool| g(k).map_or(d, |v| v != "0" && v != "false");
        let run = g("run");
        let out = g("out");
        let video = if cfg!(target_arch = "wasm32") { None } else { g("video").filter(|v| !v.is_empty() && v != "1") };
        let snapshot = on("snapshot", false) || out.is_some() || video.is_some();
        let size = match g("size").and_then(|s| s.split_once('x').map(|(a, b)| (a.parse().ok(), b.parse().ok()))) {
            Some((Some(w), Some(h))) => UVec2::new(w, h),
            _ => UVec2::new(g("w").and_then(|v| v.parse().ok()).unwrap_or(640), g("h").and_then(|v| v.parse().ok()).unwrap_or(360)),
        };
        RunConfig {
            query: q.to_string(),
            pose: g("pose"),
            snapshot,
            out,
            size: size.max(UVec2::splat(16)),
            tour: on("tour", run.is_some()),
            frames: g("frames").and_then(|v| v.parse().ok()).unwrap_or(600).max(30),
            hud: on("hud", run.is_some()),
            governor: on("gov", true) && !snapshot,
            level: g("level").and_then(|v| v.parse().ok()).unwrap_or(0),
            knobs: g("knobs").filter(|v| !v.is_empty()),
            phys: g("phys").filter(|v| !v.is_empty()),
            emu: g("emu").and_then(|s| s.split_once('x').and_then(|(a, b)| Some(UVec2::new(a.parse().ok()?, b.parse().ok()?)))).filter(|v| v.x >= 16 && v.y >= 16),
            video_fps: g("fps").and_then(|v| v.parse().ok()).unwrap_or(30u32).clamp(1, 240),
            video_secs: g("secs").and_then(|v| v.parse().ok()).unwrap_or(20.0f32).clamp(0.1, 600.0),
            video,
            run,
        }
    }

    /// Any `?key=value` of the page (or `--key value` natively).
    pub fn get(&self, key: &str) -> Option<String> {
        web::query_get(&self.query, key)
    }

    /// Pose pinned or snapshot requested: fixed virtual time, no input.
    pub fn deterministic(&self) -> bool {
        self.pose.is_some() || self.snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_parsing() {
        let c = RunConfig::from_query("?run=r1&pose=cabin&snapshot=1&w=320&h=200&frames=100");
        assert_eq!(c.run.as_deref(), Some("r1"));
        assert_eq!(c.pose.as_deref(), Some("cabin"));
        assert!(c.snapshot && c.deterministic() && !c.governor);
        assert_eq!(c.size, UVec2::new(320, 200));
        assert_eq!(c.frames, 100);
        assert!(c.tour && c.hud);
        let c = RunConfig::from_query("tour=0&gov=0");
        assert!(!c.tour && !c.governor && c.run.is_none() && !c.deterministic());
        assert!(c.knobs.is_none() && c.emu.is_none());
        let c = RunConfig::from_query("knobs=res:0.75,fog:low&phys=sub:4&emu=828x1792");
        assert_eq!((c.knobs.as_deref(), c.phys.as_deref(), c.emu), (Some("res:0.75,fog:low"), Some("sub:4"), Some(UVec2::new(828, 1792))));
        // the page's `then=` reload percent-encodes `:` and `,`
        assert_eq!(RunConfig::from_query("knobs=res%3A1%2Cfog%3Ahigh&x=%").knobs.as_deref(), Some("res:1,fog:high"));
    }

    #[test]
    fn profile_detect() {
        assert_eq!(Profile::detect("", "Mozilla (iPhone; CPU iPhone OS 26_0)").id(), "iphone-15");
        assert_eq!(Profile::detect("", "Mozilla (Macintosh)").id(), "mac-m1");
        assert_eq!(Profile::detect("?profile=iphone-11", "iPhone").id(), "iphone-11");
        assert!(Profile::Custom("nope".into()).load().is_err());
        assert!(Profile::IPhone15.load().is_ok());
    }
}
