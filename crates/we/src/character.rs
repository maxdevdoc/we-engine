//! Animated, skinned characters: [`Character`] loads a `.glb` made by `we-cluster character` (one skeleton, the
//! clips the game asked for, textures as `.wetex`) and plays its clips by name with crossfades.
//!
//! The component always compiles; the runtime behind it (Bevy's glTF loader and animation graph) is the cargo
//! feature `character` of `we` (docs/decisions/0033-character.md: what it costs in the wasm). Without the feature
//! a `Character` reports WE-0712 and draws nothing.
//!
//! Locomotion is a blend, not a switch: idle below `walk_from`, then the walk and run clips mixed so that the
//! stride matches the ground speed (`walk_speed` / `run_speed` are the speeds the two clips were authored for),
//! both stretched to one cycle time so the feet stay in phase. `airborne` plays the jump clip; [`Character::play`] /
//! [`Character::play_once`] override all of it (sit, wave, chop).

use bevy::prelude::*;

/// An animated character: `commands.spawn((Character::new("hero.glb"), Transform::from_xyz(2.0, 0.0, 3.0)))`.
/// The entity's `Transform` is the feet; the model looks along the entity's -Z. On a [`crate::Walker`] with
/// [`crate::ThirdPerson`] it is the player's body and `speed` / `airborne` are set for you; for other
/// characters set them yourself (or [`Character::play`] a clip).
///
/// Clip names are the animation names in the `.glb`; the defaults are the Quaternius Universal Animation Library
/// names. A name the file does not have is WE-0710 (the warning lists the names it has).
#[derive(Component, Clone, Debug)]
#[require(Transform, Visibility)]
pub struct Character {
    /// `.glb` path under the asset folder.
    pub model: String,
    /// Locomotion clips (looping).
    pub idle: String,
    pub walk: String,
    pub run: String,
    /// Played while `airborne` (looping).
    pub jump: String,
    /// Ground speed the walk / run clip was animated for, m/s (stride length / cycle time).
    pub walk_speed: f32,
    pub run_speed: f32,
    /// Below this speed the character idles, m/s.
    pub walk_from: f32,
    /// Crossfade time, s.
    pub fade: f32,
    /// Uniform scale of the model.
    pub scale: f32,
    /// State: ground speed, m/s (drives idle / walk / run).
    pub speed: f32,
    /// State: in the air (jump clip).
    pub airborne: bool,
    /// Hold every playing clip at this time (s) instead of advancing: a posed frame. Pinned poses and snapshots
    /// (deterministic runs) hold at 0.4 s when this is `None`.
    pub seek: Option<f32>,
    /// The clip [`Character::play`] / [`Character::play_once`] asked for (`None` = locomotion).
    pub action: Option<String>,
    /// `action` plays once (then `next`, else back to locomotion).
    pub once: bool,
    /// Looping clip that follows a `play_once`.
    pub next: Option<String>,
}

impl Character {
    pub fn new(model: &str) -> Character {
        Character {
            model: model.into(),
            idle: "Idle_Loop".into(),
            walk: "Walk_Loop".into(),
            run: "Jog_Fwd_Loop".into(),
            jump: "Jump_Loop".into(),
            walk_speed: 0.98,
            run_speed: 5.36,
            walk_from: 0.15,
            fade: 0.25,
            scale: 1.0,
            speed: 0.0,
            airborne: false,
            seek: None,
            action: None,
            once: false,
            next: None,
        }
    }
    /// Clip names for idle, walk, run and jump.
    pub fn clips(mut self, idle: &str, walk: &str, run: &str, jump: &str) -> Self {
        (self.idle, self.walk, self.run, self.jump) = (idle.into(), walk.into(), run.into(), jump.into());
        self
    }
    /// Ground speeds (m/s) the walk and run clips were animated for: the playback rate and the walk/run mix follow
    /// the real speed from these, so feet do not slide.
    pub fn speeds(mut self, walk: f32, run: f32) -> Self {
        (self.walk_speed, self.run_speed) = (walk.max(0.01), run.max(0.02));
        self
    }
    pub fn scaled(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }
    /// Loops `clip` instead of locomotion until [`Character::stop`].
    pub fn play(&mut self, clip: &str) -> &mut Self {
        (self.action, self.once, self.next) = (Some(clip.into()), false, None);
        self
    }
    /// Plays `clip` once, then returns to locomotion (or to [`Character::then`]'s clip).
    pub fn play_once(&mut self, clip: &str) -> &mut Self {
        (self.action, self.once, self.next) = (Some(clip.into()), true, None);
        self
    }
    /// After the current `play_once` clip, loop `clip` (sit down, then stay seated).
    pub fn then(&mut self, clip: &str) -> &mut Self {
        self.next = Some(clip.into());
        self
    }
    /// Back to locomotion.
    pub fn stop(&mut self) -> &mut Self {
        (self.action, self.once, self.next) = (None, false, None);
        self
    }
}

