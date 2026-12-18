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
//! [`Character::play_once`] override all of it (sit, wave, chop), optionally on the upper body only, with a hit
//! window and [`CharacterEvent`]s for combat. [`BoneSocket`] hangs an entity on a bone; [`Prop`] is a static `.glb`.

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
    /// The action plays on the upper body only (joints from `upper_from` down the chain): the legs keep walking.
    pub upper_body: bool,
    /// First joint of the upper body for `upper_body` actions.
    pub upper_from: String,
    /// A finished `play_once` stays on its last frame (death) instead of returning to locomotion.
    pub hold: bool,
    /// Part of the action clip (normalised 0..1) during which `hitting` is true and [`CharacterEvent`]s
    /// `HitStart` / `HitEnd` are sent.
    pub hit_window: Option<(f32, f32)>,
    /// State (read): the action is inside its `hit_window`.
    pub hitting: bool,
    /// State (read): normalised time of the action clip, 0..1 (0 without an action).
    pub progress: f32,
}

/// What happened to a [`Character`]'s action clip: read with `MessageReader<CharacterEvent>`.
#[derive(bevy::ecs::message::Message, Clone, Debug, PartialEq)]
pub struct CharacterEvent {
    pub entity: Entity,
    pub clip: String,
    pub phase: ActionPhase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionPhase {
    /// The clip entered its `hit_window`: the blow lands from now...
    HitStart,
    /// ...until now.
    HitEnd,
    /// A `play_once` clip reached its end.
    Finished,
}

/// Puts an entity on a bone of a [`Character`]: spawn it as a child of the character (or name one with
/// [`BoneSocket::on`]) and it follows that joint: a sword in `hand_r`, a shield on `lowerarm_l`.
/// `offset` is the entity's transform in the bone's frame (for the Quaternius rig a bone's +Y runs along the bone).
/// A bone the model does not have is WE-0713 (the warning lists the bone names).
#[derive(Component, Clone, Debug)]
#[require(Transform, Visibility)]
pub struct BoneSocket {
    pub bone: String,
    pub offset: Transform,
    /// The character, when the entity is not its child.
    pub character: Option<Entity>,
}

impl BoneSocket {
    pub fn new(bone: &str) -> BoneSocket {
        BoneSocket { bone: bone.into(), offset: Transform::IDENTITY, character: None }
    }
    pub fn offset(mut self, offset: Transform) -> Self {
        self.offset = offset;
        self
    }
    pub fn on(mut self, character: Entity) -> Self {
        self.character = Some(character);
        self
    }
}

/// A static model from a `.glb` (a sword, a crate): `commands.spawn((Prop::new("sword.glb"), BoneSocket::new("hand_r"),
/// ChildOf(hero)))`. Build the file with `we-cluster prop in.gltf -o web/assets/sword.glb` (textures as `.wetex`).
/// Drawn as plain Bevy meshes: for small things; heavy geometry belongs in a `ClusterMesh`. Cargo feature `character`.
#[derive(Component, Clone, Debug)]
#[require(Transform, Visibility)]
pub struct Prop {
    pub model: String,
}

impl Prop {
    pub fn new(model: &str) -> Prop {
        Prop { model: model.into() }
    }
}

/// True when a blow swept from `from` to `to` (a blade's tip last frame and this frame, or hilt to tip) with
/// `radius` touches a target sphere: segment-to-point distance against the two radii.
pub fn sweep_hits(from: Vec3, to: Vec3, radius: f32, target: Vec3, target_radius: f32) -> bool {
    let d = to - from;
    let t = if d.length_squared() > 1e-12 { ((target - from).dot(d) / d.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
    (from + d * t).distance_squared(target) <= (radius + target_radius).powi(2)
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
            upper_body: false,
            upper_from: "spine_01".into(),
            hold: false,
            hit_window: None,
            hitting: false,
            progress: 0.0,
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
        self.reset_action_options();
        self
    }
    /// Plays `clip` once, then returns to locomotion (or to [`Character::then`]'s clip).
    pub fn play_once(&mut self, clip: &str) -> &mut Self {
        (self.action, self.once, self.next) = (Some(clip.into()), true, None);
        self.reset_action_options();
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
        self.reset_action_options();
        self
    }
    fn reset_action_options(&mut self) {
        (self.upper_body, self.hold, self.hit_window, self.hitting, self.progress) = (false, false, None, false, 0.0);
    }
    /// The current action moves only the upper body; the legs keep their locomotion (a slash while running).
    pub fn upper_body(&mut self) -> &mut Self {
        self.upper_body = true;
        self
    }
    /// The current `play_once` clip stays on its last frame when it ends (death).
    pub fn and_hold(&mut self) -> &mut Self {
        self.hold = true;
        self
    }
    /// The blow lands between these normalised times of the current action clip (0..1): `hitting` is true there
    /// and `CharacterEvent`s `HitStart` / `HitEnd` are sent.
    pub fn hit_window(&mut self, from: f32, to: f32) -> &mut Self {
        self.hit_window = Some((from.clamp(0.0, 1.0), to.clamp(0.0, 1.0)));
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
    fn feature_off(q: Query<&Character, Added<Character>>, props: Query<&Prop, Added<Prop>>, mut told: Local<bool>) {
        if let Some(model) = q.iter().map(|c| &c.model).chain(props.iter().map(|p| &p.model)).next()
            && !*told
        {
            *told = true;
            crate::error::report_warning(&crate::WeError::CharacterFeatureOff { model: model.clone() });
        }
    }
    app.add_message::<CharacterEvent>().add_systems(Update, feature_off);
}

#[cfg(feature = "character")]
pub(crate) use runtime::build;

#[cfg(feature = "character")]
mod runtime {
    use super::{ActionPhase, BoneSocket, Character, CharacterEvent, Prop, locomotion_mix, state_weights};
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
    /// Mask groups of the animation graph: joints from `Character::upper_from` down, and all the others.
    const UPPER: u32 = 0;
    const LOWER: u32 = 1;

    /// Which joints a graph node of a clip moves.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Part {
        Full,
        Upper,
        Lower,
    }

    struct ClipInfo {
        /// Graph nodes for [Full, Upper, Lower] (all the same node when the model has no `upper_from` joint).
        nodes: [AnimationNodeIndex; 3],
        seconds: f32,
    }

    impl ClipInfo {
        fn node(&self, part: Part) -> AnimationNodeIndex {
            self.nodes[part as usize]
        }
    }

    #[derive(Component)]
    pub(crate) struct CharacterRig {
        gltf: Handle<Gltf>,
        /// The entity with the `AnimationPlayer` (root node of the model); `None` until the file is in.
        player: Option<Entity>,
        clips: HashMap<String, ClipInfo>,
        /// Every node of the model by name (joints): bone sockets attach here.
        bones: HashMap<String, Entity>,
        /// Current mix weight per clip and body part.
        weights: HashMap<(String, Part), f32>,
        /// The model has the `upper_from` joint: upper-body actions are possible.
        split: bool,
        /// Upper and lower body are mixed separately right now.
        masked: bool,
        warned: Vec<String>,
        last_action: Option<String>,
        last_progress: f32,
        finished: bool,
        failed: bool,
    }

    #[derive(Component)]
    struct PropRig {
        gltf: Handle<Gltf>,
        done: bool,
    }

    /// A [`BoneSocket`] that has been dealt with (attached, or reported as unknown).
    #[derive(Component)]
    struct Socketed;

    pub(crate) fn build(app: &mut App) {
        app.add_message::<CharacterEvent>()
            .add_systems(Update, (load.before(crate::report::track_ready), (spawn_model, spawn_props, attach_sockets).chain().after(crate::third_person::init)).in_set(crate::WeSet::Player))
            .add_systems(Update, animate.after(crate::WeSet::Player));
    }

    #[allow(clippy::type_complexity)]
    fn load(
        mut commands: Commands,
        q: Query<(Entity, &Character), Added<Character>>,
        props: Query<(Entity, &Prop), Added<Prop>>,
        assets: Res<AssetServer>,
        mut loads: ResMut<ExtraLoads>,
    ) {
        let load = |path: &str| -> Handle<Gltf> {
            // only what a model needs from the file
            assets
                .load_builder()
                .with_settings(|s: &mut bevy::gltf::GltfLoaderSettings| {
                    s.load_cameras = false;
                    s.load_lights = false;
                })
                .load(path.to_string())
        };
        for (e, c) in &q {
            // scene-ready waits from this frame on (`spawn_model` keeps the list afterwards)
            loads.0.push(c.model.clone());
            commands.entity(e).insert(CharacterRig {
                gltf: load(&c.model),
                player: None,
                clips: default(),
                bones: default(),
                weights: default(),
                split: false,
                masked: false,
                warned: vec![],
                last_action: None,
                last_progress: 0.0,
                finished: false,
                failed: false,
            });
        }
        for (e, p) in &props {
            loads.0.push(p.model.clone());
            commands.entity(e).insert(PropRig { gltf: load(&p.model), done: false });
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

    /// Paths of the `.wetex` textures `we-cluster character|prop` wrote for a material (`extras.we_textures`).
    fn material_textures(extras: &str) -> [Option<String>; 3] {
        let v: serde_json::Value = serde_json::from_str(extras).unwrap_or_default();
        ["base", "normal", "orm"].map(|k| v["we_textures"][k].as_str().map(str::to_string))
    }

    struct Tree {
        /// The animation root (first root node that has animated descendants).
        player: Option<Entity>,
        bones: HashMap<String, Entity>,
        /// Animation target of every node under the animation root, and whether it belongs to the upper body.
        targets: Vec<(AnimationTargetId, bool)>,
    }

    /// Builds the entity tree of a model from the glTF assets under `parent`: nodes (joints, with animation targets
    /// when `animated`), one mesh entity per primitive, bound to its skin. Done here rather than through Bevy's
    /// scene spawner, which clones components by reflection and needs every type registered
    /// (`reflect_auto_register` is off in this engine for size).
    #[allow(clippy::too_many_arguments)]
    fn spawn_tree(commands: &mut Commands, a: &mut GltfAssets, server: &AssetServer, nodes: &[Handle<GltfNode>], model: &str, parent: Entity, animated: bool, upper_from: &str) -> Tree {
        // roots = nodes nobody lists as a child
        let mut children: HashSet<AssetId<GltfNode>> = default();
        for h in nodes {
            if let Some(n) = a.nodes.get(h) {
                children.extend(n.children.iter().map(|c| c.id()));
            }
        }
        let mut tree = Tree { player: None, bones: default(), targets: vec![] };
        let mut entity_of: HashMap<AssetId<GltfNode>, Entity> = default();
        let mut meshes: Vec<(Entity, Handle<GltfMesh>, Option<Handle<GltfSkin>>)> = vec![];
        // (node, parent entity, animation root entity, name path from that root, inside the upper body)
        let mut stack: Vec<(Handle<GltfNode>, Entity, Option<Entity>, Vec<Name>, bool)> =
            nodes.iter().filter(|h| !children.contains(&h.id())).map(|h| (h.clone(), parent, None, vec![], false)).collect();
        while let Some((h, parent, mut anim_root, mut path, mut upper)) = stack.pop() {
            let Some(n) = a.nodes.get(&h) else { continue };
            let name = Name::new(n.name.clone());
            let mut ec = commands.spawn((name.clone(), n.transform, Visibility::default(), ChildOf(parent)));
            let id = ec.id();
            if animated && anim_root.is_none() && n.is_animation_root && tree.player.is_none() {
                ec.insert(AnimationPlayer::default());
                anim_root = Some(id);
                tree.player = Some(id);
            }
            upper |= n.name == upper_from;
            if let Some(root) = anim_root {
                path.push(name);
                let target = AnimationTargetId::from_names(path.iter());
                ec.insert((target, AnimatedBy(root)));
                tree.targets.push((target, upper));
            }
            entity_of.insert(h.id(), id);
            tree.bones.entry(n.name.clone()).or_insert(id);
            if let Some(m) = &n.mesh {
                meshes.push((id, m.clone(), n.skin.clone()));
            }
            for child in &n.children {
                stack.push((child.clone(), id, anim_root, path.clone(), upper));
            }
        }
        let dir = std::path::Path::new(model).parent().map(|p| p.to_path_buf()).unwrap_or_default();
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
        tree
    }

    /// The loaded file of a rig: `Err(true)` = still loading, `Err(false)` = failed (reported).
    fn ready<'a>(server: &AssetServer, gltfs: &'a Assets<Gltf>, handle: &Handle<Gltf>, model: &str) -> Result<&'a Gltf, bool> {
        if let Some(LoadState::Failed(err)) = server.get_load_state(handle) {
            report_fatal(&WeError::AssetLoad { path: model.to_string(), detail: err.to_string() });
            return Err(false);
        }
        if !server.is_loaded_with_dependencies(handle) {
            return Err(true);
        }
        gltfs.get(handle).ok_or(true)
    }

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
            let gltf = match ready(&server, &a.gltfs, &rig.gltf, &c.model) {
                Ok(g) => g,
                Err(loading) => {
                    if loading {
                        loads.0.push(c.model.clone());
                    } else {
                        rig.failed = true;
                    }
                    continue;
                }
            };
            let animated = gltf.nodes.iter().any(|h| a.nodes.get(h).is_some_and(|n| n.is_animation_root));
            if gltf.named_animations.is_empty() || gltf.skins.is_empty() || !animated {
                rig.failed = true;
                report_warning(&WeError::CharacterNotRigged { model: c.model.clone(), skins: gltf.skins.len(), clips: gltf.named_animations.len() });
                continue;
            }
            let clips: Vec<(String, Handle<AnimationClip>)> = {
                let mut v: Vec<_> = gltf.named_animations.iter().map(|(k, h)| (k.to_string(), h.clone())).collect();
                v.sort_by(|x, y| x.0.cmp(&y.0));
                v
            };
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
            let nodes = gltf.nodes.clone();
            let tree = spawn_tree(&mut commands, &mut a, &server, &nodes, &c.model, model, true, &c.upper_from);
            // animation graph: every clip of the file under one blend root; with an upper-body joint also as an
            // upper-only and a lower-only node (mask = the group a node leaves alone)
            let mut graph = AnimationGraph::new();
            rig.split = tree.targets.iter().any(|t| t.1) && tree.targets.iter().any(|t| !t.1);
            for (target, upper) in &tree.targets {
                graph.add_target_to_mask_group(*target, if *upper { UPPER } else { LOWER });
            }
            for (name, h) in clips {
                let full = graph.add_clip(h.clone(), 1.0, graph.root);
                let nodes = if rig.split {
                    [full, graph.add_clip_with_mask(h.clone(), 1 << LOWER, 1.0, graph.root), graph.add_clip_with_mask(h.clone(), 1 << UPPER, 1.0, graph.root)]
                } else {
                    [full; 3]
                };
                rig.clips.insert(name, ClipInfo { nodes, seconds: a.clips.get(&h).map_or(1.0, |c| c.duration()).max(1e-3) });
            }
            if let Some(p) = tree.player {
                commands.entity(p).insert(AnimationGraphHandle(a.graphs.add(graph)));
            }
            rig.bones = tree.bones;
            rig.player = tree.player;
        }
    }

