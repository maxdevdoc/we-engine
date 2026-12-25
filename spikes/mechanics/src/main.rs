//! Week 18 test stand (not a game) for the mechanics of decisions 0035 and 0036: a two-storey house walked through its
//! collision mesh, a lift, crates, a zone, a ray, a pause menu with volume, a bag, sound files, saves.
//!
//! `?selftest=1` walks the course by pressing keys, clicks the page's own buttons and puts `mechanics` into the
//! report (`pass` / `FAIL`, `mechanics_failed`, `mechanics_steps`):
//! `we run --query 'selftest=1&tour=0&ui=1&saves=1&frames=4000'` (ui: menus may open in a measured run; saves: the real ones).
use bevy::input::InputSystems;
use bevy::light::CascadeShadowConfigBuilder;
use bevy::prelude::PreUpdate;
use bevy::time::{Real, Virtual};
use we::prelude::*;

#[derive(Component)]
struct Lift;
/// Something to pick up by looking at it.
#[derive(Component)]
struct Key;
#[derive(Resource, Default)]
struct Bag {
    keys: u32,
}
#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(crate = "we::serde")]
struct Progress {
    keys: u32,
    at: [f32; 3],
}

fn main() {
    we::app("we mechanics")
        .insert_resource(
            PoseCatalog::new()
                .pose("outside", [7.5, 4.2, 9.5], [0.0, 2.0, 0.0])
                .floor_pose("upstairs", [2.8, 2.8, 2.0], [-3.0, -1.5])
                .floor_pose("stairs", [-3.2, 0.1, 2.5], [-3.2, -2.0]),
        )
        .insert_resource(Heightfield::flat(0.0, 40.0))
        .insert_resource(Atmosphere {
            sky: Color::srgb(0.42, 0.56, 0.78),
            ambient: Color::srgb(0.8, 0.85, 1.0),
            ambient_brightness: 900.0,
            fog_color: Color::srgb(0.55, 0.65, 0.8),
            fog_density: 0.008,
            volumetric_density: 0.0,
            beam: 0.0,
            ..default()
        })
        .init_resource::<Bag>()
        .init_resource::<Course>()
        .add_systems(Startup, setup)
        .add_systems(PreUpdate, course.after(InputSystems).before(we::advanced::WeSet::Player))
        .add_systems(Update, (lift, hud, take, menus, thuds))
        .run();
}

#[allow(clippy::too_many_arguments)]
fn setup(
    mut commands: Commands,
    assets: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    mut ui: ResMut<Ui>,
    mut mixer: ResMut<Mixer>,
    cfg: Res<RunConfig>,
) {
    let mut mat = |c: Color| mats.add(StandardMaterial { base_color: c, perceptual_roughness: 0.9, ..default() });
    commands.spawn((
        DirectionalLight { illuminance: 9000.0, color: Color::srgb(1.0, 0.95, 0.86), shadow_maps_enabled: true, ..default() },
        Transform::default().looking_to(Vec3::new(-0.45, -1.0, -0.6), Vec3::Y),
        CascadeShadowConfigBuilder { num_cascades: 2, maximum_distance: 40.0, first_cascade_far_bound: 8.0, ..default() }.build(),
    ));
    commands.spawn((Mesh3d(meshes.add(Plane3d::default().mesh().size(80.0, 80.0))), MeshMaterial3d(mat(Color::srgb(0.32, 0.42, 0.26)))));
    commands.spawn((Walker { flashlight: false, jump_height: 0.9, ..default() }, Transform::from_xyz(0.0, 0.0, 7.0)));

    commands.spawn((ClusterMesh(assets.load("house.wecl")), SolidMesh(assets.load("house.wecol")), Transform::default()));
    commands.spawn((Zone::cuboid(3.2, 1.2, 2.8), Transform::from_xyz(0.6, 4.0, 0.0), Name::new("upstairs")));
    let gold = mat(Color::srgb(0.9, 0.68, 0.2));
    commands.spawn((Key, Body::fixed(), Mesh3d(meshes.add(Cuboid::new(0.3, 0.3, 0.3))), MeshMaterial3d(gold), Transform::from_xyz(3.2, 3.6, -2.4)));
    let steel = mat(Color::srgb(0.5, 0.54, 0.6));
    commands.spawn((Lift, Body::kinematic(), Mesh3d(meshes.add(Cuboid::new(2.4, 0.2, 2.4))), MeshMaterial3d(steel), Transform::from_xyz(8.0, 0.1, 4.0)));
    let wood = mat(Color::srgb(0.55, 0.38, 0.2));
    let crate_mesh = meshes.add(Cuboid::new(0.8, 0.8, 0.8));
    for (x, y) in [(-6.0, 0.4), (-6.1, 1.3), (-6.0, 6.0)] {
        commands.spawn((Mesh3d(crate_mesh.clone()), MeshMaterial3d(wood.clone()), Transform::from_xyz(x, y, 2.0), Body::dynamic(), PhysMaterial::WOOD));
    }
    commands.spawn(SoundFile::music("music.wav").volume(0.5));
    mixer.preload(&["chime.wav"]);
    if cfg.get("badsound").is_some() {
        commands.spawn(SoundFile::once("missing.mp3"));
    }
    ui.action("take", KeyCode::KeyE, "Take");
    ui.action("bag", KeyCode::KeyI, "Bag");
    ui.menu_button(true);
    ui.label("aim", Anchor::Center, "·");
}

