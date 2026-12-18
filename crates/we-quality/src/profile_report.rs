//! Profile report ("quality compiler report"): what the engine substitutes on a device profile compared with
//! maximum quality, what each substitution saves (bytes, ms) and costs (FLIP vs the max-quality frame), plus a
//! verdict line an agent can paste: «Готово для iPhone 11: p95 31 мс (бюджет 33,3), заменено 6 вещей, …».
//!
//! Pure logic (no Bevy, no I/O): the CLI (`we report --profile <id>`) runs the page with pinned knobs
//! (`?knobs=…&phys=…&texfmt=…`, see [`Plan::query`]) and fills in the measurements.
//!
//! * **Max quality** = the best value of every knob over all built-in profiles' start states
//!   ([`max_knobs`], [`max_physics`]) and uncompressed RGBA8 textures.
//! * **Chosen** = what the profile runs with: the governor's knobs from a run on the device
//!   (`source: device`) or the profile's start knobs (`source: emulated`, no governor adaptation).
//! * One [`Substitution`] per knob that differs (+ physics, texture format). Each is measured by toggling it:
//!   `ms` = cost saved (run with that one knob back at max − run with the chosen set),
//!   `flip` = FLIP vs the max-quality frame of max quality with only this substitution applied.

use crate::physics::PhysicsKnobs;
use crate::profile::{BUILTIN, DeviceProfile, FogQuality, Knobs, KnobRanges, Range, ShadowFilter};
use serde::Serialize;
use serde_json::{Value, json};

/// Ц5 (docs/ROADMAP.md): mean FLIP over the poses vs the max-quality reference.
pub const FLIP_THRESHOLD: f64 = 0.15;
/// Schema id of the JSON report.
pub const SCHEMA: &str = "we.profile-report/1";

/// Where the chosen knobs and the frame numbers come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// A governed run on the device itself (knobs after the governor's adaptation).
    Device,
    /// Desktop browser at the profile's resolution with its start knobs, no governor: an estimate.
    Emulated,
}

impl FogQuality {
    pub fn parse(s: &str) -> Option<FogQuality> {
        match s {
            "off" => Some(FogQuality::Off),
            "low" => Some(FogQuality::Low),
            "medium" => Some(FogQuality::Medium),
            "high" => Some(FogQuality::High),
            _ => None,
        }
    }
}

/// Volumetric fog of a quality level: (resolution divisor, ray-march steps); (0, 0) = no volumetric pass.
/// The facade's `apply_atmosphere` uses this table (single source).
pub fn fog_params(q: FogQuality) -> (u32, u32) {
    match q {
        FogQuality::High => (2, 24),
        FogQuality::Medium => (4, 12),
        FogQuality::Low => (8, 8),
        FogQuality::Off => (0, 0),
    }
}

fn all_profiles() -> Vec<DeviceProfile> {
    BUILTIN.iter().filter_map(|(_, s)| DeviceProfile::parse(s).ok()).collect()
}

/// Best value of every quality knob over the built-in profiles' start states.
pub fn max_knobs() -> Knobs {
    let ps = all_profiles();
    let mut k = ps[0].start.clone();
    for p in &ps[1..] {
        let s = &p.start;
        k.resolution_scale = k.resolution_scale.max(s.resolution_scale);
        k.cluster_lod_px = k.cluster_lod_px.min(s.cluster_lod_px);
        k.shadow_map_size = k.shadow_map_size.max(s.shadow_map_size);
        k.shadow_cascades = k.shadow_cascades.max(s.shadow_cascades);
        k.fog = k.fog.max(s.fog);
        k.msaa = k.msaa.max(s.msaa);
        k.reflections = k.reflections.max(s.reflections);
        k.point_shadows = k.point_shadows.max(s.point_shadows);
        k.point_shadow_size = k.point_shadow_size.max(s.point_shadow_size);
        k.shadow_filter = k.shadow_filter.max(s.shadow_filter);
    }
    k
}

/// Best physics knobs over the built-in profiles' `physics.start`.
pub fn max_physics() -> PhysicsKnobs {
    let ps = all_profiles();
    let mut k = ps[0].physics.start.clone();
    for p in &ps[1..] {
        let s = &p.physics.start;
        k.step_hz = k.step_hz.max(s.step_hz);
        k.substeps = k.substeps.max(s.substeps);
        k.solver_iterations = k.solver_iterations.max(s.solver_iterations);
        k.max_deformables = k.max_deformables.max(s.max_deformables);
        k.freeze_distance = k.freeze_distance.max(s.freeze_distance);
    }
    k
}

/// Texture variant a profile's GPU loads (we-clusters-bevy `pick_variant`: astc → bc7 → etc2 → rgba).
pub fn texture_variant(p: &DeviceProfile) -> &'static str {
    use crate::profile::Support;
    if p.features.astc == Support::Yes {
        "astc"
    } else if p.gpu_class.contains("android") || p.id.contains("android") {
        "etc2"
    } else {
        "bc7"
    }
}

/// Texture variant of the max-quality reference (uncompressed).
pub const MAX_TEXTURE: &str = "rgba";

fn fmt_num(x: f32) -> String {
    let r = (x as f64 * 1000.0).round() / 1000.0;
    if r.fract() == 0.0 { format!("{}", r as i64) } else { format!("{r}") }
}

