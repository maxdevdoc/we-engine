// World layout: analytic terrain height, lake, cabin footprint, path. Shared by rendering & collision.
import { fbm2, noise2, smoothstep } from './noise';

export const WATER_Y = 0;
export const WORLD_HALF = 210; // terrain half-size (m)
export const PLAY_RADIUS = 120; // player can't go further than this from origin

export const CABIN = { x: 0, z: 0, w: 7.2, d: 5.6, floorY: 1.75, groundY: 1.2, rotY: 0 };
export const PORCH = { z0: 2.8, z1: 5.0, x0: -3.9, x1: 3.9 }; // in cabin local space (front faces +z)

export const LAKE = { x: 3, z: 36, r: 23 };

export function lakeRadius(angle: number) {
  return LAKE.r + 5.5 * noise2(Math.cos(angle) * 1.3 + 7, Math.sin(angle) * 1.3 + 3) + 2.5 * noise2(Math.cos(angle) * 3 + 1, Math.sin(angle) * 3);
}

/** 0..1, how much the point is inside the lake basin. */
export function lakeMask(x: number, z: number) {
  const dx = x - LAKE.x, dz = z - LAKE.z;
  const d = Math.hypot(dx, dz);
  if (d > LAKE.r + 25) return 0;
  const R = lakeRadius(Math.atan2(dz, dx));
  return smoothstep(R + 7, R - 3, d);
}

// Dirt path polyline from the forest towards the porch steps
export const PATH: [number, number][] = [
  [-58, -70], [-40, -48], [-24, -30], [-14, -16], [-7, -6], [-6.5, 2], [-3, 6.2], [0, 6.6],
];

export function pathDist(x: number, z: number) {
  let best = 1e9;
  for (let i = 0; i < PATH.length - 1; i++) {
    const [ax, az] = PATH[i], [bx, bz] = PATH[i + 1];
    const vx = bx - ax, vz = bz - az;
    const t = Math.max(0, Math.min(1, ((x - ax) * vx + (z - az) * vz) / (vx * vx + vz * vz)));
    const d = Math.hypot(x - ax - vx * t, z - az - vz * t);
    if (d < best) best = d;
  }
  return best + noise2(x * 0.3, z * 0.3) * 0.5;
}

export function terrainHeight(x: number, z: number): number {
  const r = Math.hypot(x, z);
  const amp = 1.2 + 5 * smoothstep(25, 120, r);
  let h = 1.2 + fbm2(x * 0.013 + 11, z * 0.013 - 4, 4) * amp * 2 + fbm2(x * 0.06, z * 0.06, 3) * 0.6;
  // distant hills to close the horizon
  h += smoothstep(90, 200, r) * (10 + 14 * (0.5 + fbm2(x * 0.008, z * 0.008, 3)));
  // cabin pad
  const dc = Math.hypot(x - CABIN.x, z - CABIN.z);
  h = h + (CABIN.groundY - h) * smoothstep(14, 6, dc);
  // lake basin
  const lm = lakeMask(x, z);
  if (lm > 0) {
    const d = Math.hypot(x - LAKE.x, z - LAKE.z) / LAKE.r;
    const bed = -2.6 + 1.6 * d * d + fbm2(x * 0.1, z * 0.1, 2) * 0.4;
    h = Math.max(h, 0.45) * (1 - lm) + bed * lm;
  } else {
    h = Math.max(h, 0.45);
  }
  // path is slightly sunk
  const pd = pathDist(x, z);
  if (pd < 2) h -= 0.08 * (1 - pd / 2);
  return h;
}

/** Ground mask used for grass density and terrain texture blending (0 = bare/dirt, 1 = grass). */
export function grassDensity(x: number, z: number) {
  if (lakeMask(x, z) > 0.35) return 0;
  const pd = pathDist(x, z);
  let d = smoothstep(0.8, 2.2, pd);
  // around the cabin, beaten dirt
  const lx = Math.abs(x - CABIN.x), lz = z - CABIN.z;
  if (lx < CABIN.w / 2 + 0.6 && lz > -CABIN.d / 2 - 0.6 && lz < PORCH.z1 + 0.4) d = 0;
  d *= 0.55 + 0.45 * smoothstep(-0.2, 0.3, fbm2(x * 0.08 + 3, z * 0.08, 3));
  // shore: thinner but tall reeds-ish
  return d;
}
