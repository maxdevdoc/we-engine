import * as THREE from 'three';
import { mergeVertices } from 'three/addons/utils/BufferGeometryUtils.js';
import { GeoBuilder } from './geom';
import { fbm3, mulberry32, noise3 } from './noise';

/** Displaced icosphere boulder. detail = icosahedron subdivision. Same seed -> same shape at every LOD. */
export function buildRock(seed: number, subdiv: number): THREE.BufferGeometry {
  let g: THREE.BufferGeometry = new THREE.IcosahedronGeometry(1, subdiv);
  g.deleteAttribute('uv');
  g.deleteAttribute('normal');
  g = mergeVertices(g, 1e-5);
  const r = mulberry32(seed);
  const sx = 1 + r() * 0.6, sy = 0.55 + r() * 0.35, sz = 0.8 + r() * 0.5;
  const o = r() * 100;
  const pos = g.attributes.position as THREE.BufferAttribute;
  const v = new THREE.Vector3();
  for (let i = 0; i < pos.count; i++) {
    v.fromBufferAttribute(pos, i);
    const n = v.clone().normalize();
    let d = 1 + 0.35 * fbm3(n.x * 1.3 + o, n.y * 1.3, n.z * 1.3, 3);
    // sharp facets / cracks (ridged)
    d += 0.08 * (1 - Math.abs(noise3(n.x * 4 + o, n.y * 4, n.z * 4))) - 0.04;
    d += 0.025 * fbm3(n.x * 12 + o, n.y * 12, n.z * 12, 3);
    v.copy(n).multiplyScalar(d);
    v.x *= sx;
    v.z *= sz;
    v.y *= sy;
    if (v.y < -0.15) v.y = -0.15 + (v.y + 0.15) * 0.25; // flattened base buried in ground
    pos.setXYZ(i, v.x, v.y, v.z);
  }
  g.computeVertexNormals();
  g.computeBoundingSphere();
  return g;
}

/** Fallen log with broken branch stubs and end caps. */
export function buildLog(seed: number, detail: 0 | 1 | 2): THREE.BufferGeometry {
  const r = mulberry32(seed);
  const g = new GeoBuilder();
  const len = 5 + r() * 4;
  const rad = 0.28 + r() * 0.15;
  const segs = [40, 8, 3][detail];
  const radial = [24, 10, 6][detail];
  const pts: THREE.Vector3[] = [];
  const radii: number[] = [];
  for (let i = 0; i <= segs; i++) {
    const t = i / segs;
    pts.push(new THREE.Vector3((t - 0.5) * len, Math.sin(t * 3 + seed) * 0.05, Math.sin(t * 2.3 + seed) * 0.15));
    radii.push(rad * (1 - t * 0.3));
  }
  g.tube(pts, radii, radial, {
    uScale: 2,
    vScale: 0.5,
    cap: true,
    disp: detail === 2 ? undefined : (p, a) => 1 + 0.07 * noise3(Math.cos(a) * 2, p.x * 1.4, Math.sin(a) * 2) + 0.03 * noise3(Math.cos(a) * 9, p.x * 6, Math.sin(a) * 9),
  });
  if (detail < 2) {
    for (let k = 0; k < 5; k++) {
      const t = 0.15 + r() * 0.75;
      const base = new THREE.Vector3((t - 0.5) * len, 0, 0);
      const a = r() * Math.PI * 2;
      const dir = new THREE.Vector3(r() * 0.4 - 0.2, Math.cos(a), Math.sin(a)).normalize();
      const L = 0.3 + r() * 0.9;
      const sp = [base.clone().addScaledVector(dir, rad * 0.5), base.clone().addScaledVector(dir, rad + L)];
      g.tube(sp, [rad * 0.22, rad * 0.06], detail === 0 ? 8 : 4, { uScale: 0.5, vScale: 0.5 });
    }
  }
  return g.build();
}

/** Tree stump. */
export function buildStump(seed: number, detail: 0 | 1): THREE.BufferGeometry {
  const g = new GeoBuilder();
  const r = mulberry32(seed);
  const h = 0.4 + r() * 0.5;
  const pts = [] as THREE.Vector3[];
  const radii = [] as number[];
  const segs = detail === 0 ? 8 : 2;
  for (let i = 0; i <= segs; i++) {
    const t = i / segs;
    pts.push(new THREE.Vector3(0, -0.2 + t * h, 0));
    radii.push(0.42 * (1 + 0.5 * Math.exp(-t * 4)));
  }
  g.tube(pts, radii, detail === 0 ? 20 : 8, {
    cap: true,
    uScale: 2,
    vScale: 0.5,
    disp: (p, a, t) => 1 + 0.12 * noise3(Math.cos(a) * 3, p.y * 3, Math.sin(a) * 3) * (1 - t * 0.5),
  });
  return g.build();
}

/** Fern clump: arching fronds made of bent cards. */
export function buildFern(seed: number, detail: 0 | 1): THREE.BufferGeometry {
  const r = mulberry32(seed);
  const g = new GeoBuilder();
  const n = detail === 0 ? 14 : 7;
  for (let i = 0; i < n; i++) {
    const a = (i / n) * Math.PI * 2 + r() * 0.4;
    const along = new THREE.Vector3(Math.cos(a), 0.9 - r() * 0.5, Math.sin(a)).normalize();
    const side = new THREE.Vector3(-Math.sin(a), 0, Math.cos(a));
    const L = 0.7 + r() * 0.5;
    g.card(new THREE.Vector3(0, 0.02, 0), along, side, L, 0.38, detail === 0 ? 6 : 2, 1, 1.1, [0, 0, 1, 1],
      (p) => new THREE.Vector3(p.x * 0.5, 1, p.z * 0.5).normalize(), (p) => Math.min(1, p.length()));
  }
  return g.build(true);
}