    fn spawn_props(mut commands: Commands, mut q: Query<(Entity, &Prop, &mut PropRig)>, mut a: GltfAssets, server: Res<AssetServer>, mut loads: ResMut<ExtraLoads>) {
        for (e, p, mut rig) in &mut q {
            if rig.done {
                continue;
            }
            match ready(&server, &a.gltfs, &rig.gltf, &p.model) {
                Ok(gltf) => {
                    let nodes = gltf.nodes.clone();
                    spawn_tree(&mut commands, &mut a, &server, &nodes, &p.model, e, false, "");
                    rig.done = true;
                }
                Err(true) => loads.0.push(p.model.clone()),
                Err(false) => rig.done = true,
            }
        }
    }

    /// Moves [`BoneSocket`] entities under their bone once the character's model exists.
    #[allow(clippy::type_complexity)]
    fn attach_sockets(
        mut commands: Commands,
        sockets: Query<(Entity, &BoneSocket, Option<&ChildOf>), Without<Socketed>>,
        rigs: Query<(&Character, &CharacterRig)>,
    ) {
        for (e, s, parent) in &sockets {
            let Some(owner) = s.character.or(parent.map(|p| p.parent())) else { continue };
            let Ok((c, rig)) = rigs.get(owner) else { continue };
            if rig.failed {
                commands.entity(e).insert(Socketed);
                continue;
            }
            if rig.player.is_none() {
                continue;
            }
            match rig.bones.get(&s.bone) {
                Some(bone) => {
                    commands.entity(e).insert((ChildOf(*bone), s.offset, Socketed));
                }
                None => {
                    let mut known: Vec<String> = rig.bones.keys().cloned().collect();
                    known.sort();
                    report_warning(&WeError::UnknownBone { model: c.model.clone(), bone: s.bone.clone(), known });
                    commands.entity(e).insert(Socketed);
                }
            }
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

    /// Moves the playback of `from` to `to` (same clip, another body part): weight is the caller's business.
    fn hand_over(player: &mut AnimationPlayer, from: AnimationNodeIndex, to: AnimationNodeIndex) {
        let Some((t, repeat, speed)) = player.animation(from).map(|a| (a.seek_time(), a.repeat_mode(), a.speed())) else { return };
        if !player.is_playing_animation(to) {
            player.start(to).set_repeat(repeat).set_speed(speed).seek_to(t);
        }
    }

    /// Clip -> target weight / cycle rate for this frame, then eases the player's weights toward them; action
    /// progress, hit window and end-of-clip events.
    fn animate(
        time: Res<Time>,
        cfg: Res<RunConfig>,
        mut q: Query<(Entity, &mut Character, &mut CharacterRig)>,
        mut players: Query<&mut AnimationPlayer>,
        mut events: MessageWriter<CharacterEvent>,
    ) {
        let dt = time.delta_secs();
        for (entity, mut c, mut rig) in &mut q {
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
                    for part in [Part::Full, Part::Upper, Part::Lower] {
                        player.stop(info.node(part));
                    }
                    if let Some(a) = &c.action {
                        rig.weights.retain(|k, _| &k.0 != a);
                    }
                }
                rig.last_action = c.action.clone();
                (rig.last_progress, rig.finished) = (0.0, false);
                if c.hitting || c.progress != 0.0 {
                    (c.hitting, c.progress) = (false, 0.0);
                }
            }
            // upper and lower body are mixed separately while an upper-body action plays (and until it has faded out)
            let want_masked = rig.split && c.action.is_some() && c.upper_body;
            if want_masked && !rig.masked {
                let full: Vec<(String, f32)> = rig.weights.iter().filter(|(k, _)| k.1 == Part::Full).map(|(k, w)| (k.0.clone(), *w)).collect();
                for (name, w) in full {
                    if let Some(info) = rig.clips.get(&name) {
                        hand_over(&mut player, info.node(Part::Full), info.node(Part::Upper));
                        hand_over(&mut player, info.node(Part::Full), info.node(Part::Lower));
                        player.stop(info.node(Part::Full));
                    }
                    rig.weights.remove(&(name.clone(), Part::Full));
                    rig.weights.insert((name.clone(), Part::Upper), w);
                    rig.weights.insert((name, Part::Lower), w);
                }
                rig.masked = true;
            } else if !want_masked && rig.masked {
                let same = rig.weights.iter().filter(|(k, _)| k.1 == Part::Upper).all(|(k, w)| (rig.weights.get(&(k.0.clone(), Part::Lower)).copied().unwrap_or(0.0) - w).abs() < 1e-3)
                    && rig.weights.iter().filter(|(k, _)| k.1 == Part::Lower).all(|(k, w)| (rig.weights.get(&(k.0.clone(), Part::Upper)).copied().unwrap_or(0.0) - w).abs() < 1e-3);
                if same {
                    let lower: Vec<(String, f32)> = rig.weights.iter().filter(|(k, _)| k.1 == Part::Lower).map(|(k, w)| (k.0.clone(), *w)).collect();
                    rig.weights.clear();
                    for (name, w) in lower {
                        if let Some(info) = rig.clips.get(&name) {
                            hand_over(&mut player, info.node(Part::Lower), info.node(Part::Full));
                            player.stop(info.node(Part::Lower));
                            player.stop(info.node(Part::Upper));
                        }
                        rig.weights.insert((name, Part::Full), w);
                    }
                    rig.masked = false;
                }
            }
            let action_part = if rig.masked && c.upper_body { Part::Upper } else if rig.masked { Part::Lower } else { Part::Full };

            // action progress, hit window, end of a one-shot
            if let Some(a) = c.action.clone()
                && let Some(info) = rig.clips.get(&a)
                && let Some(anim) = player.animation(info.node(action_part))
            {
                let p = (anim.seek_time() / info.seconds).clamp(0.0, 1.0);
                let done = c.once && anim.is_finished();
                let p = if done { 1.0 } else { p };
                if let Some((from, to)) = c.hit_window {
                    let inside = p >= from && p < to.max(from);
                    if inside && !c.hitting {
                        c.hitting = true;
                        events.write(CharacterEvent { entity, clip: a.clone(), phase: ActionPhase::HitStart });
                    } else if !inside && c.hitting {
                        c.hitting = false;
                        events.write(CharacterEvent { entity, clip: a.clone(), phase: ActionPhase::HitEnd });
                    } else if !inside && rig.last_progress < from && p >= to {
                        // a frame longer than the window: both at once
                        events.write(CharacterEvent { entity, clip: a.clone(), phase: ActionPhase::HitStart });
                        events.write(CharacterEvent { entity, clip: a.clone(), phase: ActionPhase::HitEnd });
                    }
                }
                rig.last_progress = p;
                if (c.progress - p).abs() > 1e-4 {
                    c.progress = p;
                }
                if done && !rig.finished {
                    rig.finished = true;
                    events.write(CharacterEvent { entity, clip: a.clone(), phase: ActionPhase::Finished });
                    if !c.hold {
                        match c.next.take() {
                            Some(n) => {
                                c.play(&n);
                            }
                            None => {
                                c.stop();
                            }
                        }
                    }
                }
            }

            let names = [c.idle.clone(), c.walk.clone(), c.run.clone(), c.jump.clone(), c.action.clone().unwrap_or_default()];
            let dur = |n: &str| rig.clips.get(n).map_or(1.0, |i| i.seconds);
            let (run_share, cycle) = locomotion_mix(c.speed, c.walk_speed, dur(&names[1]), c.run_speed, dur(&names[2]));
            // what the legs do, and what the rest of the body does
            let with_action = state_weights(&c, run_share);
            let lower = if c.action.is_some() && c.upper_body && rig.masked {
                let mut legs = (*c).clone();
                legs.action = None;
                state_weights(&legs, run_share)
            } else {
                with_action
            };
            // playback rate per slot: walk and run share one cycle time
            let rates = [1.0, dur(&names[1]) / cycle, dur(&names[2]) / cycle, 1.0, 1.0];
            // a pinned pose or a snapshot is one posed frame; an offline video plays
            let hold = c.seek.or((cfg.deterministic() && cfg.video.is_none()).then_some(POSE_SEEK_S));
            let mut want: HashMap<(&str, Part), (f32, f32)> = default();
            let parts: &[(Part, [f32; 5])] = if rig.masked { &[(Part::Upper, with_action), (Part::Lower, lower)] } else { &[(Part::Full, with_action)] };
            for (part, target) in parts {
                for k in 0..5 {
                    if target[k] > 0.0 && !names[k].is_empty() && has_clip(&rig.clips, &mut rig.warned, &model, &names[k]) {
                        want.entry((names[k].as_str(), *part)).or_insert((0.0, rates[k])).0 += target[k];
                    }
                }
            }
            let jumping = c.airborne || rig.weights.iter().any(|(k, w)| k.0 == names[3] && *w > 0.0);
            let fade = if jumping { JUMP_FADE_S } else { c.fade };
            let step = if hold.is_some() || fade <= 0.0 { 1.0 } else { dt / fade };
            // the locomotion phase (0..1) of whichever of walk/run already plays: a clip joining the mix starts there
            let phase = [&names[1], &names[2]]
                .iter()
                .filter_map(|n| rig.clips.get(n.as_str()).map(|i| (i, n)))
                .flat_map(|(i, _)| [Part::Full, Part::Lower, Part::Upper].map(|p| player.animation(i.node(p)).map(|x| x.seek_time() / i.seconds)))
                .flatten()
                .next();
            for (name, part) in want.keys() {
                rig.weights.entry((name.to_string(), *part)).or_insert(0.0);
            }
            let mut dead = vec![];
            for (key, w) in rig.weights.iter_mut() {
                let (name, part) = (key.0.as_str(), key.1);
                let Some(info) = rig.clips.get(name) else { continue };
                let node = info.node(part);
                let (tw, rate) = want.get(&(name, part)).copied().unwrap_or((0.0, 1.0));
                *w = if tw > *w { (*w + step).min(tw) } else { (*w - step).max(tw) };
                if *w <= 0.0 {
                    player.stop(node);
                    dead.push(key.clone());
                    continue;
                }
                let once = c.once && c.action.as_deref() == Some(name);
                if !player.is_playing_animation(node) {
                    let a = player.start(node);
                    a.set_repeat(if once { RepeatAnimation::Never } else { RepeatAnimation::Forever });
                    if (name == names[1] || name == names[2])
                        && let Some(p) = phase
                    {
                        a.seek_to(p.fract() * info.seconds);
                    }
                }
                if let Some(a) = player.animation_mut(node) {
                    a.set_weight(*w);
                    match hold {
                        Some(t) => {
                            // walk and run hold at the same phase of their cycle
                            let t = if name == names[2] && want.contains_key(&(names[1].as_str(), part)) { t / dur(&names[1]) * info.seconds } else { t };
                            a.set_speed(0.0).seek_to(t.rem_euclid(info.seconds));
                        }
                        None => {
                            a.set_speed(rate);
                        }
                    }
                }
            }
            for k in dead {
                rig.weights.remove(&k);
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
    fn sweep_and_action_options() {
        // a blade from hilt to tip passing 0.3 m beside a 0.4 m spider
        assert!(sweep_hits(Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 1.0, -1.0), 0.05, Vec3::new(0.3, 1.0, -0.5), 0.4));
        assert!(!sweep_hits(Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 1.0, -1.0), 0.05, Vec3::new(0.6, 1.0, -0.5), 0.4));
        // beyond the tip only the end point counts
        assert!(!sweep_hits(Vec3::ZERO, Vec3::NEG_Z, 0.05, Vec3::new(0.0, 0.0, -1.6), 0.4));
        let mut c = Character::new("hero.glb");
        c.play_once("Sword_Attack").upper_body().hit_window(0.3, 0.6);
        assert!(c.upper_body && c.hit_window == Some((0.3, 0.6)) && c.once);
        c.play_once("Death01").and_hold();
        assert!(c.hold && !c.upper_body && c.hit_window.is_none());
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
