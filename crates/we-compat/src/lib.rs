//! Browser compatibility layer of `we`.
//!
//! * [`wgsl`] — WGSL passes and the strict WebKit checker (WE-0002).
//! * [`WeCompatPlugin`] — installs the WGSL pass at the WebGPU boundary on wasm.
//!
//! # Where the pass runs, and why there
//!
//! On the WebGPU backend Bevy 0.20 hands the WESL-composed WGSL to wgpu as
//! `ShaderSource::Wgsl`, and wgpu 30 passes the string untouched to
//! `GPUDevice.createShaderModule` (no naga round-trip). Bevy has no public hook
//! between composition and `create_shader_module` (`PipelineCache` builds its
//! `ShaderCache` with a private `load_module` fn pointer), and wrapping the wgpu
//! device would mean re-implementing the whole `DeviceInterface`. So the pass is
//! installed one step later, where the text actually leaves Rust: the plugin wraps
//! `GPUDevice.prototype.createShaderModule` and runs [`process_wgsl`] (Rust) on
//! every descriptor. This sees exactly the text WebKit compiles, covers every
//! shader (Bevy, user WGSL, anything else on the page's devices) and needs no fork.
//! On native targets wgpu translates WGSL through naga to MSL/SPIR-V/HLSL, so the
//! WebKit restriction does not apply and the plugin does nothing.

pub mod wgsl;

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

pub use wgsl::{canonical_order, check_wgsl_webkit, fix_wgsl_webkit, Fixed, Issue, WE_0002};

static HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
static SHADERS_SEEN: AtomicUsize = AtomicUsize::new(0);
static SHADERS_FIXED: AtomicUsize = AtomicUsize::new(0);
static LETS_INLINED: AtomicUsize = AtomicUsize::new(0);
static SHADERS_REORDERED: AtomicUsize = AtomicUsize::new(0);
static UNFIXED_ISSUES: AtomicUsize = AtomicUsize::new(0);

/// Counters of the WGSL compat pass since start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompatStats {
    /// `true` if the WebGPU hook is active (wasm + WebGPU present).
    pub hook_installed: bool,
    /// Shader modules that went through [`process_wgsl`].
    pub shaders_seen: usize,
    /// Shader modules that had to be rewritten.
    pub shaders_fixed: usize,
    /// Total `let` statements inlined.
    pub lets_inlined: usize,
    /// Shader modules whose declarations were put in the canonical order ([`canonical_order`]).
    pub shaders_reordered: usize,
    /// WE-0002 issues left in the code after the pass (not auto-fixable).
    pub unfixed_issues: usize,
}

/// Current counters.
pub fn stats() -> CompatStats {
    CompatStats {
        hook_installed: HOOK_INSTALLED.load(Relaxed),
        shaders_seen: SHADERS_SEEN.load(Relaxed),
        shaders_fixed: SHADERS_FIXED.load(Relaxed),
        lets_inlined: LETS_INLINED.load(Relaxed),
        shaders_reordered: SHADERS_REORDERED.load(Relaxed),
        unfixed_issues: UNFIXED_ISSUES.load(Relaxed),
    }
}

/// Runs the WebKit pass on one shader and puts its declarations in the canonical order, updates [`stats`], logs
/// what it could not fix. Returns the rewritten code, or `None` if the input needs no change.
pub fn process_wgsl(code: &str) -> Option<String> {
    SHADERS_SEEN.fetch_add(1, Relaxed);
    let fixed = fix_wgsl_webkit(code);
    let after = fixed.as_ref().map_or(code, |f| f.code.as_str());
    let left = check_wgsl_webkit(after);
    if !left.is_empty() {
        UNFIXED_ISSUES.fetch_add(left.len(), Relaxed);
        for issue in &left {
            tracing::warn!("we-compat: {issue}");
        }
    }
    // the same text on every load, so the browser's shader cache hits (ADR 0027)
    let ordered = canonical_order(after);
    if ordered.is_some() {
        SHADERS_REORDERED.fetch_add(1, Relaxed);
    }
    if let Some(fixed) = &fixed {
        SHADERS_FIXED.fetch_add(1, Relaxed);
        LETS_INLINED.fetch_add(fixed.lets_inlined, Relaxed);
        tracing::debug!("we-compat: WE-0002 inlined {} handle lets", fixed.lets_inlined);
    }
    ordered.or(fixed.map(|f| f.code))
}

/// Installs the WGSL pass in front of `GPUDevice.prototype.createShaderModule`.
/// Idempotent. Returns `true` if the hook is active (always `false` off wasm).
pub fn install_webgpu_hook() -> bool {
    if HOOK_INSTALLED.load(Relaxed) {
        return true;
    }
    #[cfg(target_arch = "wasm32")]
    match web::install() {
        Ok(true) => HOOK_INSTALLED.store(true, Relaxed),
        Ok(false) => tracing::warn!("we-compat: no GPUDevice in this browser, WGSL pass not installed"),
        Err(e) => tracing::error!("we-compat: failed to install WGSL pass: {e:?}"),
    }
    HOOK_INSTALLED.load(Relaxed)
}

pub mod lut;

/// Bevy plugin: installs the WebGPU WGSL compat pass. Add it before `DefaultPlugins`
/// (the hook must be in place before the first pipeline is compiled).
#[derive(Default)]
pub struct WeCompatPlugin;

impl bevy_app::Plugin for WeCompatPlugin {
    fn build(&self, app: &mut bevy_app::App) {
        install_webgpu_hook();
        // the one tonemapping LUT (the workspace Bevy has `tonemapping_luts` off, ADR 0029)
        app.add_plugins(lut::TonyLutPlugin);
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use js_sys::{Function, Reflect};
    use wasm_bindgen::prelude::*;

    /// Wraps `GPUDevice.prototype.createShaderModule`. The JS trampoline is the
    /// minimum needed to keep `this`; the rewrite itself is Rust ([`super::process_wgsl`]).
    pub fn install() -> Result<bool, JsValue> {
        let ctor = Reflect::get(&js_sys::global(), &"GPUDevice".into())?;
        if ctor.is_undefined() {
            return Ok(false);
        }
        let proto = Reflect::get(&ctor, &"prototype".into())?;
        let orig = Reflect::get(&proto, &"createShaderModule".into())?;
        if Reflect::has(&orig, &"__weCompat".into())? {
            return Ok(true);
        }
        let fix = Closure::<dyn FnMut(String) -> JsValue>::new(|code: String| match super::process_wgsl(&code) {
            Some(c) => JsValue::from_str(&c),
            None => JsValue::UNDEFINED,
        });
        let make = Function::new_with_args(
            "orig, fix",
            "const f = function (desc) {\
               if (desc && typeof desc.code === 'string') { const c = fix(desc.code); if (c !== undefined) desc.code = c; }\
               return orig.call(this, desc);\
             };\
             f.__weCompat = true; return f;",
        );
        let wrapped = make.call2(&JsValue::NULL, &orig, fix.as_ref())?;
        fix.forget();
        Reflect::set(&proto, &"createShaderModule".into(), &wrapped)?;
        Ok(true)
    }
}

/// Content stamp of the engine sources this crate was compiled from (`WE_ENGINE_REV`, set by `we build`;
/// reading it makes cargo recompile the crate when it changes, even in a target dir shared by several
/// checkouts — docs/decisions/0016-water-cost.md). `"unstamped"` = built by plain cargo.
pub const ENGINE_REV: &str = match option_env!("WE_ENGINE_REV") {
    Some(v) => v,
    None => "unstamped",
};