/// Walk/run mix for a ground speed: `(run share 0..1, cycle seconds)`. Both clips are played stretched to the
/// same cycle time `T = lerp(walk_s, run_s, a)` and the blended stride is `lerp(walk stride, run stride, a)`, so
/// `speed = stride / T` gives `a`. Outside the two authored speeds the nearer clip is sped up or slowed down.
pub fn locomotion_mix(speed: f32, walk_speed: f32, walk_s: f32, run_speed: f32, run_s: f32) -> (f32, f32) {
    let (lw, lr) = (walk_speed * walk_s, run_speed * run_s);
    if speed <= walk_speed {
        return (0.0, (lw / speed.max(1e-3)).min(walk_s * 2.5));
    }
    if speed >= run_speed {
        return (1.0, (lr / speed).max(run_s / 1.6));
    }
    let den = (lr - lw) - speed * (run_s - walk_s);
    let a = if den.abs() < 1e-6 { 0.5 } else { ((speed * walk_s - lw) / den).clamp(0.0, 1.0) };
    (a, walk_s + (run_s - walk_s) * a)
}

/// Target weights for `(idle, walk, run, jump, action)`.
pub fn state_weights(c: &Character, run_share: f32) -> [f32; 5] {
    if c.action.is_some() {
        [0.0, 0.0, 0.0, 0.0, 1.0]
    } else if c.airborne {
        [0.0, 0.0, 0.0, 1.0, 0.0]
    } else if c.speed < c.walk_from {
        [1.0, 0.0, 0.0, 0.0, 0.0]
    } else {
        [0.0, 1.0 - run_share, run_share, 0.0, 0.0]
    }
}

#[cfg(not(feature = "character"))]
pub(crate) fn build(app: &mut App) {
    fn feature_off(q: Query<&Character, Added<Character>>, mut told: Local<bool>) {
        if let Some(c) = q.iter().next()
            && !*told
        {
            *told = true;
            crate::error::report_warning(&crate::WeError::CharacterFeatureOff { model: c.model.clone() });
        }
    }
    app.add_systems(Update, feature_off);
}

#[cfg(feature = "character")]
pub(crate) use runtime::build;

#[cfg(feature = "character")]
mod runtime {
    use super::{Character, locomotion_mix, state_weights};
    use crate::config::RunConfig;
    use crate::error::{WeError, report_fatal, report_warning};
    use crate::report::ExtraLoads;
    use crate::third_person::ThirdPersonRig;
    use bevy::animation::{AnimatedBy, AnimationTargetId, RepeatAnimation};
    use bevy::asset::LoadState;
    use bevy::camera::visibility::DynamicSkinnedMeshBounds;
    use bevy::ecs::system::SystemParam;
    use bevy::gltf::{Gltf, GltfMaterial, GltfMesh, GltfNode, GltfSkin};
    use bevy::mesh::skinning::SkinnedMesh;
    use bevy::platform::collections::{HashMap, HashSet};
    use bevy::prelude::*;

    /// Snapshot / pinned-pose hold time when `Character::seek` is `None`, s.
    const POSE_SEEK_S: f32 = 0.4;
    /// Fade into and out of the jump clip, s (a jump is over in under a second).
    const JUMP_FADE_S: f32 = 0.12;

    struct ClipInfo {
        node: AnimationNodeIndex,
        seconds: f32,
    }

