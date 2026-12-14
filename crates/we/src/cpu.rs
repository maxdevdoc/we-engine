//! CPU time per frame, split by phase, so the report can say whether a slow frame is CPU- or GPU-bound
//! (`bound`) and where the CPU goes (`cpu_ms`, `cpu_phases_ms`). On wasm the whole frame — main world,
//! extraction, render world, wgpu command encoding and submit — runs on one thread inside one
//! `requestAnimationFrame` callback; the page bridge times that callback (`total`).

use crate::web;
use bevy::prelude::*;
use bevy::render::{Render, RenderApp, RenderSystems};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

static MAIN_START: AtomicU64 = AtomicU64::new(0);
static MAIN_END: AtomicU64 = AtomicU64::new(0);
static RENDER_START: AtomicU64 = AtomicU64::new(0);
static RENDER_END: AtomicU64 = AtomicU64::new(0);
/// Render-world set boundaries of the last frame: after ExtractCommands, before Queue, before PhaseSort, before
/// Prepare, before Render, after Render (`render_split` in the report).
static SPLIT: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
/// Names of the render-world spans in [`CpuFrame::split`].
pub const SPLIT_NAMES: [&str; 7] = ["extract_commands", "views_specialize", "queue", "sort", "prepare", "graph_submit", "cleanup"];

fn put(a: &AtomicU64, v: f64) {
    a.store(v.to_bits(), Relaxed);
}
fn get(a: &AtomicU64) -> f64 {
    f64::from_bits(a.load(Relaxed))
}

/// Last completed frame's CPU phases, ms (main world First..Last, extract = Last..render start,
/// render world schedule, `total` = the whole rAF callback on the web, main+extract+render natively).
#[derive(Resource, Default, Debug, Clone, Copy)]
pub struct CpuFrame {
    pub main: f32,
    pub extract: f32,
    pub render: f32,
    pub total: f32,
    /// Render world by set (see [`SPLIT_NAMES`]), ms.
    pub split: [f32; 7],
}

fn main_start() {
    // the previous frame is complete here: publish it before overwriting the stamps
    put(&MAIN_START, web::now());
}

fn main_end() {
    put(&MAIN_END, web::now());
}

fn render_start() {
    put(&RENDER_START, web::now());
}

fn split<const I: usize>() {
    put(&SPLIT[I], web::now());
}

fn render_end() {
    put(&RENDER_END, web::now());
}

/// Runs early in the main world's Update: reads the previous frame's stamps.
fn publish(mut f: ResMut<CpuFrame>, mut prev_start: Local<f64>) {
    let (ms, me, rs, re) = (*prev_start, get(&MAIN_END), get(&RENDER_START), get(&RENDER_END));
    *prev_start = get(&MAIN_START);
    if ms <= 0.0 || me < ms || re < rs {
        return;
    }
    let main = (me - ms) as f32;
    let extract = if rs >= me { (rs - me) as f32 } else { 0.0 };
    let render = (re - rs) as f32;
    let cb = web::cpu_last() as f32;
    let mut t = [rs; 8];
    for (i, a) in SPLIT.iter().enumerate() {
        t[i + 1] = get(a);
    }
    t[7] = re;
    let mut split = [0.0f32; 7];
    for i in 0..7 {
        split[i] = if t[i + 1] >= t[i] && t[i] >= rs { (t[i + 1] - t[i]) as f32 } else { 0.0 };
    }
    *f = CpuFrame { main, extract, render, total: if cb > 0.0 { cb } else { main + extract + render }, split };
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<CpuFrame>()
        .add_systems(First, main_start.after(crate::pipelined::DeferredRenderSet))
        .add_systems(Last, main_end)
        .add_systems(PreUpdate, publish);
    if let Some(r) = app.get_sub_app_mut(RenderApp) {
        r.add_systems(Render, (render_start.in_set(RenderSystems::ExtractCommands), render_end.in_set(RenderSystems::Cleanup)));
        use RenderSystems as R;
        r.add_systems(
            Render,
            (
                split::<0>.after(R::ExtractCommands).before(R::PrepareMeshes).before(R::PrepareAssets),
                split::<1>.after(R::PrepareViews).before(R::Queue),
                split::<2>.after(R::Queue).before(R::PhaseSort),
                split::<3>.after(R::PhaseSort).before(R::Prepare),
                split::<4>.after(R::Prepare).before(R::Render),
                split::<5>.after(R::Render).before(R::Cleanup),
            ),
        );
    }
}

/// What limits the frame rate, from p50s of the frame interval, the whole-frame GPU time and the CPU time
/// inside the frame callback, against the profile's frame budget (judged on frame p95):
/// `none` (within budget), `gpu` / `cpu` (one side alone is >= 75 % of the frame), `cpu+gpu` (their sum
/// explains the frame: no CPU/GPU overlap, as measured in iOS Safari — cutting either side helps, the larger
/// first), `present` (neither explains it: vsync, compositor, stalls), `unknown` (no timings).
pub fn bound(frame_p50: f64, frame_p95: f64, gpu: Option<f64>, cpu: Option<f64>, budget: f64) -> &'static str {
    if frame_p95 <= budget * 1.05 {
        return "none";
    }
    let f = frame_p50.max(0.001);
    match (gpu, cpu) {
        (Some(g), _) if g >= 0.75 * f => "gpu",
        (_, Some(c)) if c >= 0.75 * f => "cpu",
        (Some(g), Some(c)) if g + c >= 0.6 * f => "cpu+gpu",
        (Some(_), Some(_)) => "present",
        (Some(g), None) if g < f * 0.5 => "cpu",
        (Some(_), None) => "gpu",
        _ => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::bound;

    #[test]
    fn bound_rules() {
        // iPhone 11 walker, 30 fps profile: p95 45 > 33.3; cpu 7 + gpu 14 of 29 ms -> serial
        assert_eq!(bound(29.0, 45.0, Some(14.2), Some(7.0), 33.3), "cpu+gpu");
        assert_eq!(bound(29.0, 33.0, Some(14.2), Some(7.0), 33.3), "none");
        assert_eq!(bound(30.0, 40.0, Some(26.0), Some(3.0), 16.7), "gpu");
        assert_eq!(bound(30.0, 40.0, Some(5.0), Some(25.0), 16.7), "cpu");
        assert_eq!(bound(30.0, 40.0, Some(5.0), Some(4.0), 16.7), "present");
        assert_eq!(bound(30.0, 40.0, None, None, 16.7), "unknown");
    }
}
