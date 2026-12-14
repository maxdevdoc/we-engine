import * as THREE from 'three';
import { GeoBuilder } from './geom';
import { mulberry32, noise3 } from './noise';

export type Detail = 0 | 1 | 2; // 0 = high, 1 = mid, 2 = low

export interface TreeLOD {
  trunk: THREE.BufferGeometry;
  foliage: THREE.BufferGeometry | null;
}

export interface ConiferParams {
  height: number;
  trunkR: number;
  crownStart: number;
  crownR: number;
  droop: number;
  seed: number;
}

export const FIR: ConiferParams = { height: 24, trunkR: 0.42, crownStart: 4.5, crownR: 3.6, droop: 0.32, seed: 11 };
export const SPRUCE: ConiferParams = { height: 17, trunkR: 0.36, crownStart: 1.2, crownR: 3.4, droop: 0.5, seed: 23 };

const UP = new THREE.Vector3(0, 1, 0);
const SKIRTS = parseInt(new URLSearchParams(location.search).get('skirts') ?? '10');

function barkDisp(p: THREE.Vector3, a: number, t: number) {
  // root flare + bark ridges
  const flare = 1 + 0.55 * Math.exp(-p.y * 2.2) * (0.6 + 0.4 * Math.sin(a * 5 + 1.3));
  return flare * (1 + 0.06 * noise3(Math.cos(a) * 3, p.y * 1.5, Math.sin(a) * 3));
}