/// `res:0.75,lod:2,shadow:1024,casc:2,fog:medium,msaa:4,refl:medium,pshadow:2,psize:1024,sfilter:gauss`
/// (page flag `?knobs=`).
pub fn knobs_query(k: &Knobs) -> String {
    format!(
        "res:{},lod:{},shadow:{},casc:{},fog:{},msaa:{},refl:{},pshadow:{},psize:{},sfilter:{},fx:{}{}",
        fmt_num(k.resolution_scale),
        fmt_num(k.cluster_lod_px),
        k.shadow_map_size,
        k.shadow_cascades,
        k.fog.as_str(),
        k.msaa,
        k.reflections.as_str(),
        k.point_shadows,
        k.point_shadow_size,
        k.shadow_filter.as_str(),
        k.effects.as_str(),
        if k.upscale == crate::profile::Upscale::Off { String::new() } else { format!(",up:{}", k.upscale.as_str()) }
    )
}

/// Parses `?knobs=` (any subset; the rest from `base`).
pub fn parse_knobs(s: &str, base: &Knobs) -> Result<Knobs, String> {
    let mut k = base.clone();
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (key, v) = part.split_once(':').ok_or_else(|| format!("knobs: '{part}' is not key:value"))?;
        let f = || v.parse::<f32>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("knobs: bad number in '{part}'"));
        let u = || v.parse::<u32>().map_err(|_| format!("knobs: bad integer in '{part}'"));
        let q = || FogQuality::parse(v).ok_or_else(|| format!("knobs: '{part}': off|low|medium|high"));
        match key {
            "res" => k.resolution_scale = f()?.min(2.0),
            "lod" => k.cluster_lod_px = f()?,
            "shadow" => k.shadow_map_size = u()?.clamp(256, 8192),
            "casc" => k.shadow_cascades = u()?.clamp(1, 4),
            "fog" => k.fog = q()?,
            "msaa" => k.msaa = if u()? >= 4 { 4 } else { 1 },
            "refl" => k.reflections = q()?,
            "pshadow" => k.point_shadows = u()?.min(8),
            "psize" => k.point_shadow_size = u()?.clamp(128, 4096),
            "sfilter" => k.shadow_filter = ShadowFilter::parse(v).ok_or_else(|| format!("knobs: sfilter:{v} (hw|gauss)"))?,
            "fx" => k.effects = q()?,
            "up" => k.upscale = crate::profile::Upscale::parse(v).ok_or_else(|| format!("knobs: up:{v} (off|taa)"))?,
            _ => return Err(format!("knobs: unknown key '{key}' (res lod shadow casc fog msaa refl pshadow psize sfilter fx up)")),
        }
    }
    Ok(k)
}

/// `hz:60,sub:6,it:3,def:4,freeze:40` (page flag `?phys=`).
pub fn phys_query(k: &PhysicsKnobs) -> String {
    format!("hz:{},sub:{},it:{},def:{},freeze:{}", fmt_num(k.step_hz), k.substeps, k.solver_iterations, k.max_deformables, fmt_num(k.freeze_distance))
}

pub fn parse_phys(s: &str, base: &PhysicsKnobs) -> Result<PhysicsKnobs, String> {
    let mut k = base.clone();
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (key, v) = part.split_once(':').ok_or_else(|| format!("phys: '{part}' is not key:value"))?;
        let f = || v.parse::<f32>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("phys: bad number in '{part}'"));
        let u = || v.parse::<u32>().map_err(|_| format!("phys: bad integer in '{part}'"));
        match key {
            "hz" => k.step_hz = f()?.clamp(10.0, 240.0),
            "sub" => k.substeps = u()?.max(1),
            "it" => k.solver_iterations = u()?.max(1),
            "def" => k.max_deformables = u()?,
            "freeze" => k.freeze_distance = f()?,
            _ => return Err(format!("phys: unknown key '{key}' (hz sub it def freeze)")),
        }
    }
    Ok(k)
}

impl DeviceProfile {
    /// This profile with every quality knob pinned at `k` (start = `k`, ranges widened to hold it, empty
    /// ladder): the governor cannot move. Used for toggle measurements and snapshots (`?knobs=`).
    pub fn pinned(&self, k: &Knobs) -> DeviceProfile {
        let mut p = self.clone();
        let r = &self.knobs;
        let widen = |r: Range, v: f32| Range { min: r.min.min(v), max: r.max.max(v) };
        p.knobs = KnobRanges {
            resolution_scale: widen(r.resolution_scale, k.resolution_scale),
            cluster_lod_px: widen(r.cluster_lod_px, k.cluster_lod_px),
            shadow_map_size: widen(r.shadow_map_size, k.shadow_map_size as f32),
            shadow_cascades: widen(r.shadow_cascades, k.shadow_cascades as f32),
            fog_min: r.fog_min.min(k.fog),
            fog_max: r.fog_max.max(k.fog),
            msaa: if r.msaa.contains(&k.msaa) { r.msaa.clone() } else { [r.msaa.clone(), vec![k.msaa]].concat() },
            reflections_min: r.reflections_min.min(k.reflections),
            reflections_max: r.reflections_max.max(k.reflections),
            point_shadows: widen(r.point_shadows, k.point_shadows as f32),
            point_shadow_size: widen(r.point_shadow_size, k.point_shadow_size as f32),
        };
        p.start = k.clone();
        p.ladder.clear();
        p
    }
}

