//! Report protocol: the fields this crate adds to the page's final report (`window.__weReport`).
//!
//! ```json
//! { "frame_ms_p50": 16.7, "frame_ms_p95": 17.1, "frame_ms_max": 25.0,
//!   "gpu_ms": { "p50": 6.1, "p95": 7.0, "max": 9.2, "samples": 812, "source": "timestamp-query", "reason": null },
//!   "governor": { "profile": "mac-m1", "level": 2, "knobs": {…}, "vs_start": {…}, "decisions": [{…}] } }
//! ```
//! `gpu_ms.p50/p95` are `null` when timestamps are unavailable; `reason` then says why (WE-0503).

use crate::governor::Governor;
use crate::stats::Rolling;
use serde::Serialize;
use serde_json::{Value, json};

/// Why GPU time is (not) available.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum GpuStatus {
    Ok,
    /// Device lacks `Features::TIMESTAMP_QUERY` (WebGL2, browser without timestamp-query, or not requested).
    NoTimestampQuery,
    /// Supported, but no readback has completed yet.
    #[default]
    Pending,
    /// The backend returned zero/non-monotonic timestamps.
    InvalidTimestamps,
    /// Timing plugin not installed / disabled by the app.
    Disabled,
}

impl GpuStatus {
    pub fn reason(&self) -> Option<&'static str> {
        match self {
            GpuStatus::Ok => None,
            GpuStatus::NoTimestampQuery => Some("no-timestamp-query"),
            GpuStatus::Pending => Some("pending"),
            GpuStatus::InvalidTimestamps => Some("invalid-timestamps"),
            GpuStatus::Disabled => Some("disabled"),
        }
    }
}

/// Rolling GPU and frame-interval statistics.
#[derive(Debug, Clone)]
pub struct Timings {
    pub gpu: Rolling,
    pub frame: Rolling,
    pub gpu_status: GpuStatus,
    pub gpu_samples: u64,
    pub frames: u64,
    /// Bad timestamp pairs seen (end <= begin); a few at startup are normal.
    pub gpu_invalid: u64,
    /// Per-camera GPU stage times (`cam<order>.pre|main|post`), see `gpu_timing`.
    pub stages: std::collections::BTreeMap<String, Rolling>,
}

impl Timings {
    pub fn new(window: usize) -> Self {
        Timings {
            gpu: Rolling::new(window),
            frame: Rolling::new(window),
            gpu_status: GpuStatus::Pending,
            gpu_samples: 0,
            frames: 0,
            gpu_invalid: 0,
            stages: Default::default(),
        }
    }

    pub fn push_gpu(&mut self, ms: f32) {
        if ms.is_finite() && ms > 0.0 && ms < 10_000.0 {
            self.gpu.push(ms);
            self.gpu_samples += 1;
            self.gpu_status = GpuStatus::Ok;
        } else {
            self.gpu_invalid += 1;
            if self.gpu_samples == 0 && self.gpu_invalid >= 30 {
                self.gpu_status = GpuStatus::InvalidTimestamps;
            }
        }
    }

    pub fn push_stage(&mut self, name: &str, ms: f32) {
        if !(ms.is_finite() && (0.0..10_000.0).contains(&ms)) {
            return;
        }
        let cap = self.gpu.cap();
        self.stages.entry(name.to_string()).or_insert_with(|| Rolling::new(cap)).push(ms);
    }

    /// `{"cam0.main": p50, ...}` (ms), `null` when no stage was timed.
    pub fn stages_json(&self) -> Value {
        if self.stages.is_empty() {
            return Value::Null;
        }
        let m: serde_json::Map<String, Value> =
            self.stages.iter().filter_map(|(k, r)| r.p50().map(|v| (k.clone(), Value::from(round2(v))))).collect();
        Value::Object(m)
    }

    /// `{"cam0.main": p95, ...}` (ms) over the same window: which stage the GPU spikes come from.
    pub fn stages_p95_json(&self) -> Value {
        if self.stages.is_empty() {
            return Value::Null;
        }
        let m: serde_json::Map<String, Value> =
            self.stages.iter().filter_map(|(k, r)| r.p95().map(|v| (k.clone(), Value::from(round2(v))))).collect();
        Value::Object(m)
    }

    pub fn push_frame(&mut self, ms: f32) {
        self.frame.push(ms);
        self.frames += 1;
    }

    /// GPU ms of the latest sample, only when timing is healthy.
    pub fn gpu_last(&self) -> Option<f32> {
        (self.gpu_status == GpuStatus::Ok).then(|| self.gpu.last()).flatten()
    }

    pub fn gpu_json(&self) -> Value {
        let ok = self.gpu_status == GpuStatus::Ok;
        let r = |x: Option<f32>| x.filter(|_| ok).map(round2);
        json!({
            "p50": r(self.gpu.p50()), "p95": r(self.gpu.p95()), "max": r(self.gpu.max()),
            "samples": self.gpu_samples, "window": self.gpu.len(),
            "source": if ok { Value::from("timestamp-query") } else { Value::Null },
            "reason": self.gpu_status.reason(),
            "invalid": self.gpu_invalid,
        })
    }
}

fn round2(x: f32) -> f64 {
    (x as f64 * 100.0).round() / 100.0
}

/// Report fields for the page's final report: frame p50/p95/max, `gpu_ms`, `governor`.
pub fn to_json(timings: &Timings, governor: Option<&Governor>) -> Value {
    let f = |x: Option<f32>| x.map(round2);
    let mut v = json!({
        "frame_ms_p50": f(timings.frame.p50()),
        "frame_ms_p95": f(timings.frame.p95()),
        "frame_ms_max": f(timings.frame.max()),
        "frames": timings.frames,
        "gpu_ms": timings.gpu_json(),
        "gpu_passes_ms": timings.stages_json(),
        "gpu_passes_p95_ms": timings.stages_p95_json(),
    });
    if let Some(g) = governor {
        v["governor"] = g.to_json();
    }
    v
}
