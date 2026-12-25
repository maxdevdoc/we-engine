//! Typed facade errors. Each has a stable `WE-07xx` code (same registry as the CLI: `we errors WE-0700`,
//! docs/errors.md) and a fix hint. Runtime failures are also sent to the page report, so `we run` returns them.

use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum WeError {
    /// An asset (`.wecl`, image, …) failed to load.
    AssetLoad { path: String, detail: String },
    /// `?pose=` names a pose that is not in the [`crate::PoseCatalog`].
    UnknownPose { pose: String, known: Vec<String> },
    /// `?profile=` / [`crate::Profile::Custom`] is not a built-in profile or readable `.ron`.
    UnknownProfile { id: String, detail: String },
    /// A streaming page or full-resolution texture failed to load: that asset stays at its coarser level.
    StreamLoad { path: String },
    /// Assets still loading after the timeout: nothing measured.
    SceneTimeout { seconds: f32, pending: Vec<String> },
    /// The snapshot frame could not be read back or encoded.
    Snapshot { detail: String },
    /// [`crate::WePlugins::tune_quality`] left the device profile invalid.
    BadQualityTuning { profile: String, detail: String },
    /// Warning: more visible [`crate::Fire`]s than the effects budget draws; the far ones have a light but no flames.
    FireBudget { fires: u32, drawn: u32, quality: String },
    /// Warning: a [`crate::SoundFile`] did not load or decode: it stays silent.
    SoundLoad { path: String, detail: String },
    /// Warning: a saved game does not read as the type asked for.
    SaveUnreadable { slot: String, detail: String },
    /// A save was not written; the previous one is still there.
    SaveFailed { slot: String, detail: String },
    /// Warning: a pose put the camera inside a [`crate::Collider`] footprint; the camera was moved out.
    PoseInCollider { pose: String, moved_m: f32, at: [f32; 2] },
    /// Warning: a [`crate::Character`] was asked for a clip its `.glb` does not have.
    UnknownClip { model: String, clip: String, known: Vec<String> },
    /// Warning: a [`crate::Character`] model has no skin or no animation: nothing is drawn.
    CharacterNotRigged { model: String, skins: usize, clips: usize },
    /// Warning: a [`crate::Character`] was spawned but `we` was built without its `character` feature.
    CharacterFeatureOff { model: String },
    /// Warning: a [`crate::BoneSocket`] names a bone the character's model does not have.
    UnknownBone { model: String, bone: String, known: Vec<String> },
}

impl WeError {
    pub fn code(&self) -> &'static str {
        match self {
            WeError::AssetLoad { .. } => "WE-0700",
            WeError::StreamLoad { .. } => "WE-0516",
            WeError::UnknownPose { .. } => "WE-0701",
            WeError::UnknownProfile { .. } => "WE-0702",
            WeError::SceneTimeout { .. } => "WE-0703",
            WeError::Snapshot { .. } => "WE-0704",
            WeError::PoseInCollider { .. } => "WE-0706",
            WeError::BadQualityTuning { .. } => "WE-0708",
            WeError::FireBudget { .. } => "WE-0709",
            WeError::UnknownClip { .. } => "WE-0710",
            WeError::CharacterNotRigged { .. } => "WE-0711",
            WeError::CharacterFeatureOff { .. } => "WE-0712",
            WeError::UnknownBone { .. } => "WE-0713",
            WeError::SoundLoad { .. } => "WE-0714",
            WeError::SaveUnreadable { .. } => "WE-0715",
            WeError::SaveFailed { .. } => "WE-0716",
        }
    }

    pub fn hint(&self) -> &'static str {
        match self {
            WeError::AssetLoad { .. } => "The file is missing from web/assets/ (dist/assets/ after `we build web`) or is corrupt. Generate assets first (`sh tools/gen-assets.sh` in a `we new` project), then rebuild; paths are relative to web/assets/.",
            WeError::StreamLoad { .. } => HINT_0516,
            WeError::UnknownPose { .. } => "Add the pose to PoseCatalog (`.pose(name, eye, target)` / `.ground_pose(..)`) or pass one of `known`; keep `[package.metadata.we] poses` in Cargo.toml in sync for `we snapshot`.",
            WeError::UnknownProfile { .. } => "Use a built-in id: iphone-15, iphone-11, iphone-16e, mac-m1, desktop-mid, android-mid.",
            WeError::SceneTimeout { .. } => "Assets did not finish loading: check the network tab / `we report --raw` for 404s, asset sizes (`we budget`), and that the asset server path matches web/assets.",
            WeError::Snapshot { .. } => "Screenshot readback failed; retry with a smaller ?w=&h=, check `we run` errors for GPU validation (WE-0006).",
            WeError::PoseInCollider { .. } => HINT_0706,
            WeError::BadQualityTuning { .. } => HINT_0708,
            WeError::FireBudget { .. } => HINT_0709,
            WeError::UnknownClip { .. } => HINT_0710,
            WeError::CharacterNotRigged { .. } => HINT_0711,
            WeError::CharacterFeatureOff { .. } => HINT_0712,
            WeError::UnknownBone { .. } => HINT_0713,
            WeError::SoundLoad { .. } => HINT_0714,
            WeError::SaveUnreadable { .. } => HINT_0715,
            WeError::SaveFailed { .. } => HINT_0716,
        }
    }
}