/// Human text for a knob value (ru, en): what the engine actually does at that value.
pub fn describe(knob: &str, v: &Value) -> (String, String) {
    let s = v.as_str().unwrap_or("");
    let n = v.as_f64().unwrap_or(0.0);
    match knob {
        "resolution_scale" => (format!("×{} ({} % пикселей)", ru(n, 2), (n * n * 100.0).round()), format!("×{n} ({}% of the pixels)", (n * n * 100.0).round())),
        "cluster_lod_px" => (format!("{} px", ru(n, 1)), format!("{n} px")),
        "shadow_map_size" => (format!("{n} px"), format!("{n} px")),
        "shadow_cascades" => (format!("{n}"), format!("{n}")),
        "point_shadows" => (format!("ламп с тенями: не больше {n} (ближайшие к камере)"), format!("up to {n} shadowed point lights (nearest the camera)")),
        "point_shadow_size" => (format!("{n} px × 6 граней"), format!("{n} px × 6 faces")),
        "shadow_filter" => match s {
            "hw" => ("hw: один аппаратный отсчёт 2×2, жёсткие края".into(), "hw: one hardware 2×2 tap, hard edges".into()),
            _ => ("gauss: мягкий фильтр Гаусса (8–9 отсчётов)".into(), "gauss: soft Gaussian filter (8–9 taps)".into()),
        },
        "msaa" => (format!("{n}×"), format!("{n}×")),
        "fog" => {
            let (div, steps) = fog_params(FogQuality::parse(s).unwrap_or(FogQuality::Off));
            if steps == 0 {
                ("off: без тумана".into(), "off: no fog".into())
            } else {
                (format!("{s}: 1/{div} разрешения × {steps} шагов"), format!("{s}: 1/{div} res × {steps} steps"))
            }
        }
        // mirrors we_light::ReflectionQuality::preset and the facade's water mapping (crates/we/src/water.rs)
        "reflections" => match s {
            "high" => (
                "high: вода planar 1/2, 2 зеркала в полном разрешении, стекло с преломлением, пробы 128 px, ProbeLit вкл.".into(),
                "high: water planar 1/2, 2 mirrors at full res, glass refraction, probes 128 px, ProbeLit on".into(),
            ),
            "medium" => (
                "medium: вода planar 1/4, 1 зеркало в 1/2, стекло с преломлением, пробы 64 px, ProbeLit вкл.".into(),
                "medium: water planar 1/4, 1 mirror at 1/2, glass refraction, probes 64 px, ProbeLit on".into(),
            ),
            _ => (
                "low: вода отражает только небо, зеркала — кубокарта проб, стекло без преломления, пробы 32 px, ProbeLit выкл.".into(),
                "low: water reflects the sky only, mirrors use the probe cubemap, no glass refraction, probes 32 px, ProbeLit off".into(),
            ),
        },
        "upscale" => match s {
            "taa" => (
                "taa: дрожание проекции + накопление кадров в полном разрешении, резкость; MSAA выкл.".into(),
                "taa: jittered frames accumulated at the output resolution, sharpened; MSAA off".into(),
            ),
            _ => ("off: билинейное растяжение".into(), "off: bilinear stretch".into()),
        },
        "texture_format" => {
            let name = match s {
                "astc" => "ASTC 4×4",
                "bc7" => "BC7",
                "etc2" => "ETC2",
                _ => "RGBA8",
            };
            (name.into(), name.into())
        }
        "physics" => {
            let g = |k: &str| v[k].as_f64().unwrap_or(0.0);
            (
                format!(
                    "{} Гц, {} подшагов, {} итер., до {} деформ., заморозка {} м",
                    ru(g("step_hz"), 1), g("substeps"), g("solver_iterations"), g("max_deformables"), ru(g("freeze_distance"), 1)
                ),
                format!(
                    "{} Hz, {} substeps, {} iterations, ≤{} deformables, freeze {} m",
                    en(g("step_hz"), 1), g("substeps"), g("solver_iterations"), g("max_deformables"), en(g("freeze_distance"), 1)
                ),
            )
        }
        _ => (v.to_string(), v.to_string()),
    }
}

/// (ru, en) name of a substitution.
pub fn title(id: &str) -> (&'static str, &'static str) {
    match id {
        "resolution_scale" => ("разрешение 3D", "render resolution"),
        "cluster_lod_px" => ("порог LOD кластеров", "cluster LOD threshold"),
        "shadow_map_size" => ("карта теней", "shadow map size"),
        "shadow_cascades" => ("каскады теней", "shadow cascades"),
        "point_shadows" => ("тени точечных ламп", "point-light shadows"),
        "point_shadow_size" => ("кубокарта теней ламп", "point shadow cube size"),
        "shadow_filter" => ("фильтр теней", "shadow filtering"),
        "fog" => ("объёмный туман", "volumetric fog"),
        "msaa" => ("сглаживание MSAA", "MSAA"),
        "reflections" => ("отражения (вода, зеркала, пробы)", "reflections (water, mirrors, probes)"),
        "upscale" => ("апскейл до экрана", "upscaler"),
        "texture_format" => ("формат текстур", "texture format"),
        "physics" => ("физика", "physics"),
        _ => ("?", "?"),
    }
}

/// Things a reader might expect in the list that the engine does not substitute per profile (yet).
pub fn not_substituted() -> Vec<Value> {
    [
        ("impostor_distance", "даль импостеров одинакова на всех профилях (кластерный LOD сам решает, когда корень DAG = импостер)", "impostor switch is the cluster LOD cut itself; no per-profile knob"),
        ("foliage_thinning", "прореживания листвы по профилю нет: число инстансов задаёт игра", "no per-profile foliage thinning: the game sets instance counts"),
        ("texture_size", "размер текстур и мипы одинаковы (полная цепочка); по профилю меняется только формат", "same texture size and full mip chain on every profile; only the format differs"),
        ("audio", "звук одинаков (синтез, без файлов)", "audio is identical (synthesized, no files)"),
    ]
    .iter()
    .map(|(id, ru, en)| json!({ "id": id, "why_ru": ru, "why_en": en }))
    .collect()
}

