//! Milestone 2: sword and shield, spiders that fear the fire, hit points.
//! The bigger the fire, the wider the circle of light the spiders will not enter.
use crate::{Game, SPAWN};
use we::prelude::*;

pub const MAX_HP: i32 = 5;
const CAMP: Vec2 = Vec2::new(0.0, 3.0);

/// The sword prop: grip at its origin, blade along +Y.
#[derive(Component)]
pub struct Blade;

#[derive(Component)]
pub struct Spider {
    home: Vec2,
    size: f32,
    hp: i32,
    alive: bool,
    /// Seconds until the next bite / seconds of knock-back left / seconds spent dead.
    rest: f32,
    knocked: f32,
    dead_for: f32,
    /// The hero's swing that last cut it (one cut per swing).
    cut_by: u32,
}

#[derive(Resource)]
pub struct Fight {
    pub hp: i32,
    pub dead: bool,
    pub kills: u32,
    pub blocked: u32,
    /// Seconds of safety after a bite.
    hurt: f32,
    swing: u32,
    regen: f32,
    speeds: Option<(f32, f32)>,
}
impl Default for Fight {
    fn default() -> Self {
        Fight { hp: MAX_HP, dead: false, kills: 0, blocked: 0, hurt: 0.0, swing: 0, regen: 0.0, speeds: None }
    }
}

/// How far from the fire its light keeps the spiders away, m (2.9 m for a dying fire in rain, 15.4 m when it roars).
pub fn light_radius(game: &Game) -> f32 {
    4.5 + 9.5 * game.fire
}

/// Sword in the right hand, shield on the left forearm (offsets in the bone's frame).
pub fn arm(commands: &mut Commands, hero: Entity) {
    let grip = Transform::from_xyz(0.0, 0.09, 0.03).with_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2));
    commands.spawn((Prop::new("sword.glb"), BoneSocket::new("hand_r").offset(grip), Blade, ChildOf(hero)));
    let strap = Transform::from_xyz(0.05, 0.14, 0.0).with_rotation(Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2));
    commands.spawn((Prop::new("shield.glb"), BoneSocket::new("lowerarm_l").offset(strap), ChildOf(hero)));
}

/// Seven spiders at the forest edge, in an arc around the camp that leaves the lake side open; every other one is
/// bigger and takes two cuts. `near`: put them around this point instead (the snapshot pose).
pub fn spawn_spiders(commands: &mut Commands, ground: &Heightfield, near: Option<Vec2>) {
    for i in 0..7 {
        let a = (-130.0 + 260.0 * i as f32 / 6.0).to_radians();
        let home = match near {
            Some(p) => p + Vec2::new((i as f32 * 1.9).sin(), (i as f32 * 1.9).cos()) * (2.2 + 0.7 * (i % 3) as f32),
            None => CAMP + Vec2::new(a.sin(), a.cos()) * (19.0 + 2.0 * (i % 2) as f32),
        };
        let size = if i % 2 == 1 { 1.35 } else { 1.0 };
        let body = Character::new("spider.glb").clips("Spider_Idle", "Spider_Walk", "Spider_Walk", "Spider_Jump").speeds(2.4, 2.4).scaled(0.22 * size);
        let at = Transform::from_xyz(home.x, ground.height(home.x, home.y), home.y).with_rotation(Quat::from_rotation_y(a));
        commands.spawn((body, Mover::new(0.5 * size), at, Spider { home, size, hp: if size > 1.0 { 2 } else { 1 }, alive: true, rest: 0.0, knocked: 0.0, dead_for: 0.0, cut_by: 0 }));
    }
}

/// Attack (left mouse / J / ATK), block (right mouse / K / BLK), cuts, and what happens at zero hit points.
pub fn hero(
    time: Res<Time>,
    input: Res<WalkInput>,
    cfg: Res<RunConfig>,
    mut game: ResMut<Game>,
    mut fight: ResMut<Fight>,
    mut hero: Single<(&mut Character, &mut Walker, &mut Transform, &ThirdPerson), Without<Spider>>,
    blade: Option<Single<&GlobalTransform, With<Blade>>>,
    mut spiders: Query<(&mut Spider, &mut Mover, &mut Character, &Transform), Without<ThirdPerson>>,
    ground: Option<Res<Heightfield>>,
) {
    let dt = time.delta_secs();
    let (body, walker, at, _) = &mut *hero;
    if cfg.pose.is_some() {
        return;
    }
    let speeds = *fight.speeds.get_or_insert((walker.speed, walker.run_speed));
    fight.hurt = (fight.hurt - dt).max(0.0);
    if fight.dead {
        // E (see `interact`) clears `dead`: back to the camp edge, on full health, without the wood
        return;
    }
    if walker.speed == 0.0 {
        (walker.speed, walker.run_speed) = speeds;
        if let Some(g) = ground.as_ref() {
            at.translation = Vec3::new(SPAWN[0], g.height(SPAWN[0], SPAWN[1]), SPAWN[1]);
        }
        body.stop();
    }
    if fight.hp <= 0 {
        fight.dead = true;
        game.sitting = false;
        game.carried = 0;
        (walker.speed, walker.run_speed) = (0.0, 0.0);
        body.play_once("Death01").and_hold();
        return;
    }
    // resting by the fire heals
    fight.regen = if game.sitting && fight.hp < MAX_HP { fight.regen + dt } else { 0.0 };
    if fight.regen > 3.0 {
        fight.regen = 0.0;
        fight.hp += 1;
    }
    // `?selftest=fight` (with `tour=0`): stand in the dark near a lair and keep swinging; `scene.fight` tells the rest
    let drill = cfg.get("selftest").as_deref() == Some("fight");
    if drill && fight.swing == 0 {
        at.translation.x = -11.0;
        at.translation.z = 13.0;
    }
    if (input.attack || drill) && body.action.is_none() {
        fight.swing += 1;
        body.play_once("Sword_Regular_A").upper_body().hit_window(0.2, 0.8);
    } else if input.block && body.action.is_none() {
        body.play("Idle_Shield_Loop").upper_body();
    } else if !input.block && body.action.as_deref() == Some("Idle_Shield_Loop") {
        body.stop();
    }
    if !body.hitting {
        return;
    }
    let Some(blade) = blade else { return };
    let (hilt, tip) = (blade.translation(), blade.transform_point(Vec3::Y * 0.92));
    for (mut s, mut mover, mut legs, t) in &mut spiders {
        if !s.alive || s.cut_by == fight.swing {
            continue;
        }
        // the blade itself, or (spiders are low, the slash is high, and they come from all sides) anything in reach
        let to = t.translation.xz() - at.translation.xz();
        let in_reach = to.length() < 2.0 * s.size;
        if !in_reach && !sweep_hits(hilt, tip, 0.15, t.translation + Vec3::Y * 0.3 * s.size, 0.6 * s.size) {
            continue;
        }
        s.cut_by = fight.swing;
        s.hp -= 1;
        if s.hp <= 0 {
            s.alive = false;
            s.dead_for = 0.0;
            fight.kills += 1;
            mover.velocity = Vec2::ZERO;
            legs.play_once("Spider_Death").and_hold();
        } else {
            s.knocked = 0.45;
            mover.velocity = to.normalize_or_zero() * 5.0;
            legs.play_once("Spider_Jump");
        }
    }
}