    #[derive(Component)]
    pub(crate) struct CharacterRig {
        gltf: Handle<Gltf>,
        /// The entity with the `AnimationPlayer` (root node of the model); `None` until the file is in.
        player: Option<Entity>,
        clips: HashMap<String, ClipInfo>,
        /// Current mix weight per clip name.
        weights: HashMap<String, f32>,
        warned: Vec<String>,
        last_action: Option<String>,
        failed: bool,
    }

    pub(crate) fn build(app: &mut App) {
        app.add_systems(Update, (load.before(crate::report::track_ready), spawn_model.after(crate::third_person::init)).in_set(crate::WeSet::Player))
            .add_systems(Update, animate.after(crate::WeSet::Player));
    }

    fn load(mut commands: Commands, q: Query<(Entity, &Character), Added<Character>>, assets: Res<AssetServer>, mut loads: ResMut<ExtraLoads>) {
        for (e, c) in &q {
            // scene-ready waits from this frame on (`spawn_model` keeps the list afterwards)
            loads.0.push(c.model.clone());
            // only what a character needs from the file
            let gltf = assets
                .load_builder()
                .with_settings(|s: &mut bevy::gltf::GltfLoaderSettings| {
                    s.load_cameras = false;
                    s.load_lights = false;
                })
                .load(c.model.clone());
            commands.entity(e).insert(CharacterRig { gltf, player: None, clips: default(), weights: default(), warned: vec![], last_action: None, failed: false });
        }
    }