impl fmt::Display for WeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WeError::AssetLoad { path, detail } => write!(f, "{} asset '{path}' failed to load: {detail}", self.code()),
            WeError::StreamLoad { path } => write!(f, "{} streaming load failed: {path}", self.code()),
            WeError::UnknownPose { pose, known } => write!(f, "{} unknown pose '{pose}'; known: {}", self.code(), known.join(", ")),
            WeError::UnknownProfile { id, detail } => write!(f, "{} unknown profile '{id}': {detail}", self.code()),
            WeError::SceneTimeout { seconds, pending } => write!(f, "{} scene not ready after {seconds:.0} s; pending: {}", self.code(), pending.join(", ")),
            WeError::Snapshot { detail } => write!(f, "{} snapshot failed: {detail}", self.code()),
            WeError::BadQualityTuning { profile, detail } => write!(f, "{} tune_quality left profile '{profile}' invalid (the stock profile is used): {detail}", self.code()),
            WeError::FireBudget { fires, drawn, quality } => write!(f, "{} {fires} fires, {drawn} drawn with flames at effects quality '{quality}'", self.code()),
            WeError::UnknownClip { model, clip, known } => write!(f, "{} character '{model}' has no clip '{clip}'; known: {}", self.code(), known.join(", ")),
            WeError::CharacterNotRigged { model, skins, clips } => {
                write!(f, "{} character '{model}' cannot be animated: {skins} skin(s), {clips} clip(s) under an animated root; nothing is drawn", self.code())
            }
            WeError::UnknownBone { model, bone, known } => write!(f, "{} character '{model}' has no bone '{bone}' for a BoneSocket (the entity stays where it was); known: {}", self.code(), known.join(", ")),
            WeError::CharacterFeatureOff { model } => write!(f, "{} Character '{model}' spawned, but `we` was built without the `character` feature: nothing is drawn", self.code()),
            WeError::SoundLoad { path, detail } => write!(f, "{} sound '{path}' does not play: {detail}", self.code()),
            WeError::SaveUnreadable { slot, detail } => write!(f, "{} save '{slot}' does not read: {detail}", self.code()),
            WeError::SaveFailed { slot, detail } => write!(f, "{} save '{slot}' not written: {detail}", self.code()),
            WeError::PoseInCollider { pose, moved_m, at } => write!(
                f,
                "{} pose '{pose}': the eye was inside a Collider footprint; moved {moved_m:.2} m out to ({:.1}, {:.1})",
                self.code(),
                at[0],
                at[1]
            ),
        }
    }
}

impl std::error::Error for WeError {}