/// Spiders lurk at the forest edge, come for a player who is close or outside the firelight, bite, and will not
/// step into the light: they stop at its rim and back out of it when the fire grows.
pub fn spiders(
    time: Res<Time>,
    input: Res<WalkInput>,
    cfg: Res<RunConfig>,
    game: Res<Game>,
    mut fight: ResMut<Fight>,
    mut hero: Single<(&Transform, &mut Character, &ThirdPerson), Without<Spider>>,
    mut q: Query<(&mut Spider, &mut Mover, &mut Character, &mut Transform), Without<ThirdPerson>>,
    mut events: MessageReader<CharacterEvent>,
    ground: Option<Res<Heightfield>>,
    mut report: ResMut<SceneReport>,
) {
    let dt = time.delta_secs();
    let me = hero.0.translation.xz();
    let forward = Vec2::new(-hero.2.facing.sin(), -hero.2.facing.cos());
    let safe = cfg.get("selftest").as_deref() == Some("1");
    for ev in events.read() {
        let Ok((s, _, _, t)) = q.get(ev.entity) else { continue };
        let from = t.translation.xz() - me;
        if ev.phase != ActionPhase::HitStart || !s.alive || from.length() > 2.1 * s.size || fight.dead || fight.hurt > 0.0 || safe {
            continue;
        }
        if input.block && from.normalize_or_zero().dot(forward) > 0.1 {
            fight.blocked += 1; // the shield took it
            continue;
        }
        fight.hp -= 1;
        fight.hurt = 1.3;
        if fight.hp > 0 {
            hero.1.play_once("Hit_Chest").upper_body();
        }
        report.set("bites", MAX_HP - fight.hp);
    }
    if cfg.pose.is_some() {
        return;
    }
    let light = light_radius(&game);
    let lit = me.length() < light;
    for (mut s, mut mover, mut body, mut t) in &mut q {
        let p = t.translation.xz();
        if !s.alive {
            // a dead one comes back at its lair while the night is not won and nobody is looking
            s.dead_for += dt;
            if s.dead_for > 25.0 && game.won.is_none() && s.home.distance(me) > 14.0 {
                (s.alive, s.hp, s.rest) = (true, if s.size > 1.0 { 2 } else { 1 }, 1.0);
                t.translation = Vec3::new(s.home.x, ground.as_ref().map_or(0.0, |g| g.height(s.home.x, s.home.y)), s.home.y);
                body.stop();
            }
            continue;
        }
        s.rest -= dt;
        s.knocked -= dt;
        if s.knocked > 0.0 {
            continue;
        }
        let dist = p.distance(me);
        let hunting = !fight.dead && (dist < 9.0 || (!lit && dist < 16.0));
        let here = t.translation;
        let toward = |v: Vec2| Vec3::new(v.x, here.y, v.y);
        if p.length() < light + 0.3 {
            mover.velocity = p.normalize_or(Vec2::Y) * 3.6; // out of the light
        } else if hunting {
            // a lit player is watched from the rim of the light on his side
            let goal = if lit { me.normalize_or(Vec2::Y) * (light + 1.3) } else { me };
            mover.go_to(here, toward(goal), 3.3, if lit { 0.4 } else { 1.3 * s.size });
            if dist < 1.8 * s.size && s.rest <= 0.0 && body.action.is_none() {
                body.play_once("Spider_Attack").hit_window(0.45, 0.7);
                s.rest = 2.3;
            }
        } else {
            mover.go_to(here, toward(s.home), 1.8, 0.8);
        }
    }
    if fight.is_changed() {
        report.set("fight", format!("hp {} kills {} blocked {} dead {} light {:.1}", fight.hp, fight.kills, fight.blocked, fight.dead, light));
    }
}

/// E after falling: up again at the camp edge, on full health.
pub fn revive(fight: &mut Fight) {
    *fight = Fight { speeds: fight.speeds, kills: fight.kills, blocked: fight.blocked, ..Fight::default() };
}