    #[derive(SystemParam)]
    struct GltfAssets<'w> {
        gltfs: Res<'w, Assets<Gltf>>,
        nodes: Res<'w, Assets<GltfNode>>,
        skins: Res<'w, Assets<GltfSkin>>,
        meshes: Res<'w, Assets<GltfMesh>>,
        gltf_materials: Res<'w, Assets<GltfMaterial>>,
        clips: Res<'w, Assets<AnimationClip>>,
        materials: ResMut<'w, Assets<StandardMaterial>>,
        graphs: ResMut<'w, Assets<AnimationGraph>>,
    }

    /// Paths of the `.wetex` textures `we-cluster character` wrote for a material (`extras.we_textures`).
    fn material_textures(extras: &str) -> [Option<String>; 3] {
        let v: serde_json::Value = serde_json::from_str(extras).unwrap_or_default();
        ["base", "normal", "orm"].map(|k| v["we_textures"][k].as_str().map(str::to_string))
    }

    /// Builds the entity tree of the model from the glTF assets: joints with animation targets, one mesh entity
    /// per primitive bound to the skin. Done here rather than through Bevy's scene spawner, which clones components
    /// by reflection and needs every type registered (`reflect_auto_register` is off in this engine for size).
    #[allow(clippy::too_many_arguments)]
    fn spawn_model(
        mut commands: Commands,
        mut q: Query<(Entity, &Character, &mut CharacterRig, Option<&ThirdPersonRig>)>,
        mut a: GltfAssets,
        server: Res<AssetServer>,
        mut loads: ResMut<ExtraLoads>,
    ) {
        loads.0.clear();
        for (e, c, mut rig, third) in &mut q {
            if rig.player.is_some() || rig.failed {
                continue;
            }
            if let Some(LoadState::Failed(err)) = server.get_load_state(&rig.gltf) {
                rig.failed = true;
                report_fatal(&WeError::AssetLoad { path: c.model.clone(), detail: err.to_string() });
                continue;
            }
            if !server.is_loaded_with_dependencies(&rig.gltf) {
                loads.0.push(c.model.clone());
                continue;
            }
            let Some(gltf) = a.gltfs.get(&rig.gltf) else {
                loads.0.push(c.model.clone());
                continue;
            };
            // roots = nodes nobody lists as a child; the animated one carries the player
            let mut children: HashSet<AssetId<GltfNode>> = default();
            for h in &gltf.nodes {
                if let Some(n) = a.nodes.get(h) {
                    children.extend(n.children.iter().map(|c| c.id()));
                }
            }
            let roots: Vec<&Handle<GltfNode>> = gltf.nodes.iter().filter(|h| !children.contains(&h.id())).collect();
            let animated = roots.iter().any(|h| a.nodes.get(*h).is_some_and(|n| n.is_animation_root));
            if gltf.named_animations.is_empty() || gltf.skins.is_empty() || !animated {
                rig.failed = true;
                report_warning(&WeError::CharacterNotRigged { model: c.model.clone(), skins: gltf.skins.len(), clips: gltf.named_animations.len() });
                continue;
            }
            // the model root: under the third-person body pivot when there is one; glTF looks along +Z, entities along -Z
            let parent = third.map_or(e, |t| t.body);
            let model = commands
                .spawn((
                    Name::new("character"),
                    Transform::from_rotation(Quat::from_rotation_y(std::f32::consts::PI)).with_scale(Vec3::splat(c.scale)),
                    Visibility::default(),
                    ChildOf(parent),
                ))
                .id();
            // animation graph: every clip of the file under one blend root
            let mut graph = AnimationGraph::new();
            let mut names: Vec<&Box<str>> = gltf.named_animations.keys().collect();
            names.sort();
            for name in names {
                let h = &gltf.named_animations[name];
                let node = graph.add_clip(h.clone(), 1.0, graph.root);
                rig.clips.insert(name.to_string(), ClipInfo { node, seconds: a.clips.get(h).map_or(1.0, |c| c.duration()).max(1e-3) });
            }
            let graph = a.graphs.add(graph);
            let mut entity_of: HashMap<AssetId<GltfNode>, Entity> = default();
            let mut meshes: Vec<(Entity, Handle<GltfMesh>, Option<Handle<GltfSkin>>)> = vec![];
            let mut player = None;
            // (node, parent entity, animation root entity, name path from that root)
            let mut stack: Vec<(Handle<GltfNode>, Entity, Option<Entity>, Vec<Name>)> = roots.into_iter().map(|h| (h.clone(), model, None, vec![])).collect();
            while let Some((h, parent, mut anim_root, mut path)) = stack.pop() {
                let Some(n) = a.nodes.get(&h) else { continue };
                let name = Name::new(n.name.clone());
                let mut ec = commands.spawn((name.clone(), n.transform, Visibility::default(), ChildOf(parent)));
                let id = ec.id();
                if anim_root.is_none() && n.is_animation_root && player.is_none() {
                    ec.insert((AnimationPlayer::default(), AnimationGraphHandle(graph.clone())));
                    anim_root = Some(id);
                    player = Some(id);
                }
                if let Some(root) = anim_root {
                    path.push(name);
                    ec.insert((AnimationTargetId::from_names(path.iter()), AnimatedBy(root)));
                }
                entity_of.insert(h.id(), id);
                if let Some(m) = &n.mesh {
                    meshes.push((id, m.clone(), n.skin.clone()));
                }
                for child in &n.children {
                    stack.push((child.clone(), id, anim_root, path.clone()));
                }
            }
            let dir = std::path::Path::new(&c.model).parent().map(|p| p.to_path_buf()).unwrap_or_default();
            let mut made: HashMap<AssetId<GltfMaterial>, Handle<StandardMaterial>> = default();
            for (node, mesh, skin) in meshes {
                let Some(mesh) = a.meshes.get(&mesh) else { continue };
                let skin = skin.as_ref().and_then(|s| a.skins.get(s));
                for prim in &mesh.primitives {
                    let material = match &prim.material {
                        Some(h) => made
                            .entry(h.id())
                            .or_insert_with(|| {
                                let mut m = a.gltf_materials.get(h).map(bevy::pbr::gltf::standard_material_from_gltf_material).unwrap_or_default();
                                if let Some(x) = &prim.material_extras {
                                    let [base, normal, orm] = material_textures(&x.value).map(|p| p.map(|p| server.load::<Image>(dir.join(p).to_string_lossy().into_owned())));
                                    m.base_color_texture = base.or(m.base_color_texture);
                                    m.normal_map_texture = normal.or(m.normal_map_texture);
                                    if let Some(orm) = orm {
                                        m.metallic_roughness_texture = Some(orm.clone());
                                        m.occlusion_texture = Some(orm);
                                    }
                                }
                                a.materials.add(m)
                            })
                            .clone(),
                        None => a.materials.add(StandardMaterial::default()),
                    };
                    let mut ec = commands.spawn((Mesh3d(prim.mesh.clone()), MeshMaterial3d(material), Transform::default(), we_probes::ProbeIgnore, ChildOf(node)));
                    if let Some(skin) = skin {
                        let joints: Vec<Entity> = skin.joints.iter().filter_map(|j| entity_of.get(&j.id()).copied()).collect();
                        if joints.len() == skin.joints.len() {
                            ec.insert((SkinnedMesh { inverse_bindposes: skin.inverse_bind_matrices.clone(), joints }, DynamicSkinnedMeshBounds));
                        }
                    }
                }
            }
            rig.player = player;
        }
    }

    /// Is `name` a clip of the file? A name the game asked for that the file lacks is reported once (WE-0710).
    fn has_clip(clips: &HashMap<String, ClipInfo>, warned: &mut Vec<String>, model: &str, name: &str) -> bool {
        if clips.contains_key(name) {
            return true;
        }
        if !warned.iter().any(|w| w == name) {
            warned.push(name.to_string());
            let mut known: Vec<String> = clips.keys().cloned().collect();
            known.sort();
            report_warning(&WeError::UnknownClip { model: model.to_string(), clip: name.to_string(), known });
        }
        false
    }

    /// Clip -> target weight / cycle rate for this frame, then eases the player's weights toward them.
    fn animate(
        time: Res<Time>,
        cfg: Res<RunConfig>,
        mut q: Query<(&mut Character, &mut CharacterRig)>,
        mut players: Query<&mut AnimationPlayer>,
    ) {
        let dt = time.delta_secs();
        for (mut c, mut rig) in &mut q {
            let Some(mut player) = rig.player.and_then(|p| players.get_mut(p).ok()) else { continue };
            let rig = &mut *rig;
            let model = c.model.clone();
            if let Some(a) = c.action.clone()
                && !has_clip(&rig.clips, &mut rig.warned, &model, &a)
            {
                c.stop();
            }
            // a new action restarts its clip even if that clip is still fading out from last time
            if rig.last_action != c.action {
                if let Some(info) = c.action.as_ref().and_then(|a| rig.clips.get(a)) {
                    player.stop(info.node);
                }
                rig.last_action = c.action.clone();
            }
            // a finished one-shot hands over
            if c.once
                && let Some(a) = &c.action
                && let Some(info) = rig.clips.get(a)
                && player.animation(info.node).is_some_and(|x| x.is_finished())
                && rig.weights.get(a).copied().unwrap_or(0.0) > 0.99
            {
                match c.next.take() {
                    Some(n) => {
                        c.play(&n);
                    }
                    None => {
                        c.stop();
                    }
                }
            }
            let names = [c.idle.clone(), c.walk.clone(), c.run.clone(), c.jump.clone(), c.action.clone().unwrap_or_default()];
            let dur = |n: &str| rig.clips.get(n).map_or(1.0, |i| i.seconds);
            let (run_share, cycle) = locomotion_mix(c.speed, c.walk_speed, dur(&names[1]), c.run_speed, dur(&names[2]));
            let target = state_weights(&c, run_share);
            // playback rate per slot: walk and run share one cycle time
            let rates = [1.0, dur(&names[1]) / cycle, dur(&names[2]) / cycle, 1.0, 1.0];
            // a pinned pose or a snapshot is one posed frame; an offline video plays
            let hold = c.seek.or((cfg.deterministic() && cfg.video.is_none()).then_some(POSE_SEEK_S));
            let mut want: HashMap<&str, (f32, f32)> = default();
            for k in 0..5 {
                if target[k] > 0.0 && !names[k].is_empty() && has_clip(&rig.clips, &mut rig.warned, &model, &names[k]) {
                    let w = want.entry(names[k].as_str()).or_insert((0.0, rates[k]));
                    w.0 += target[k];
                }
            }
            let fade = if c.airborne || rig.weights.get(&names[3]).copied().unwrap_or(0.0) > 0.0 { JUMP_FADE_S } else { c.fade };
            let step = if hold.is_some() || fade <= 0.0 { 1.0 } else { dt / fade };
            // the locomotion phase (0..1) of whichever of walk/run already plays: a clip joining the mix starts there
            let phase = [&names[1], &names[2]]
                .iter()
                .filter_map(|n| rig.clips.get(n.as_str()).and_then(|i| player.animation(i.node).map(|x| x.seek_time() / i.seconds)))
                .next();
            for (name, info) in &rig.clips {
                let (tw, rate) = want.get(name.as_str()).copied().unwrap_or((0.0, 1.0));
                let w = rig.weights.entry(name.clone()).or_insert(0.0);
                if tw == 0.0 && *w == 0.0 {
                    continue;
                }
                *w = if tw > *w { (*w + step).min(tw) } else { (*w - step).max(tw) };
                if *w <= 0.0 {
                    player.stop(info.node);
                    continue;
                }
                let once = c.once && c.action.as_deref() == Some(name.as_str());
                if !player.is_playing_animation(info.node) {
                    let a = player.start(info.node);
                    a.set_repeat(if once { RepeatAnimation::Never } else { RepeatAnimation::Forever });
                    if (name == &names[1] || name == &names[2])
                        && let Some(p) = phase
                    {
                        a.seek_to(p.fract() * info.seconds);
                    }
                }
                if let Some(a) = player.animation_mut(info.node) {
                    a.set_weight(*w);
                    match hold {
                        Some(t) => {
                            // walk and run hold at the same phase of their cycle
                            let t = if name == &names[2] && want.contains_key(names[1].as_str()) { t / dur(&names[1]) * info.seconds } else { t };
                            a.set_speed(0.0).seek_to(t.rem_euclid(info.seconds));
                        }
                        None => {
                            a.set_speed(rate);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locomotion_mix_matches_stride_to_speed() {
        // Quaternius UAL: walk 1.3 m per 1.333 s loop, jog 5.0 m per 0.933 s loop
        let (vw, tw, vr, tr) = (1.3 / 1.3333, 1.3333, 5.0 / 0.9333, 0.9333);
        for v in [1.2f32, 2.2, 3.5, 5.0] {
            let (a, t) = locomotion_mix(v, vw, tw, vr, tr);
            let stride = vw * tw * (1.0 - a) + vr * tr * a;
            assert!((stride / t - v).abs() < 1e-3, "speed {v}: share {a}, cycle {t} -> {}", stride / t);
            assert!((0.0..=1.0).contains(&a));
        }
        // the walker's default walk speed is mostly the walk clip, its run speed mostly the jog
        assert!(locomotion_mix(2.2, vw, tw, vr, tr).0 < 0.5);
        assert!(locomotion_mix(5.0, vw, tw, vr, tr).0 > 0.9);
        // slower than the walk clip: the walk clip alone, slowed (cycle longer than authored, capped)
        let (a, t) = locomotion_mix(0.5, vw, tw, vr, tr);
        assert!(a == 0.0 && t > tw && t <= tw * 2.5 + 1e-4);
        // faster than the run clip: the run clip alone, sped up (capped at 1.6x)
        let (a, t) = locomotion_mix(12.0, vw, tw, vr, tr);
        assert!(a == 1.0 && (t - tr / 1.6).abs() < 1e-4);
    }

    #[test]
    fn states_pick_clips() {
        let mut c = Character::new("hero.glb");
        assert_eq!(state_weights(&c, 0.3), [1.0, 0.0, 0.0, 0.0, 0.0]);
        c.speed = 2.0;
        assert_eq!(state_weights(&c, 0.25), [0.0, 0.75, 0.25, 0.0, 0.0]);
        c.airborne = true;
        assert_eq!(state_weights(&c, 0.25), [0.0, 0.0, 0.0, 1.0, 0.0]);
        c.play_once("Sitting_Enter").then("Sitting_Idle_Loop");
        assert_eq!(state_weights(&c, 0.25), [0.0, 0.0, 0.0, 0.0, 1.0]);
        assert!(c.once && c.next.as_deref() == Some("Sitting_Idle_Loop"));
        c.stop();
        assert!(c.action.is_none() && !c.once);
    }
}