pub(crate) const HINT_0516: &str = "A page (`<mesh>.L<n>.weclp`) or full texture (`<tex>.full.wetex` and its KTX2) that `we build` wrote next to the asset is missing from dist or corrupt: rebuild with `we build web` (dist must come from one build), check the server serves every file in dist/assets; the asset keeps drawing at its coarser level. `we build web --no-stream` ships whole files instead.";
pub(crate) const HINT_0706: &str = "Move the pose (or the tree/rock/wall) so the eye stands clear of every Collider: the tour and snapshots now shift the eye out by itself, but the view is not the one you wrote. Poses more than 3 m above the ground are not checked (colliders are vertical extrusions).";
pub(crate) const HINT_0709: &str = "Only the fires nearest the camera get flames, embers and smoke: 8 at effects quality high, 4 at medium, 2 at low (governor knob `effects`, `we run` -> `scene.weather {fires, fires_drawn, quality}`); the others keep their light. Spawn fewer `Fire`s at once (despawn or hide the far ones with `Visibility::Hidden`), or start the device higher with `tune_quality(|p, _| { p.start_effects(FogQuality::High); })` if its GPU budget allows.";
pub(crate) const HINT_0710: &str = "Use one of `known` (the animation names in the .glb), or add the clip when building the model: `we-cluster character body.gltf --clips library.glb --keep Idle_Loop,Walk_Loop,<clip> -o web/assets/hero.glb`. The character keeps its other clips; a missing locomotion clip leaves it in the rest pose for that state.";
pub(crate) const HINT_0711: &str = "`Character` needs a .glb with a skin and at least one animation whose joints sit under one root node. Build it with `we-cluster character <skinned body.gltf> --clips <animation library.glb> --keep Idle_Loop,Walk_Loop,Jog_Fwd_Loop,Jump_Loop -o web/assets/hero.glb` (a mesh without a skin or a library without the body's joint names fails there with \"skeleton mismatch\").";
pub(crate) const HINT_0713: &str = "Use one of `known` (the node names of the character's .glb: for the Quaternius rig `hand_r`, `hand_l`, `lowerarm_l`, `Head`, `spine_03`, ...). `BoneSocket::new(bone).offset(Transform)` places the entity in that bone's frame; the entity must be a child of the `Character` entity or name it with `.on(character)`.";
pub(crate) const HINT_0714: &str = "The file must be in web/assets/ (paths are relative to it, case matters) and in a format the browser decodes: mp3, m4a (aac) and wav play everywhere; ogg and opus do not play in every Safari. Convert: `ffmpeg -i in.ogg -b:a 128k out.mp3`. The game goes on without that sound.";
pub(crate) const HINT_0715: &str = "The type changed since the save was written, or the data is damaged. Give new fields `#[serde(default)]` and do not rename or retype old ones (`#[serde(alias = \"old_name\")]`); for a new layout use a new slot name. `Saves::read` returned None and left the slot as it is; the next `write` replaces it.";
pub(crate) const HINT_0716: &str = "`detail` says why: QuotaExceededError = the site's storage is full (about 5 MB for all saves: save state, not meshes or images), SecurityError = the player switched site data off or uses a private window; slot names are letters, digits, - and _. The previous save is still there. Tell the player.";
pub(crate) const HINT_0712: &str = "Turn the feature on in the game's Cargo.toml: `we = { path = \"..\", features = [\"character\"] }` (Bevy's glTF loader and animation graph: +0.32 MB brotli of wasm, docs/decisions/0033-character.md). Without it `ThirdPerson` still works and shows a capsule.";
pub(crate) const HINT_0708: &str = "Edit the profile with its helpers (`keep_last`, `min_fog`, `drop_knob`, `start_at`): they keep every rung degrading its knob. A hand-written `p.ladder` must lower one knob per rung, each rung below the previous value of that knob and inside `p.knobs` ranges; `detail` names the first bad rung.";

/// Sends a non-fatal warning to the page report (`we run` lists it in `errors[]` with its code; the run goes on).
pub(crate) fn report_warning(e: &WeError) {
    bevy::log::warn!("{e} — hint: {}", e.hint());
    crate::web::stage("warning", &serde_json::json!({ "code": e.code(), "error": format!("{e} | hint: {}", e.hint()) }).to_string());
}

/// Sends the error to the page report as a fatal error (ends `we run` with this code) and logs it.
pub(crate) fn report_fatal(e: &WeError) {
    bevy::log::error!("{e} — hint: {}", e.hint());
    crate::web::fatal(e.code(), &format!("{e} | hint: {}", e.hint()));
}