/// One substitution: knob `id` at max quality (`from`) vs on the profile (`to`), page queries to measure it,
/// and the measurements (filled by the CLI).
#[derive(Debug, Clone, Serialize)]
pub struct Substitution {
    pub id: String,
    pub what_ru: String,
    pub what_en: String,
    pub from: Value,
    pub to: Value,
    pub from_ru: String,
    pub to_ru: String,
    pub from_en: String,
    pub to_en: String,
    /// Page query of the chosen set with only this substitution reverted to max (ms toggle).
    pub revert_query: String,
    /// Page query of max quality with only this substitution applied (FLIP isolation).
    pub alone_query: String,
    /// Download delta (bytes, negative = the profile downloads less). `None` = not measured.
    pub bytes_delta: Option<i64>,
    /// GPU/CPU time this substitution saves (ms; positive = cheaper on the profile). `None` = not measured.
    pub ms_saved: Option<Value>,
    /// FLIP vs the max-quality frame with only this substitution applied: `{mean, poses: {pose: mean}}`.
    pub flip: Option<Value>,
    pub notes: Vec<String>,
}

/// Everything needed to measure a profile: chosen vs max knobs and the substitutions between them.
#[derive(Debug, Clone)]
pub struct Plan {
    pub profile: DeviceProfile,
    pub source: Source,
    pub max: Knobs,
    pub chosen: Knobs,
    pub max_phys: PhysicsKnobs,
    pub chosen_phys: PhysicsKnobs,
    pub max_tex: String,
    pub chosen_tex: String,
}

impl Plan {
    /// Emulated plan: the profile's start knobs (what it runs with before any governor decision).
    pub fn emulated(profile: &DeviceProfile) -> Plan {
        Plan::new(profile, Source::Emulated, profile.start.clone(), profile.physics.start.clone())
    }

    pub fn new(profile: &DeviceProfile, source: Source, chosen: Knobs, chosen_phys: PhysicsKnobs) -> Plan {
        Plan {
            profile: profile.clone(),
            source,
            max: max_knobs(),
            chosen,
            max_phys: max_physics(),
            chosen_phys,
            max_tex: MAX_TEXTURE.into(),
            chosen_tex: texture_variant(profile).into(),
        }
    }

    /// Page query pinning a full knob set (no governor, quality and physics).
    pub fn query(&self, k: &Knobs, ph: &PhysicsKnobs, tex: &str) -> String {
        format!("profile={}&gov=0&physgov=0&knobs={}&phys={}&texfmt={tex}", self.profile.id, knobs_query(k), phys_query(ph))
    }
    pub fn chosen_query(&self) -> String {
        self.query(&self.chosen, &self.chosen_phys, &self.chosen_tex)
    }
    pub fn max_query(&self) -> String {
        self.query(&self.max, &self.max_phys, &self.max_tex)
    }

    /// One substitution per differing knob, in ladder-ish order (pixels first).
    pub fn substitutions(&self) -> Vec<Substitution> {
        let mut out = vec![];
        let kj = |k: &Knobs| crate::governor::knobs_json(k);
        let (mj, cj) = (kj(&self.max), kj(&self.chosen));
        for id in ["resolution_scale", "msaa", "cluster_lod_px", "shadow_map_size", "shadow_cascades", "point_shadows", "point_shadow_size", "shadow_filter", "fog", "reflections"] {
            if mj[id] == cj[id] {
                continue;
            }
            let set = |base: &Knobs, from: &Knobs| {
                let mut k = base.clone();
                match id {
                    "resolution_scale" => k.resolution_scale = from.resolution_scale,
                    "msaa" => k.msaa = from.msaa,
                    "cluster_lod_px" => k.cluster_lod_px = from.cluster_lod_px,
                    "shadow_map_size" => k.shadow_map_size = from.shadow_map_size,
                    "shadow_cascades" => k.shadow_cascades = from.shadow_cascades,
                    "point_shadows" => k.point_shadows = from.point_shadows,
                    "point_shadow_size" => k.point_shadow_size = from.point_shadow_size,
                    "shadow_filter" => k.shadow_filter = from.shadow_filter,
                    "fog" => k.fog = from.fog,
                    _ => k.reflections = from.reflections,
                }
                k
            };
            let revert = set(&self.chosen, &self.max);
            let alone = set(&self.max, &self.chosen);
            out.push(self.sub(
                id,
                mj[id].clone(),
                cj[id].clone(),
                self.query(&revert, &self.chosen_phys, &self.chosen_tex),
                self.query(&alone, &self.max_phys, &self.max_tex),
            ));
        }
        if self.max_tex != self.chosen_tex {
            out.push(self.sub(
                "texture_format",
                json!(self.max_tex),
                json!(self.chosen_tex),
                self.query(&self.chosen, &self.chosen_phys, &self.max_tex),
                self.query(&self.max, &self.max_phys, &self.chosen_tex),
            ));
        }
        if self.max_phys != self.chosen_phys {
            out.push(self.sub(
                "physics",
                self.max_phys.to_json(),
                self.chosen_phys.to_json(),
                self.query(&self.chosen, &self.max_phys, &self.chosen_tex),
                self.query(&self.max, &self.chosen_phys, &self.max_tex),
            ));
        }
        out
    }

    fn sub(&self, id: &str, from: Value, to: Value, revert_query: String, alone_query: String) -> Substitution {
        let (what_ru, what_en) = title(id);
        let (from_ru, from_en) = describe(id, &from);
        let (to_ru, to_en) = describe(id, &to);
        Substitution {
            id: id.into(),
            what_ru: what_ru.into(),
            what_en: what_en.into(),
            from,
            to,
            from_ru,
            to_ru,
            from_en,
            to_en,
            revert_query,
            alone_query,
            bytes_delta: None,
            ms_saved: None,
            flip: None,
            notes: vec![],
        }
    }
}