export function buildConifer(P: ConiferParams, detail: Detail): TreeLOD {
  const r = mulberry32(P.seed * 31 + detail);
  const trunk = new GeoBuilder();
  const fol = new GeoBuilder();
  const H = P.height;

  // ---- trunk ----
  const tSeg = [28, 8, 3][detail];
  const tRad = [14, 7, 5][detail];
  const pts: THREE.Vector3[] = [];
  const radii: number[] = [];
  const lean = new THREE.Vector2(r() - 0.5, r() - 0.5).multiplyScalar(0.25);
  for (let i = 0; i <= tSeg; i++) {
    const t = i / tSeg;
    const y = t * H * 0.97;
    const wob = detail === 0 ? 0.08 : 0;
    pts.push(new THREE.Vector3(lean.x * t * t + wob * Math.sin(y * 0.7), y, lean.y * t * t + wob * Math.cos(y * 0.5)));
    radii.push(P.trunkR * Math.pow(1 - t, 0.85) + 0.025);
  }
  const trunkAt = (y: number) => {
    const t = y / H;
    return new THREE.Vector3(lean.x * t * t, y, lean.y * t * t);
  };
  trunk.tube(pts, radii, tRad, {
    uScale: 2,
    vScale: 0.5,
    disp: detail < 2 ? barkDisp : undefined,
    sway: (i) => Math.pow(i / tSeg, 2) * 0.3,
  });

  // fake rounded crown normals
  const normalFn = (p: THREE.Vector3) => {
    const c = trunkAt(p.y);
    const n = new THREE.Vector3(p.x - c.x, 0, p.z - c.z);
    const l = n.length();
    if (l > 1e-4) n.divideScalar(l);
    n.y = 0.55;
    return n.normalize();
  };
  const swayFn = (p: THREE.Vector3) => {
    const c = trunkAt(p.y);
    return Math.min(1, Math.hypot(p.x - c.x, p.z - c.z) / 3) * 0.7 + (p.y / H) * 0.3;
  };

  const span = H - P.crownStart;
  const crownRadiusAt = (y: number) => {
    const t = (y - P.crownStart) / span; // 0 bottom -> 1 top
    return P.crownR * Math.pow(Math.max(0, 1 - t), 0.95) * (0.75 + 0.25 * Math.min(1, t * 6)) + 0.25;
  };

  if (detail === 2) {
    // ---- low LOD: drooping skirts of large cards ----
    const skirts = SKIRTS;
    const dense: [number, number, number, number] = [0, 0, 1, 1];
    for (let k = 0; k < skirts; k++) {
      const t = k / skirts;
      const y = P.crownStart + span * (0.03 + t * 0.92);
      const R = crownRadiusAt(y) * 1.1;
      const n = 7;
      const off = r() * Math.PI;
      for (let i = 0; i < n; i++) {
        const a = off + (i / n) * Math.PI * 2;
        const along = new THREE.Vector3(Math.cos(a), -0.45 - P.droop * 0.5, Math.sin(a)).normalize();
        const side = new THREE.Vector3().crossVectors(UP, along).normalize();
        fol.card(trunkAt(y), along, side, R * 1.1, R * 0.95, 1, 1, 0.1, dense, normalFn, () => 0);
        // crossed, steeper card so the crown has body when seen from the side
        const side2 = side.clone().applyAxisAngle(along, 1.3 + r() * 0.3);
        fol.card(trunkAt(y + 0.3), along, side2, R * 1.0, R * 0.75, 1, 1, 0.05, dense, normalFn, () => 0);
      }
    }
    // top spike
    const topY = H * 0.97;
    for (let i = 0; i < 2; i++) {
      const a = i * Math.PI * 0.5;
      const side = new THREE.Vector3(Math.cos(a), 0, Math.sin(a));
      fol.card(trunkAt(topY - 2.5), UP, side, 2.6, 1.0, 1, 1, 0, [0, 0, 1, 1], normalFn, () => 0);
    }
    return { trunk: trunk.build(true), foliage: fol.build(true) };
  }

  // ---- branches: whorls ----
  const whorlStep = detail === 0 ? 0.42 : 0.95;
  const perWhorl = detail === 0 ? 6 : 5;
  let whorl = 0;
  for (let y = P.crownStart; y < H - 0.6; y += whorlStep * (0.85 + r() * 0.3), whorl++) {
    const R = crownRadiusAt(y);
    const off = r() * Math.PI * 2;
    for (let b = 0; b < perWhorl; b++) {
      const a = off + (b / perWhorl) * Math.PI * 2 + (r() - 0.5) * 0.6;
      const L = R * (0.75 + r() * 0.4);
      const pitch = -0.08 - P.droop * 0.35 - r() * 0.15;
      const dir = new THREE.Vector3(Math.cos(a), pitch, Math.sin(a)).normalize();
      const side = new THREE.Vector3().crossVectors(UP, dir).normalize();
      const start = trunkAt(y);
      // branch curve: droops along its length, tip curls up a bit
      const bp: THREE.Vector3[] = [];
      const bSeg = detail === 0 ? 4 : 1;
      for (let i = 0; i <= bSeg; i++) {
        const t = i / bSeg;
        const droopY = -P.droop * L * 0.35 * t * t + 0.12 * L * t * t * t;
        bp.push(start.clone().addScaledVector(dir, L * t).add(new THREE.Vector3(0, droopY, 0)));
      }
      if (detail === 0) {
        const br = Math.max(0.018, P.trunkR * 0.16 * (R / P.crownR));
        trunk.tube(bp, bp.map((_, i) => br * (1 - (i / bSeg) * 0.8)), 5, {
          uScale: 0.5,
          vScale: 0.5,
          sway: (i) => (i / bSeg) * 0.8,
        });
        // needle cards along the branch
        const nCards = Math.max(3, Math.ceil(L / 0.32));
        for (let c = 0; c < nCards; c++) {
          const t = 0.12 + (c / nCards) * 0.88;
          const seg = Math.min(bSeg - 1, Math.floor(t * bSeg));
          const lt = t * bSeg - seg;
          const p = bp[seg].clone().lerp(bp[seg + 1], lt);
          const tangent = bp[seg + 1].clone().sub(bp[seg]).normalize();
          const s = c % 2 === 0 ? 1 : -1;
          const along = tangent.clone().multiplyScalar(0.55).addScaledVector(side, s * 0.8).normalize();
          along.y -= 0.12;
          along.normalize();
          const sideC = new THREE.Vector3().crossVectors(UP, along).normalize();
          const sz = 0.75 * (1.15 - t * 0.45) * (0.8 + r() * 0.4);
          fol.card(p, along, sideC, sz * 1.35, sz * 0.85, 3, 2, 0.25, [0, 0, 1, 1], normalFn, swayFn);
        }
        // a card covering the branch itself (tip continuation)
        const tipDir = bp[bSeg].clone().sub(bp[bSeg - 1]).normalize();
        fol.card(bp[bSeg - 1], tipDir, side, L * 0.42, 0.75, 3, 2, 0.2, [0, 0, 1, 1], normalFn, swayFn);
        fol.card(bp[1], dir, side, L * 0.55, 0.9, 3, 2, 0.15, [0, 0, 1, 1], normalFn, swayFn);
      } else {
        // mid LOD: 3 broad cards per branch
        const along0 = dir.clone();
        fol.card(start, along0, side, L * 1.1, L * 0.75 + 0.4, 2, 1, 0.25, [0, 0, 1, 1], normalFn, swayFn);
        // rolled copy so the branch is not a flat line when seen edge-on
        fol.card(start, along0, side.clone().applyAxisAngle(along0, (r() < 0.5 ? -1 : 1) * (0.9 + r() * 0.5)), L * 1.0, L * 0.5 + 0.3, 2, 1, 0.15, [0, 0, 1, 1], normalFn, swayFn);
        for (const s of [-1, 1]) {
          const along = dir.clone().addScaledVector(side, s * 0.6).normalize();
          const sd = new THREE.Vector3().crossVectors(UP, along).normalize().applyAxisAngle(along, (r() - 0.5) * 1.2);
          fol.card(start.clone().addScaledVector(dir, L * 0.3), along, sd, L * 0.75, L * 0.55 + 0.3, 1, 1, 0.2, [0, 0, 1, 1], normalFn, swayFn);
        }
      }
    }
  }
  // leader
  const topY = H * 0.97;
  for (let i = 0; i < (detail === 0 ? 4 : 2); i++) {
    const a = (i / 4) * Math.PI;
    const side = new THREE.Vector3(Math.cos(a), 0, Math.sin(a));
    fol.card(trunkAt(topY - 1.8), UP, side, 2.0, 0.7, detail === 0 ? 3 : 1, 1, 0, [0, 0, 1, 1], normalFn, () => 1);
  }
  return { trunk: trunk.build(true), foliage: fol.build(true) };
}

