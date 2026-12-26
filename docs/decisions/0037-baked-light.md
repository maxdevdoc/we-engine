# 0037. Baked indirect light for rooms

Date: 2026-12-26. Status: accepted.

## Question
Cluster meshes had direct lights plus one flat ambient colour. In a room that reads as plasticine: no darkness under a
table, no colour bounced from a wall, nothing for a glossy surface to reflect.

## Decision
- **`BakedLight`** (resource, `we::advanced`): a `.wegi` file ([format](../formats/wegi.md)) with an irradiance grid
  (ambient cube: 6 values per probe, 3 fetches per pixel) and one prefiltered cubemap, parallax-corrected against the
  room's box. It replaces the flat ambient once both textures are on the GPU; without it nothing changes.
- The bake is offline (path tracer), the lights the game keeps in real time bake as bounce only, all others whole: they
  cost nothing at run time. Same light for every device.
- The probe is read half a cell off the surface. The cubemap's brightness follows the local irradiance, so the floor
  under a table does not mirror the lamps above it.
- Bevy materials (characters, glass) take the same cubemaps through the camera's `EnvironmentMapLight`.
- **`MovingCaster`**: loose props stay out of the cached shadow maps. Before, each one that was pushed or picked up
  changed the static set and redrew every cached view.
- A point light draws a batch of moving casters only into the cube faces it reaches.

Measured in the game "Holodets" (4 shadowed lamps, about 150 loose props; Mac M1 Pro, Chrome, 3024×1654, dev build, GPU
p50): 42 ms before; cube faces culled and lamp range 24 → 15: 28 ms; the four point lamps turned into wide spot lights
(one shadow view each instead of six): 22 ms; props farther than 8 units cast no shadow: 20 ms. Drawing the moving
casters in the same pass as the cache copy gained nothing and was dropped. The cost of the baked light itself was not
measured separately.

## Limits
- One box per scene; moving doors and furniture do not change the light.
- A probe inside a solid borrows its neighbours' light in the baker; walls thinner than a cell leak.
- The bake must be repeated when the layout changes. File: 0.93 MB for 64×14×20 probes and a 128 px cubemap.