// ------------------------------------------------------------------ verdict

/// Russian number: decimal comma, `d` decimals, trailing zeros trimmed (31 → «31», 33.3 → «33,3»).
pub fn ru(x: f64, d: usize) -> String {
    let s = format!("{x:.d$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    s.replace('.', ",")
}

fn en(x: f64, d: usize) -> String {
    let s = format!("{x:.d$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

/// «вещь», «вещи», «вещей».
pub fn ru_things(n: usize) -> &'static str {
    let (m10, m100) = (n % 10, n % 100);
    if m10 == 1 && m100 != 11 {
        "вещь"
    } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
        "вещи"
    } else {
        "вещей"
    }
}

/// Inputs of the verdict (all from the report JSON, so tests can build them by hand).
#[derive(Debug, Clone, Default)]
pub struct VerdictIn {
    pub profile_name: String,
    pub emulated: bool,
    pub emulated_on: String,
    pub frame_p95: Option<f64>,
    pub frame_budget: f64,
    pub gpu_p95: Option<f64>,
    pub budget_ok: bool,
    /// Failing budget checks: (code, short message).
    pub budget_failed: Vec<(String, String)>,
    pub substitutions: usize,
    pub flip_mean: Option<f64>,
    /// (ru what, ru from → to, flip mean) of the most visible substitution.
    pub most_visible: Option<(String, String, f64)>,
    /// (ru what, ms saved) of the most expensive substitution (when FLIP was skipped).
    pub most_costly: Option<(String, f64)>,
}

impl VerdictIn {
    pub fn ready(&self) -> bool {
        self.budget_ok && self.frame_p95.is_some() && self.flip_mean.is_none_or(|f| f <= FLIP_THRESHOLD)
    }

    /// (ru, en) verdict lines.
    pub fn lines(&self) -> (String, String) {
        let ready = self.ready();
        let name = &self.profile_name;
        let (head_ru, head_en) = match (ready, self.emulated) {
            (true, false) => (format!("Готово для {name}"), format!("Done for {name}")),
            (true, true) => (format!("Готово для {name} (оценка: {} без устройства)", self.emulated_on), format!("Done for {name} (estimate: {} without the device)", self.emulated_on)),
            (false, false) => (format!("Не готово для {name}"), format!("Not ready for {name}")),
            (false, true) => (format!("Не готово для {name} (оценка: {} без устройства)", self.emulated_on), format!("Not ready for {name} (estimate: {} without the device)", self.emulated_on)),
        };
        let mut ru_parts = vec![];
        let mut en_parts = vec![];
        match self.frame_p95 {
            Some(p) => {
                ru_parts.push(format!("p95 {} мс (бюджет {})", ru(p, 1), ru(self.frame_budget, 1)));
                en_parts.push(format!("p95 {} ms (budget {})", en(p, 1), en(self.frame_budget, 1)));
            }
            None => {
                ru_parts.push("p95 не измерен".into());
                en_parts.push("p95 not measured".into());
            }
        }
        if self.budget_ok {
            ru_parts.push("бюджеты пройдены".into());
            en_parts.push("budgets pass".into());
        } else {
            let codes: Vec<&str> = self.budget_failed.iter().map(|(c, _)| c.as_str()).collect();
            ru_parts.push(format!("бюджеты не пройдены: {}", codes.join(", ")));
            en_parts.push(format!("budgets fail: {}", codes.join(", ")));
        }
        let n = self.substitutions;
        ru_parts.push(format!("заменено {n} {}", ru_things(n)));
        en_parts.push(format!("{n} substitution{}", if n == 1 { "" } else { "s" }));
        match self.flip_mean {
            Some(f) => {
                let over = f > FLIP_THRESHOLD;
                ru_parts.push(format!("средний FLIP {}{}", ru(f, 3), if over { format!(" > порога {}", ru(FLIP_THRESHOLD, 2)) } else { String::new() }));
                en_parts.push(format!("mean FLIP {}{}", en(f, 3), if over { format!(" > threshold {}", en(FLIP_THRESHOLD, 2)) } else { String::new() }));
            }
            None => {
                ru_parts.push("FLIP не считался".into());
                en_parts.push("FLIP skipped".into());
            }
        }
        let mut ru_s = format!("{head_ru}: {}", ru_parts.join(", "));
        let mut en_s = format!("{head_en}: {}", en_parts.join(", "));
        if let Some((w, ch, f)) = &self.most_visible {
            ru_s.push_str(&format!("; самое заметное — {w} {ch} (FLIP {})", ru(*f, 3)));
            en_s.push_str(&format!("; most visible: {w} {ch} (FLIP {})", en(*f, 3)));
        } else if let Some((w, ms)) = &self.most_costly {
            ru_s.push_str(&format!("; самое дорогое — {w} (экономит {} мс GPU)", ru(*ms, 1)));
            en_s.push_str(&format!("; biggest saving: {w} ({} ms GPU)", en(*ms, 1)));
        }
        ru_s.push('.');
        en_s.push('.');
        (ru_s, en_s)
    }
}

/// Builds the verdict input from the assembled report JSON (`substitutions[]`, `headline`, `budget`, `flip`).
pub fn verdict_from(report: &Value) -> VerdictIn {
    let subs = report["substitutions"].as_array().cloned().unwrap_or_default();
    let flip_measured = report["flip"]["mean"].is_number();
    let most_visible = subs
        .iter()
        .filter(|_| flip_measured)
        .filter_map(|s| s["flip"]["mean"].as_f64().map(|f| (s, f)))
        .filter(|(_, f)| *f > 0.0)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(s, f)| (s["what_ru"].as_str().unwrap_or("").to_string(), format!("{} → {}", short(&s["from"]), short(&s["to"])), f));
    let most_costly = subs
        .iter()
        .filter_map(|s| s["ms_saved"]["gpu_p50"].as_f64().map(|m| (s, m)))
        .filter(|(_, m)| *m > 0.0)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(s, m)| (s["what_ru"].as_str().unwrap_or("").to_string(), m));
    let b = &report["budget"];
    VerdictIn {
        profile_name: report["profile"]["short"].as_str().or(report["profile"]["id"].as_str()).unwrap_or("?").to_string(),
        emulated: report["source"] == "emulated",
        emulated_on: report["measured_on"].as_str().unwrap_or("desktop").to_string(),
        frame_p95: report["headline"]["frame_ms_p95"].as_f64(),
        frame_budget: report["profile"]["frame_budget_ms"].as_f64().unwrap_or(33.3),
        gpu_p95: report["headline"]["gpu_ms_p95"].as_f64(),
        budget_ok: b["ok"].as_bool().unwrap_or(false),
        budget_failed: b["failed_checks"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| (c["code"].as_str().unwrap_or("").to_string(), c["message"].as_str().unwrap_or("").to_string()))
            .collect(),
        substitutions: subs.len(),
        flip_mean: report["flip"]["mean"].as_f64(),
        most_visible,
        most_costly,
    }
}