/** Dead / bare tree: recursive branching tubes, no foliage. */
export function buildDeadTree(seed: number, detail: Detail): TreeLOD {
  const r = mulberry32(seed + detail * 1000);
  const g = new GeoBuilder();
  const radial = [10, 6, 4][detail];
  const maxDepth = [4, 2, 1][detail];
  const segs = [10, 4, 2][detail];
  const grow = (start: THREE.Vector3, dir: THREE.Vector3, len: number, rad: number, depth: number) => {
    const pts: THREE.Vector3[] = [];
    const radii: number[] = [];
    const p = start.clone();
    const d = dir.clone();
    for (let i = 0; i <= segs; i++) {
      const t = i / segs;
      pts.push(p.clone());
      radii.push(rad * (1 - t * 0.75) + 0.008);
      d.add(new THREE.Vector3((r() - 0.5) * 0.25, (r() - 0.45) * 0.12, (r() - 0.5) * 0.25)).normalize();
      p.addScaledVector(d, len / segs);
    }
    g.tube(pts, radii, Math.max(3, radial - (4 - depth)), {
      uScale: 1,
      vScale: 0.5,
      disp: depth === maxDepth && detail < 2 ? barkDisp : undefined,
      sway: () => 0,
    });
    if (depth <= 0) return;
    const kids = depth === maxDepth ? 7 : 3;
    for (let k = 0; k < kids; k++) {
      const t = (depth === maxDepth ? 0.35 : 0.25) + r() * 0.6;
      const i = Math.floor(t * segs);
      const a = r() * Math.PI * 2;
      const nd = new THREE.Vector3(Math.cos(a), 0.35 + r() * 0.5, Math.sin(a)).lerp(dir, 0.25).normalize();
      grow(pts[i], nd, len * (0.35 + r() * 0.25), radii[i] * 0.5, depth - 1);
    }
  };
  grow(new THREE.Vector3(0, -0.2, 0), new THREE.Vector3(0.05, 1, 0).normalize(), 13, 0.38, maxDepth);
  return { trunk: g.build(true), foliage: null };
}