fn lift(time: Res<Time>, mut q: Query<&mut Transform, With<Lift>>) {
    for mut t in &mut q {
        // waits 4 s below, 3 s up, 3 s above, 3 s down
        let s = time.elapsed_secs() % 13.0;
        t.translation.y = 0.1 + 3.0 * ((s - 4.0) / 3.0).clamp(0.0, 1.0) * (1.0 - ((s - 10.0) / 3.0).clamp(0.0, 1.0));
    }
}

fn hud(mut ui: ResMut<Ui>, mut events: MessageReader<ZoneEvent>, zones: Query<&Name>, walkers: Query<(Entity, &Transform, &we::Footing), With<Walker>>) {
    let Some((me, t, foot)) = walkers.iter().next() else { return };
    ui.bar("height", Anchor::BottomLeft, "Height", t.translation.y / 5.0);
    ui.label("floor", Anchor::BottomLeft, if !foot.grounded { "in the air" } else if foot.floor.is_some() { "on a floor" } else { "on the ground" });
    for e in events.read().filter(|e| e.who == me) {
        let name = zones.get(e.zone).map_or("?", |n| n.as_str());
        ui.toast(&format!("{} {name}", if e.entered { "Entered:" } else { "Left:" }), 2.0);
    }
}

fn take(mut commands: Commands, mut ui: ResMut<Ui>, mut bag: ResMut<Bag>, rays: Rays, keys: Query<(), With<Key>>) {
    let seen = rays.look(2.5).and_then(|h| h.entity).filter(|e| keys.contains(*e));
    ui.label("hint", Anchor::Bottom, if seen.is_some() { "E: take the box" } else { "" });
    if let Some(e) = seen
        && ui.pressed("take")
    {
        commands.entity(e).despawn();
        bag.keys += 1;
        commands.spawn(SoundFile::once("chime.wav"));
    }
}

fn menus(mut commands: Commands, mut ui: ResMut<Ui>, mut mixer: ResMut<Mixer>, saves: Res<Saves>, mut bag: ResMut<Bag>, mut me: Query<&mut Transform, With<Walker>>) {
    if ui.menu_requested() {
        let p = Panel::new("pause", "Pause").text("The test stand of the engine's mechanics.").closable();
        let has = saves.list().iter().any(|s| s.slot == "stand");
        ui.open(p.slider("volume", "Volume", mixer.master).button("resume", "Resume").button("save", "Save").button_if(has, "load", "Load"));
    }
    if ui.pressed("bag") {
        ui.open(Panel::new("bag", "Bag").closable().close_key(KeyCode::KeyI).slot("box", "Golden box", bag.keys).slot("lamp", "Lamp", 1).selected(true));
    }
    if let Some(v) = ui.slider("volume") {
        mixer.master = v;
    }
    if ui.clicked("resume") {
        commands.spawn(SoundFile::interface("chime.wav").pitch(1.5));
        ui.close();
    }
    let Some(mut t) = me.iter_mut().next() else { return };
    if ui.clicked("save") {
        let r = saves.write("stand", &Progress { keys: bag.keys, at: t.translation.to_array() });
        ui.toast(&r.map_or_else(|e| e.to_string(), |_| "Saved".into()), 2.0);
        ui.close();
    }
    if ui.clicked("load")
        && let Some(p) = saves.read::<Progress>("stand")
    {
        bag.keys = p.keys;
        t.translation = Vec3::from(p.at);
        ui.close();
    }
}