/// Compact value for verdict text: `0.75`, `4096`, `high`, `astc`, physics → `12 подшагов`.
fn short(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => ru(n.as_f64().unwrap_or(0.0), 3),
        Value::Object(o) => o.get("substeps").map(|s| format!("{s} подш.")).unwrap_or_else(|| v.to_string()),
        _ => v.to_string(),
    }
}

/// Short display name of a profile for the verdict: «iPhone 11 (A13), Safari iOS 26+» → «iPhone 11».
pub fn short_name(p: &DeviceProfile) -> String {
    let n = p.name.split([',', '(']).next().unwrap_or(&p.name).trim();
    if n.is_empty() { p.id.clone() } else { n.to_string() }
}

// ------------------------------------------------------------------ markdown

fn md_num(v: &Value, d: usize) -> String {
    v.as_f64().map(|x| ru(x, d)).unwrap_or_else(|| "—".into())
}

fn md_bytes(v: &Value) -> String {
    match v.as_i64() {
        None => "—".into(),
        Some(0) => "0".into(),
        Some(b) => {
            let mb = b as f64 / 1e6;
            if mb.abs() >= 0.1 { format!("{}{} МБ", if b > 0 { "+" } else { "" }, ru(mb, 2)) } else { format!("{}{} КБ", if b > 0 { "+" } else { "" }, ru(b as f64 / 1e3, 1)) }
        }
    }
}

