# 0035. The player walks on solid bodies: floors, stairs, bridges, lifts; zones, rays and impacts

Date: 2026-12-25. Status: accepted.

## Question
The player and the movers only knew the terrain height and `Collider` footprints, which are columns without a top. No
second floor, stairs, bridge, cave or crate to stand on, and nothing told a game that somebody entered a room, that a
crate hit the floor, or what the player looks at.

## Decision
**An own controller over Rapier's queries** (`crates/we/src/footing.rs`), shared by `Walker`, `ThirdPerson` and `Mover`:
- The body is a capsule lifted by one step height (`Walker::step_height`, 0.35 m) that slides along walls; rays down
  find what the feet stand on. A step up is therefore no special case, and the climb is as smooth as the camera easing.
- Moves are cut into pieces of 0.15 m, so a run up the stairs at 10 fps meets every step.
- Floors up to 50 degrees hold, steeper solids slide the body down; the terrain always holds, as before.
- Kinematic bodies (lifts, doors) carry and push; dynamic bodies carry but do not block, the capsule shoves them.
- 60 m below the last firm floor the body is put back there.
- In a scene without solid bodies none of the queries run, and the walk is the terrain walk of before (test
  `terrain_alone_is_followed_exactly`).

Rapier's `KinematicCharacterController` was not taken: it does not know the terrain rules of `WalkArea` (shore, margin)
or the footprints, and moving platforms, the 10 fps case and the fall back would have been written around it anyway.

**Collision meshes from the builder**: `we-cluster build house.glb -o house.wecl --collider` writes `house.wecol`: the
source mesh welded and simplified to 2 cm (`--collider-error`), without foliage. `SolidMesh(handle)` makes a trimesh of
it, scene-ready waits for it. A small fixed `Mesh3d` body stays a hull only if it is convex; before, a wall with a
doorway in one mesh was closed by its hull.

**Queries without a simulation**: Rapier's step is skipped while no dynamic body exists (1-2 ms a frame on an iPhone 11
with 460 footprints), so its query structure did not see new or moved solids. A flag set by additions, moves and
removals now runs `detect_collisions` alone, once per change.

**Events**: `Zone` + `ZoneEvent` are an own test of the few things that move, not Rapier sensors: they work without
the simulation, for movers (which have no body), and count a person by the line from feet to head. `Impact` is sent once
per new contact of a dynamic body, with the closing speed from before the step. `Rays` covers bodies, footprints,
terrain, movers and the player; `rays.look(2.5)` starts level with the player, so it means the same in third person.

## Limits
- The terrain is always solid: no cellar or cave below it. Build such places above the terrain or without one.
- Footprints are still columns (20 m up and down): use a fixed `Body` or `SolidMesh` for what one can stand on.
- Movers walk straight to their goal: stairs work, path finding does not exist.
- Deformables neither carry the player nor send impacts.

## Checked
Unit tests: stairs at 60 and 10 fps, two floors, inner corner, doorway, low beam, bridge over deep water, crate, ceiling,
slopes, lift, closing door, fall into the void. In the browser: `spikes/mechanics` (`?selftest=1`), see 0036.
