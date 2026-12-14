//! Single-threaded pipelined rendering for the web (`?pipelined=1|0`; decision 0021).
//!
//! iOS Safari fires `requestAnimationFrame` only once the GPU has finished the frame presented last, and the
//! rendering update that presents the canvas blocks the main thread until then. A frame computed inside rAF
//! therefore costs CPU + GPU in series (measured on iPhone 11: callback 9 ms, then 18 ms of GPU, next rAF 0 ms
//! after the GPU work completes). Bevy's `PipelinedRenderingPlugin` overlaps the main world of frame n+1 with the
//! render world of frame n on a second thread, which wasm does not have.
//!
//! This plugin reorders one `App::update` instead: the render world runs **first** (frame n, extracted at the
//! end of the previous update: prepare, encode, `queue.submit`), then the main world of frame n+1 and its
//! extraction. The GPU starts on frame n at the submit, while the CPU runs frame n+1's game logic and
//! extraction; only the render-world CPU stays in series with the GPU. Cost: one frame more between input and
//! photons (the same as Bevy's pipelined rendering on native).
//!
//! Mechanics (as Bevy's plugin): `cleanup` removes the `RenderApp` sub-app and keeps it in a main-world
//! non-send resource; a `DeferredExtractApp` sub-app's extract function extracts the main world into it; an
//! exclusive system at the very start of `First` runs the render app's update on what was extracted.

use bevy::app::{AppLabel, SubApp};
use bevy::prelude::*;
use bevy::render::RenderApp;

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, AppLabel)]
struct DeferredExtractApp;

/// The deferred render-world update at the start of `First` (order CPU probes after it).
#[derive(bevy::ecs::schedule::SystemSet, Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub struct DeferredRenderSet;

/// The render sub-app, owned by the main world between updates.
struct DeferredRender {
    app: SubApp,
    /// Extracted but not rendered yet.
    pending: bool,
}

/// Set before the first update when the render world runs one update late (report: `pipelined`).
#[derive(Resource, Clone, Copy, Debug)]
pub struct Pipelined(pub bool);

pub struct DeferredRenderPlugin;

impl Plugin for DeferredRenderPlugin {
    fn build(&self, app: &mut App) {
        if app.get_sub_app(RenderApp).is_none() {
            return;
        }
        let mut sub = SubApp::new();
        sub.set_extract(deferred_extract);
        app.insert_sub_app(DeferredExtractApp, sub);
        app.insert_resource(Pipelined(true));
        app.add_systems(First, run_deferred_render.in_set(DeferredRenderSet).before(bevy::time::TimeSystems));
    }

    fn cleanup(&self, app: &mut App) {
        if app.get_sub_app(DeferredExtractApp).is_none() {
            return;
        }
        let Some(render) = app.remove_sub_app(RenderApp) else { return };
        app.insert_non_send(DeferredRender { app: render, pending: false });
    }
}

fn deferred_extract(main_world: &mut World, _: &mut World) {
    let Some(mut d) = main_world.remove_non_send::<DeferredRender>() else { return };
    if d.pending {
        // an update without `First` (should not happen): render the old extraction before replacing it
        d.app.update();
    }
    d.app.extract(main_world);
    d.pending = true;
    main_world.insert_non_send(d);
}

fn run_deferred_render(world: &mut World) {
    let Some(mut d) = world.remove_non_send::<DeferredRender>() else { return };
    if d.pending {
        d.app.update();
        d.pending = false;
    }
    world.insert_non_send(d);
}