fn thuds(mut commands: Commands, mut hits: MessageReader<Impact>, mut course: ResMut<Course>) {
    for h in hits.read() {
        course.fastest_hit = course.fastest_hit.max(h.speed);
        if h.speed > 2.0 {
            commands.spawn((SoundFile::once("chime.wav").pitch(0.4).volume((h.speed / 10.0).min(1.0)).from_here(25.0), Transform::from_translation(h.point)));
        }
    }
}

// ------------------------------------------------------------------------------------------------- the self-test

#[derive(Resource, Default)]
struct Course {
    step: usize,
    since: f32,
    mark: Vec3,
    marked: f32,
    fastest_hit: f32,
    steps: std::collections::BTreeMap<String, String>,
    failed: Vec<String>,
    done: bool,
    zone: Vec<bool>,
    chimes: u32,
}

impl Course {
    fn check(&mut self, name: &str, ok: bool, seen: String) {
        self.steps.insert(name.into(), seen);
        if !ok {
            self.failed.push(name.into());
        }
        self.next();
    }
    fn next(&mut self) {
        self.step += 1;
        self.since = 0.0;
    }
}

#[allow(clippy::too_many_arguments)]
fn course(
    mut c: ResMut<Course>,
    cfg: Res<RunConfig>,
    ready: Res<SceneReady>,
    real: Res<Time<Real>>,
    clock: Res<Time<Virtual>>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut me: Query<(Entity, &mut Walker, &Transform, &we::Footing)>,
    ui: Res<Ui>,
    bag: Res<Bag>,
    saves: Res<Saves>,
    mixer: Res<Mixer>,
    sounds: Query<&SoundFile, Added<SoundFile>>,
    mut events: MessageReader<ZoneEvent>,
    mut report: ResMut<SceneReport>,
) {
    if cfg.get("selftest").is_none() || !ready.0 || c.done {
        return;
    }
    let Some((id, mut w, t, foot)) = me.iter_mut().next() else { return };
    let c = &mut *c;
    c.since += real.delta_secs();
    c.zone.extend(events.read().filter(|e| e.who == id).map(|e| e.entered));
    c.chimes += sounds.iter().count() as u32;
    let p = t.translation;
    if c.step == 0 && c.since < 0.1 {
        saves.delete("stand");
    }
    let mut key = |k: KeyCode, on: bool| if on { keys.press(k) } else { keys.release(k) };
    // walks to (x, z); true when there
    let mut go = |c: &Course, x: f32, z: f32| {
        let d = Vec2::new(x, z) - p.xz();
        let there = d.length() < 0.15 || c.since > 8.0;
        w.yaw = f32::atan2(-d.x, -d.y);
        key(KeyCode::KeyW, !there);
        there
    };
    let at = format!("{:.2} {:.2} {:.2}", p.x, p.y, p.z);
    match c.step {
        0 => _ = go(c, 0.0, 1.8).then(|| c.check("through_the_door", p.z < 2.0 && (p.y - 0.1).abs() < 0.01, at)),
        1 => _ = go(c, -3.2, 2.3).then(|| c.next()),
        2 => _ = go(c, -3.2, -2.4).then(|| c.check("up_the_stairs", (p.y - 2.8).abs() < 0.01 && foot.grounded, at)),
        3 => _ = go(c, 2.0, -2.4).then(|| c.check("upper_floor", (p.y - 2.8).abs() < 0.01 && c.zone == [true], format!("{at} zone {:?}", c.zone))),
        4 => {
            // look at the box, press E
            let d = Vec3::new(3.2, 3.6, -2.4) - (p + Vec3::Y * w.eye_height);
            (w.yaw, w.pitch) = (f32::atan2(-d.x, -d.z), f32::atan2(d.y, d.xz().length()));
            key(KeyCode::KeyE, c.since > 0.3);
            if c.since > 0.8 {
                w.pitch = 0.0;
                key(KeyCode::KeyE, false);
                c.check("taken_by_a_ray", bag.keys == 1 && c.chimes > 0, format!("{} boxes", bag.keys));
            }
        }
        5 => _ = go(c, 2.6, 0.0).then(|| c.next()),
        6 => _ = (go(c, 5.0, 0.0) && (foot.grounded || c.since > 8.0)).then(|| c.check("fell_from_the_upper_door", p.y == 0.0 && c.zone == [true, false], format!("{at} zone {:?}", c.zone))),
        7 => {
            // the lift waits below in the first 4 s of its 13
            if go(c, 8.0, 4.0) {
                (c.mark, c.marked) = (p, clock.elapsed_secs());
                c.next();
            }
        }
        8 => {
            c.mark.y = c.mark.y.max(p.y);
            if clock.elapsed_secs() - c.marked > 14.0 {
                let top = c.mark.y;
                c.check("rode_the_lift", (top - 3.2).abs() < 0.05 && foot.floor.is_some(), format!("highest {top:.2}"));
            }
        }
        9 => {
            // Escape, as the page hears it
            if c.since > 0.2 && !ui.any_open() {
                page::escape();
            }
            if c.since > 1.0 {
                (c.mark, c.marked) = (p, clock.elapsed_secs());
                c.check("pause_opens", ui.is_open("pause") && clock.is_paused(), format!("open {}", ui.any_open()));
            }
        }
        10 => {
            key(KeyCode::KeyW, true);
            if c.since > 0.5 {
                key(KeyCode::KeyW, false);
                let same = clock.elapsed_secs() == c.marked && p == c.mark;
                page::slide("volume", 0.25);
                c.check("time_stands_still", same, format!("{:.3} s", clock.elapsed_secs() - c.marked));
            }
        }
        11 if c.since > 0.3 => {
            page::click("save");
            c.check("slider", mixer.master == 0.25, format!("{}", mixer.master));
        }
        12 if c.since > 0.5 => {
            let read = saves.read::<Progress>("stand");
            // the lift may have moved on since
            let ok = read.as_ref().is_some_and(|r| r.keys == 1 && (Vec3::from(r.at) - p).xz().length() < 0.01) && saves.list().len() == 1 && !ui.any_open() && !clock.is_paused();
            c.check("saved", ok, format!("{read:?}"));
        }
        13 => {
            key(KeyCode::KeyI, c.since < 0.2);
            if c.since > 0.5 {
                let open = ui.is_open("bag");
                page::key("KeyI");
                c.check("bag_opens", open && page::text().contains("Golden box"), page::text());
            }
        }
        14 if c.since > 0.3 => {
            saves.delete("stand");
            c.check("bag_closes_by_its_key", !ui.any_open() && saves.list().is_empty(), format!("open {}", ui.any_open()));
        }
        15 => {
            let v = c.fastest_hit;
            c.check("impacts", (6.0..12.0).contains(&v), format!("{v:.1} m/s"));
        }
        16 => {
            c.done = true;
            let line = |v: &std::collections::BTreeMap<String, String>| v.iter().map(|(k, s)| format!("{k}: {s}")).collect::<Vec<_>>();
            report.set("mechanics_steps", line(&c.steps));
            report.set("mechanics_failed", c.failed.clone());
            report.set("mechanics", if c.failed.is_empty() { "pass" } else { "FAIL" });
        }
        _ => {}
    }
}

/// The page itself, for the self-test.
#[cfg(target_arch = "wasm32")]
mod page {
    use wasm_bindgen::prelude::*;
    #[wasm_bindgen(inline_js = r#"
const by = id => document.querySelector('.we-panel [data-id="' + id + '"]');
export function click(id) { const b = by(id); if (b) b.click(); }
export function slide(id, v) { const i = by(id); if (i) { i.value = v; i.dispatchEvent(new Event('input')); } }
export function key(code) { (document.activeElement || document.body).dispatchEvent(new KeyboardEvent('keydown', { code, bubbles: true })); }
export function escape() { key('Escape'); }
export function text() { return document.querySelector('.we-panel')?.innerText || ''; }
"#)]
    extern "C" {
        pub fn click(id: &str);
        pub fn slide(id: &str, v: f32);
        pub fn key(code: &str);
        pub fn escape();
        pub fn text() -> String;
    }
}
#[cfg(not(target_arch = "wasm32"))]
mod page {
    pub fn click(_: &str) {}
    pub fn slide(_: &str, _: f32) {}
    pub fn key(_: &str) {}
    pub fn escape() {}
    pub fn text() -> String {
        String::new()
    }
}