/// Short human report (Russian, like the owner's chat) from the report JSON.
pub fn markdown(r: &Value) -> String {
    let mut s = String::new();
    let p = &r["profile"];
    s.push_str(&format!("# Отчёт профиля {} ({})\n\n", p["short"].as_str().unwrap_or(""), p["id"].as_str().unwrap_or("")));
    s.push_str(&format!("**{}**\n\n", r["verdict_ru"].as_str().unwrap_or("")));
    let src = if r["source"] == "device" {
        format!("устройство (`{}`), ручки — решения регулятора", r["measured_on"].as_str().unwrap_or(""))
    } else {
        format!(
            "**оценка**: `{}` в разрешении профиля {}, стартовые ручки профиля, без регулятора",
            r["measured_on"].as_str().unwrap_or(""),
            r["headline"]["emulated_size"].as_str().unwrap_or("")
        )
    };
    s.push_str(&format!("Источник: {src}. FLIP: снимки `{}` 640×360, эталон — максимальное качество.\n\n", r["flip"]["device"].as_str().unwrap_or("mac-chrome")));
    let h = &r["headline"];
    s.push_str(&format!(
        "Кадр p50/p95 {}/{} мс (бюджет {}), GPU p50/p95 {}/{} мс (бюджет {}), CPU p50 {} мс.\n\n",
        md_num(&h["frame_ms_p50"], 1),
        md_num(&h["frame_ms_p95"], 1),
        md_num(&p["frame_budget_ms"], 1),
        md_num(&h["gpu_ms_p50"], 1),
        md_num(&h["gpu_ms_p95"], 1),
        md_num(&p["gpu_budget_ms"], 1),
        md_num(&h["cpu_ms_p50"], 1),
    ));
    s.push_str("| Замена | Макс. качество → профиль | Байты | Экономит GPU p50, мс | FLIP |\n|---|---|---|---|---|\n");
    for x in r["substitutions"].as_array().into_iter().flatten() {
        s.push_str(&format!(
            "| {} | {} → {} | {} | {} | {} |\n",
            x["what_ru"].as_str().unwrap_or(""),
            x["from_ru"].as_str().unwrap_or(""),
            x["to_ru"].as_str().unwrap_or(""),
            md_bytes(&x["bytes_delta"]),
            md_num(&x["ms_saved"]["gpu_p50"], 2),
            md_num(&x["flip"]["mean"], 4),
        ));
    }
    if r["substitutions"].as_array().is_none_or(|a| a.is_empty()) {
        s.push_str("| — | профиль работает на максимальном качестве | | | |\n");
    }
    for x in r["substitutions"].as_array().into_iter().flatten() {
        for n in x["notes"].as_array().into_iter().flatten().filter_map(|n| n.as_str()) {
            s.push_str(&format!("\n- {}: {n}", x["what_ru"].as_str().unwrap_or("")));
        }
    }
    if r["substitutions"].as_array().into_iter().flatten().any(|x| x["notes"].as_array().is_some_and(|a| !a.is_empty())) {
        s.push('\n');
    }
    let f = &r["flip"];
    if let Some(poses) = f["poses"].as_object() {
        let per: Vec<String> = poses.iter().map(|(k, v)| format!("{k} {}", md_num(v, 4))).collect();
        s.push_str(&format!(
            "\nСредний FLIP профиль ↔ максимум: **{}** (порог Ц5 {}): {}.\n",
            md_num(&f["mean"], 4),
            ru(FLIP_THRESHOLD, 2),
            per.join(", ")
        ));
    } else {
        s.push_str("\nFLIP не считался (`--skip-flip`).\n");
    }
    let b = &r["budget"];
    s.push_str(&format!("\nБюджеты (`we budget`): {}", if b["ok"] == true { "пройдены" } else { "**не пройдены**" }));
    let fails: Vec<String> = b["failed_checks"].as_array().into_iter().flatten().map(|c| format!("{} {}", c["code"].as_str().unwrap_or(""), c["message"].as_str().unwrap_or(""))).collect();
    if !fails.is_empty() {
        s.push_str(&format!(": {}", fails.join("; ")));
    }
    let warns: Vec<String> = b["warning_checks"].as_array().into_iter().flatten().map(|c| format!("{} {}", c["code"].as_str().unwrap_or(""), c["message"].as_str().unwrap_or(""))).collect();
    if !warns.is_empty() {
        s.push_str(&format!(" (предупреждения: {})", warns.join("; ")));
    }
    let notes: Vec<&str> = b["notes"].as_array().into_iter().flatten().filter_map(|n| n.as_str()).collect();
    if !notes.is_empty() {
        s.push_str(&format!(". Замечания: {}", notes.join("; ")));
    }
    s.push_str(".\n\nНе заменяется по профилю: ");
    let ns: Vec<String> = r["not_substituted"].as_array().into_iter().flatten().map(|x| x["why_ru"].as_str().unwrap_or("").to_string()).collect();
    s.push_str(&ns.join("; "));
    s.push_str(".\n");
    if let Some(w) = r["warnings"].as_array().filter(|a| !a.is_empty()) {
        s.push_str("\nПредупреждения:\n");
        for x in w {
            s.push_str(&format!("- {} {}\n", x["code"].as_str().unwrap_or(""), x["message"].as_str().unwrap_or("")));
        }
    }
    s.push_str(&format!("\nВремя отчёта: {} с.\n", md_num(&json!(r["runtime_ms"]["total"].as_f64().map(|m| m / 1000.0)), 0)));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn max_is_best_of_all_starts() {
        let m = max_knobs();
        assert_eq!((m.resolution_scale, m.cluster_lod_px, m.shadow_map_size, m.shadow_cascades, m.msaa), (1.0, 1.0, 4096, 4, 4));
        assert_eq!((m.fog, m.reflections), (FogQuality::High, FogQuality::High));
        assert_eq!((m.point_shadows, m.point_shadow_size), (4, 1024));
        let p = max_physics();
        assert!(p.substeps >= 12 && p.max_deformables >= 16, "{p:?}");
    }

    #[test]
    fn knob_queries_round_trip_and_pin() {
        // iphone-15 starts with TAA.
        let p = DeviceProfile::load("iphone-15").unwrap();
        let q = knobs_query(&p.start);
        assert_eq!(q, "res:0.67,lod:1.5,shadow:2048,casc:3,fog:high,msaa:4,refl:medium,pshadow:2,psize:1024,sfilter:hw,fx:high,up:taa");
        assert_eq!(parse_knobs(&q, &max_knobs()).unwrap(), p.start);
        let partial = parse_knobs("fog:off,res:0.5", &p.start).unwrap();
        assert_eq!((partial.fog, partial.resolution_scale, partial.msaa), (FogQuality::Off, 0.5, 4));
        assert!(parse_knobs("zoom:2", &p.start).is_err() && parse_knobs("fog:ultra", &p.start).is_err());
        let ph = parse_phys(&phys_query(&p.physics.start), &max_physics()).unwrap();
        assert_eq!(ph, p.physics.start);
        // pinned at max: valid profile, start = max, governor has nothing to walk
        let pinned = p.pinned(&max_knobs());
        assert!(pinned.validate().is_ok(), "{:?}", pinned.validate());
        assert_eq!(pinned.knobs_at(0), max_knobs());
        assert_eq!(pinned.ladder_len(), 0);
    }

    #[test]
    fn emulated_plan_lists_every_differing_knob() {
        let p = DeviceProfile::load("iphone-11").unwrap();
        let plan = Plan::emulated(&p);
        let subs = plan.substitutions();
        let ids: Vec<&str> = subs.iter().map(|s| s.id.as_str()).collect();
        // iphone-11 starts with lean TAA (MSAA off) at 0.67 (decision 0021)
        // iPhone profiles start with the hardware 2x2 shadow filter (ADR 0024); iphone-11 with 512 px point shadows (ADR 0027)
        assert_eq!(ids, ["resolution_scale", "msaa", "cluster_lod_px", "shadow_map_size", "shadow_cascades", "point_shadows", "point_shadow_size", "shadow_filter", "fog", "reflections", "texture_format", "physics"]);
        let res = &subs[0];
        assert_eq!((res.from.clone(), res.to.clone()), (json!(1.0), json!(0.67)));
        // revert = chosen set with resolution back at 1; alone = max set with only resolution 0.67
        assert!(res.revert_query.contains("knobs=res:1,lod:3,shadow:1024"), "{}", res.revert_query);
        assert!(res.alone_query.contains("knobs=res:0.67,lod:1,shadow:4096,casc:4,fog:high"), "{}", res.alone_query);
        assert!(res.alone_query.contains("texfmt=rgba") && res.revert_query.contains("texfmt=astc"));
        // fog medium since ADR 0022 (1/4 resolution, 12 steps)
        assert!(subs[8].to_ru.contains("1/4") && subs[8].to_ru.contains("12 шагов"), "{}", subs[8].to_ru);
        assert_eq!((subs[5].from.clone(), subs[5].to.clone()), (json!(4), json!(1)));
        assert_eq!(subs[6].to, json!(512));
        assert_eq!((subs[7].from.clone(), subs[7].to.clone()), (json!("gauss"), json!("hw")));
        assert!(subs[7].revert_query.contains("sfilter:gauss") && subs[7].alone_query.contains("sfilter:hw"));
        assert_eq!(subs[11].to_ru, "60 Гц, 6 подшагов, 3 итер., до 4 деформ., заморозка 40 м");
        // a desktop profile at max quality: only the texture format (BC7 vs RGBA8) and physics remain
        let d = Plan::emulated(&DeviceProfile::load("desktop-mid").unwrap());
        let ids: Vec<String> = d.substitutions().into_iter().map(|s| s.id).collect();
        assert!(!ids.contains(&"resolution_scale".to_string()) && ids.contains(&"texture_format".to_string()), "{ids:?}");
        assert_eq!(d.chosen_tex, "bc7");
    }

    #[test]
    fn russian_numbers_and_plurals() {
        assert_eq!(ru(31.0, 1), "31");
        assert_eq!(ru(33.33, 1), "33,3");
        assert_eq!(ru(0.0712, 3), "0,071");
        assert_eq!((ru_things(1), ru_things(3), ru_things(6), ru_things(11), ru_things(22)), ("вещь", "вещи", "вещей", "вещей", "вещи"));
        assert_eq!(short_name(&DeviceProfile::load("iphone-11").unwrap()), "iPhone 11");
    }

    fn sample_report(frame_p95: f64, flip: Option<f64>, budget_ok: bool) -> Value {
        json!({
            "schema": SCHEMA, "source": "emulated", "measured_on": "Mac Chrome",
            "profile": { "id": "iphone-11", "short": "iPhone 11", "frame_budget_ms": 33.3, "gpu_budget_ms": 28.0 },
            "headline": { "frame_ms_p95": frame_p95, "gpu_ms_p95": 12.0 },
            "budget": { "ok": budget_ok, "failed_checks": if budget_ok { json!([]) } else { json!([{ "code": "WE-0502", "message": "p95 frame interval 41.0 ms > 35.0 ms" }]) } },
            "flip": { "mean": flip },
            "substitutions": [
                { "id": "fog", "what_ru": "объёмный туман", "from": "high", "to": "medium", "flip": { "mean": 0.031 }, "ms_saved": { "gpu_p50": 1.2 } },
                { "id": "shadow_cascades", "what_ru": "каскады теней", "from": 4, "to": 2, "flip": { "mean": 0.012 }, "ms_saved": { "gpu_p50": 2.5 } },
                { "id": "physics", "what_ru": "физика", "from": {"substeps": 12}, "to": {"substeps": 6}, "flip": null, "ms_saved": null },
            ],
        })
    }

    #[test]
    fn verdict_text() {
        let (r, e) = verdict_from(&sample_report(31.04, Some(0.0712), true)).lines();
        assert_eq!(
            r,
            "Готово для iPhone 11 (оценка: Mac Chrome без устройства): p95 31 мс (бюджет 33,3), бюджеты пройдены, заменено 3 вещи, средний FLIP 0,071; самое заметное — объёмный туман high → medium (FLIP 0,031)."
        );
        assert!(e.starts_with("Done for iPhone 11 (estimate: Mac Chrome without the device): p95 31 ms (budget 33.3), budgets pass, 3 substitutions, mean FLIP 0.071; most visible: объёмный туман"), "{e}");
        // over budget and over the FLIP threshold: not ready, names the codes
        let mut rep = sample_report(41.0, Some(0.2), false);
        rep["source"] = json!("device");
        let v = verdict_from(&rep);
        assert!(!v.ready());
        let (r, _) = v.lines();
        assert!(r.starts_with("Не готово для iPhone 11: p95 41 мс (бюджет 33,3), бюджеты не пройдены: WE-0502"), "{r}");
        assert!(r.contains("средний FLIP 0,2 > порога 0,15"), "{r}");
        // FLIP skipped: the most expensive substitution instead
        let (r, _) = verdict_from(&sample_report(30.0, None, true)).lines();
        assert!(r.contains("FLIP не считался; самое дорогое — каскады теней (экономит 2,5 мс GPU)"), "{r}");
    }

    #[test]
    fn markdown_has_table_and_verdict() {
        let mut r = sample_report(31.0, Some(0.07), true);
        r["verdict_ru"] = json!("Готово для iPhone 11: …");
        r["flip"]["poses"] = json!({ "start": 0.05, "lake": 0.09 });
        r["not_substituted"] = json!(not_substituted());
        r["runtime_ms"] = json!({ "total": 123000 });
        let md = markdown(&r);
        assert!(md.contains("**Готово для iPhone 11: …**"));
        assert!(md.contains("| объёмный туман |") && md.contains("| 0,031 |"), "{md}");
        assert!(md.contains("lake 0,09, start 0,05") && md.contains("Время отчёта: 123 с"), "{md}");
    }
}
