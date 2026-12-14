import * as THREE from 'three';
import { mergeGeometries } from 'three/addons/utils/BufferGeometryUtils.js';
import { GeoBuilder } from './geom';
import { mulberry32, noise3 } from './noise';
import { CABIN, PORCH } from './world';
import { buildRock } from './props';

export type Box2 = { x0: number; x1: number; z0: number; z1: number };

export interface CabinBuild {
  group: THREE.Group;
  colliders: Box2[];
  lampPos: THREE.Vector3;
  windows: { pos: THREE.Vector3; dir: THREE.Vector3; size: THREE.Vector2 }[];
  triangles: number;
}

type Key = 'logs' | 'planks' | 'darkwood' | 'stone' | 'metal' | 'glass' | 'paper' | 'rug' | 'blanket' | 'books' | 'lampglass' | 'ends';

class Parts {
  map = new Map<Key, THREE.BufferGeometry[]>();
  add(key: Key, g: THREE.BufferGeometry) {
    if (!this.map.has(key)) this.map.set(key, []);
    // normalise attribute set
    for (const name of Object.keys(g.attributes)) if (!['position', 'normal', 'uv', 'color'].includes(name)) g.deleteAttribute(name);
    if (!g.attributes.uv) g.setAttribute('uv', new THREE.Float32BufferAttribute(new Float32Array(g.attributes.position.count * 2), 2));
    if (!g.attributes.color) {
      const c = new Float32Array(g.attributes.position.count * 3).fill(1);
      g.setAttribute('color', new THREE.Float32BufferAttribute(c, 3));
    }
    const ng = g.index ? g.toNonIndexed() : g;
    this.map.get(key)!.push(ng);
  }
}

/** Box with world-scaled (box-projected) UVs, optional tint. */
function box(w: number, h: number, d: number, m: THREE.Matrix4, uvScale = 1, tint?: THREE.Color) {
  const g = new THREE.BoxGeometry(w, h, d);
  g.applyMatrix4(m);
  const pos = g.attributes.position, nrm = g.attributes.normal, uv = g.attributes.uv;
  for (let i = 0; i < pos.count; i++) {
    const nx = Math.abs(nrm.getX(i)), ny = Math.abs(nrm.getY(i));
    const x = pos.getX(i), y = pos.getY(i), z = pos.getZ(i);
    if (ny > 0.6) uv.setXY(i, x * uvScale, z * uvScale);
    else if (nx > 0.6) uv.setXY(i, z * uvScale, y * uvScale);
    else uv.setXY(i, x * uvScale, y * uvScale);
  }
  if (tint) {
    const c = new Float32Array(pos.count * 3);
    for (let i = 0; i < pos.count; i++) c.set([tint.r, tint.g, tint.b], i * 3);
    g.setAttribute('color', new THREE.BufferAttribute(c, 3));
  }
  return g;
}

const M = (x: number, y: number, z: number, ry = 0, rx = 0, rz = 0) =>
  new THREE.Matrix4().compose(new THREE.Vector3(x, y, z), new THREE.Quaternion().setFromEuler(new THREE.Euler(rx, ry, rz, 'YXZ')), new THREE.Vector3(1, 1, 1));

export function buildCabin(mats: Record<string, THREE.Material>, hi: boolean): CabinBuild {
  const parts = new Parts();
  const r = mulberry32(99);
  const colliders: Box2[] = [];
  const F = CABIN.floorY;
  const hw = CABIN.w / 2, hd = CABIN.d / 2;
  const logR = 0.16;
  const courses = 9;
  const wallH = courses * logR * 1.85;
  const logRadial = hi ? 16 : 8;

  // openings, in wall-local coordinates: u along the wall, y above floor
  type Opening = { u0: number; u1: number; y0: number; y1: number };
  const walls: { name: string; axis: 'x' | 'z'; fixed: number; len: number; openings: Opening[]; outward: THREE.Vector3 }[] = [
    { name: 'front', axis: 'x', fixed: hd, len: CABIN.w, outward: new THREE.Vector3(0, 0, 1), openings: [{ u0: 0.3, u1: 1.35, y0: -1, y1: 2.15 }, { u0: -2.7, u1: -1.2, y0: 0.85, y1: 2.0 }] },
    { name: 'back', axis: 'x', fixed: -hd, len: CABIN.w, outward: new THREE.Vector3(0, 0, -1), openings: [{ u0: -0.9, u1: 0.4, y0: 1.0, y1: 1.85 }] },
    { name: 'east', axis: 'z', fixed: hw, len: CABIN.d, outward: new THREE.Vector3(1, 0, 0), openings: [{ u0: -1.3, u1: 0.2, y0: 0.85, y1: 2.0 }] },
    { name: 'west', axis: 'z', fixed: -hw, len: CABIN.d, outward: new THREE.Vector3(-1, 0, 0), openings: [{ u0: -0.2, u1: 0.7, y0: 1.0, y1: 1.75 }] },
  ];

  const logSegment = (wall: (typeof walls)[0], u0: number, u1: number, yc: number, cap: boolean) => {
    const g = new GeoBuilder();
    const L = u1 - u0;
    const segs = Math.max(2, Math.round(L * (hi ? 5 : 1.5)));
    const pts: THREE.Vector3[] = [], radii: number[] = [];
    const seed = r() * 50;
    for (let i = 0; i <= segs; i++) {
      const u = u0 + (L * i) / segs;
      const p = wall.axis === 'x' ? new THREE.Vector3(u, yc, wall.fixed) : new THREE.Vector3(wall.fixed, yc, u);
      pts.push(p);
      radii.push(logR * (1 + 0.04 * Math.sin(u * 0.9 + seed)));
    }
    g.tube(pts, radii, logRadial, {
      uScale: 1,
      vScale: 0.6,
      cap,
      disp: hi ? (p, a) => 1 + 0.05 * noise3(Math.cos(a) * 2 + seed, (p.x + p.z) * 2, Math.sin(a) * 2) : undefined,
    });
    parts.add('logs', g.build());
  };

  for (const wall of walls) {
    for (let c = 0; c < courses; c++) {
      const yc = F + logR + c * logR * 1.85;
      const yRel = yc - F;
      // alternate courses stick out further at corners for the notched look
      const ext = (wall.axis === 'x') === (c % 2 === 0) ? 0.42 : 0.3;
      let segs: [number, number][] = [[-wall.len / 2 - ext, wall.len / 2 + ext]];
      for (const o of wall.openings) {
        if (yRel + logR * 0.6 < o.y0 || yRel - logR * 0.6 > o.y1) continue;
        const ns: [number, number][] = [];
        for (const [a, b] of segs) {
          if (o.u1 <= a || o.u0 >= b) { ns.push([a, b]); continue; }
          if (o.u0 > a) ns.push([a, o.u0]);
          if (o.u1 < b) ns.push([o.u1, b]);
        }
        segs = ns;
      }
      for (const [a, b] of segs) logSegment(wall, a, b, yc, true);
    }
    // window frames, glass, sill
    for (const o of wall.openings) {
      const uc = (o.u0 + o.u1) / 2, w = o.u1 - o.u0;
      const isDoor = o.y0 < 0;
      const y0 = isDoor ? 0 : o.y0, y1 = o.y1;
      const yc = F + (y0 + y1) / 2, h = y1 - y0;
      const ry = wall.axis === 'x' ? 0 : Math.PI / 2;
      const at = (u: number, y: number, off = 0) => {
        const p = wall.axis === 'x' ? new THREE.Vector3(u, y, wall.fixed) : new THREE.Vector3(wall.fixed, y, u);
        return p.addScaledVector(wall.outward, off);
      };
      const frameT = 0.09;
      const fr = (p: THREE.Vector3, fw: number, fh: number, depth: number) => {
        parts.add('darkwood', box(fw, fh, depth, M(p.x, p.y, p.z, ry), 2));
      };
      fr(at(o.u0 + frameT / 2, yc), frameT, h, 0.42);
      fr(at(o.u1 - frameT / 2, yc), frameT, h, 0.42);
      fr(at(uc, F + y1 - frameT / 2), w, frameT, 0.42);
      if (!isDoor) {
        fr(at(uc, F + y0 + 0.03, 0.08), w + 0.2, 0.06, 0.55); // sill
        // mullions
        fr(at(uc, yc), 0.04, h, 0.06);
        fr(at(uc, yc), w, 0.04, 0.06);
        const gp = at(uc, yc, -0.02);
        const glass = new THREE.PlaneGeometry(w - 0.1, h - 0.1);
        glass.applyMatrix4(M(gp.x, gp.y, gp.z, ry + (wall.outward.x + wall.outward.z < 0 ? Math.PI : 0)));
        parts.add('glass', glass);
      } else {
        // door ajar, rotated inwards
        const hinge = at(o.u0 + 0.1, F + 1.05, -0.1);
        const door = new THREE.Group();
        const dm = M(hinge.x, hinge.y, hinge.z, -1.25);
        for (let k = 0; k < 5; k++) {
          const g = box(0.19, 2.05, 0.05, new THREE.Matrix4().multiplyMatrices(dm, M(0.1 + k * 0.195, 0, 0)), 2);
          parts.add('planks', g);
        }
        parts.add('darkwood', box(0.95, 0.12, 0.06, new THREE.Matrix4().multiplyMatrices(dm, M(0.5, 0.6, 0.03)), 2));
        parts.add('darkwood', box(0.95, 0.12, 0.06, new THREE.Matrix4().multiplyMatrices(dm, M(0.5, -0.6, 0.03)), 2));
        parts.add('metal', box(0.05, 0.05, 0.12, new THREE.Matrix4().multiplyMatrices(dm, M(0.85, 0, 0.06)), 1));
        void door;
      }
    }
  }

  // ---- floor, foundation ----
  for (let x = -hw + 0.1; x < hw; x += 0.19) {
    const tint = new THREE.Color().setHSL(0.07, 0.3, 0.55 + r() * 0.25);
    parts.add('planks', box(0.18, 0.05, CABIN.d - 0.1, M(x, F - 0.02, 0), 1.2, tint));
  }
  // porch deck
  for (let x = PORCH.x0; x < PORCH.x1; x += 0.19) {
    const tint = new THREE.Color().setHSL(0.07, 0.25, 0.45 + r() * 0.3);
    parts.add('planks', box(0.18, 0.05, PORCH.z1 - PORCH.z0, M(x, F - 0.05, (PORCH.z0 + PORCH.z1) / 2, 0, (r() - 0.5) * 0.01), 1.2, tint));
  }
  // steps
  for (let s = 0; s < 3; s++) {
    const y = F - 0.18 - s * 0.18;
    parts.add('planks', box(1.6, 0.05, 0.34, M(0, y, PORCH.z1 + 0.18 + s * 0.32), 1.2));
    parts.add('darkwood', box(0.08, 0.2 + s * 0.18, 0.3, M(-0.75, y - 0.1 - s * 0.09, PORCH.z1 + 0.18 + s * 0.32), 1));
    parts.add('darkwood', box(0.08, 0.2 + s * 0.18, 0.3, M(0.75, y - 0.1 - s * 0.09, PORCH.z1 + 0.18 + s * 0.32), 1));
  }
  // stone piers under corners & porch
  const pierAt = (x: number, z: number, h: number) => {
    for (let k = 0; k < 3; k++) {
      const g = buildRock(400 + Math.floor(r() * 50), hi ? 2 : 1);
      g.applyMatrix4(new THREE.Matrix4().compose(new THREE.Vector3(x, CABIN.groundY - 0.2 + k * (h / 3), z), new THREE.Quaternion().setFromEuler(new THREE.Euler(0, r() * 6, 0)), new THREE.Vector3(0.32, 0.25, 0.32)));
      parts.add('stone', g);
    }
  };
  for (const x of [-hw, -hw / 3, hw / 3, hw]) for (const z of [-hd, 0, hd, PORCH.z1 - 0.1]) pierAt(x, z, F - CABIN.groundY);

  // porch posts + railing
  const postH = 2.35;
  for (const x of [PORCH.x0 + 0.1, -0.9, 0.9, PORCH.x1 - 0.1]) {
    parts.add('darkwood', box(0.14, postH, 0.14, M(x, F + postH / 2, PORCH.z1 - 0.1), 2));
  }
  for (const [x0, x1] of [[PORCH.x0 + 0.1, -0.9], [0.9, PORCH.x1 - 0.1]]) {
    const xc = (x0 + x1) / 2, w = x1 - x0;
    parts.add('darkwood', box(w, 0.08, 0.1, M(xc, F + 0.95, PORCH.z1 - 0.1), 2));
    parts.add('darkwood', box(w, 0.06, 0.06, M(xc, F + 0.45, PORCH.z1 - 0.1), 2));
    for (let x = x0 + 0.15; x < x1 - 0.05; x += 0.16) parts.add('darkwood', box(0.035, 0.9, 0.035, M(x, F + 0.5, PORCH.z1 - 0.1), 2));
    colliders.push({ x0, x1, z0: PORCH.z1 - 0.2, z1: PORCH.z1 });
  }
  for (const side of [-1, 1]) {
    const x = side < 0 ? PORCH.x0 + 0.1 : PORCH.x1 - 0.1;
    parts.add('darkwood', box(0.1, 0.08, PORCH.z1 - PORCH.z0, M(x, F + 0.95, (PORCH.z0 + PORCH.z1) / 2), 2));
    colliders.push({ x0: x - 0.1, x1: x + 0.1, z0: PORCH.z0, z1: PORCH.z1 });
  }
  // porch roof (lower pitch), planks + beam
  const wallTop = F + wallH;
  {
    const z0 = hd, z1 = PORCH.z1 + 0.35;
    const y0 = wallTop - 0.1, y1 = F + postH + 0.05;
    const ang = Math.atan2(y0 - y1, z1 - z0);
    const len = Math.hypot(z1 - z0, y0 - y1);
    for (let x = PORCH.x0 - 0.2; x < PORCH.x1 + 0.2; x += 0.25) {
      parts.add('planks', box(0.24, 0.04, len, M(x, (y0 + y1) / 2 + 0.05, (z0 + z1) / 2, 0, ang), 1.5, new THREE.Color(0.55, 0.5, 0.45)));
    }
    parts.add('darkwood', box(PORCH.x1 - PORCH.x0 + 0.3, 0.18, 0.16, M(0, y1 - 0.05, PORCH.z1 - 0.1), 2));
  }

  // ---- gables + roof ----
  const pitch = 0.62;
  const ridgeH = Math.tan(pitch) * (hd + 0.6);
  for (const side of [-1, 1]) {
    const x = side * (hw + 0.02);
    // vertical boards filling the gable triangle
    for (let z = -hd - 0.1; z < hd + 0.1; z += 0.2) {
      const h = Math.max(0.05, ridgeH * (1 - Math.abs(z) / (hd + 0.6)) - 0.1);
      const tint = new THREE.Color().setHSL(0.06, 0.2, 0.3 + r() * 0.2);
      parts.add('planks', box(0.05, h, 0.19, M(x, wallTop + h / 2 - 0.05, z), 1.5, tint));
    }
  }
  const roofLen = Math.hypot(hd + 0.6, ridgeH);
  const roofW = CABIN.w + 1.2;
  for (const side of [-1, 1]) {
    // sheathing
    const ang = side * pitch;
    const cz = side * (hd + 0.6) / 2, cy = wallTop + ridgeH / 2;
    parts.add('darkwood', box(roofW, 0.06, roofLen, M(0, cy, cz, 0, ang), 1));
    // rafter tails
    for (let x = -roofW / 2 + 0.2; x < roofW / 2; x += 0.6) parts.add('darkwood', box(0.08, 0.14, roofLen + 0.1, M(x, cy - 0.1, cz, 0, ang), 2));
    // shingle rows
    const rows = Math.floor(roofLen / 0.17);
    for (let i = 0; i < rows; i++) {
      const t = (i + 0.5) / rows;
      const along = (1 - t) * roofLen - roofLen / 2; // from eave to ridge
      const zz = cz + side * along * Math.cos(pitch) * -1;
      const yy = cy + along * Math.sin(pitch) + 0.06;
      let x = -roofW / 2 + r() * 0.15;
      while (x < roofW / 2) {
        const w = 0.18 + r() * 0.2;
        const tint = new THREE.Color().setHSL(0.08, 0.12, 0.18 + r() * 0.12);
        const m = M(Math.min(x + w / 2, roofW / 2 - w / 2), yy, zz, (r() - 0.5) * 0.04, ang + side * 0.04, (r() - 0.5) * 0.02);
        parts.add('planks', box(w - 0.015, 0.025, 0.32, m, 2, tint));
        x += w;
      }
    }
  }
  // ridge cap
  parts.add('darkwood', box(roofW, 0.12, 0.25, M(0, wallTop + ridgeH + 0.06, 0), 2));

  // ---- chimney (west wall, stacked stones) ----
  {
    const cx = -hw - 0.75, cz = -0.9;
    const top = wallTop + ridgeH + 0.8;
    for (let y = CABIN.groundY - 0.1; y < top; y += 0.22) {
      for (let k = 0; k < 4; k++) {
        const ox = (k % 2) * 0.42 - 0.21 + (r() - 0.5) * 0.04, oz = Math.floor(k / 2) * 0.42 - 0.21 + (r() - 0.5) * 0.04;
        const g = buildRock(500 + Math.floor(r() * 40), hi ? 2 : 0);
        g.applyMatrix4(new THREE.Matrix4().compose(new THREE.Vector3(cx + ox, y, cz + oz), new THREE.Quaternion().setFromEuler(new THREE.Euler(0, r() * 6, 0)), new THREE.Vector3(0.24, 0.2, 0.24)));
        parts.add('stone', g);
      }
    }
    colliders.push({ x0: cx - 0.5, x1: cx + 0.5, z0: cz - 0.5, z1: cz + 0.5 });
  }

  // ---- interior ----
  const lampPos = new THREE.Vector3(-2.42, F + 0.91, 2.05);
  // table by the front window
  const tx = -1.9, tz = 1.95;
  parts.add('planks', box(1.4, 0.05, 0.8, M(tx, F + 0.76, tz), 1.5));
  for (const [dx, dz] of [[-0.62, -0.33], [0.62, -0.33], [-0.62, 0.33], [0.62, 0.33]]) parts.add('darkwood', box(0.06, 0.74, 0.06, M(tx + dx, F + 0.37, tz + dz), 2));
  colliders.push({ x0: tx - 0.75, x1: tx + 0.75, z0: tz - 0.45, z1: tz + 0.45 });
  // typewriter
  {
    const by = F + 0.79, bx = tx + 0.15, bz = tz - 0.05;
    parts.add('metal', box(0.42, 0.1, 0.32, M(bx, by + 0.05, bz), 1));
    parts.add('metal', box(0.46, 0.07, 0.08, M(bx, by + 0.15, bz - 0.1), 1)); // platen
    for (let row = 0; row < 4; row++)
      for (let k = 0; k < 10; k++) {
        const g = new THREE.CylinderGeometry(0.011, 0.011, 0.02, hi ? 10 : 5);
        g.applyMatrix4(M(bx - 0.16 + k * 0.035 + row * 0.008, by + 0.1 + row * 0.012, bz + 0.13 - row * 0.03));
        parts.add('paper', g);
      }
    parts.add('paper', box(0.2, 0.002, 0.28, M(bx, by + 0.22, bz - 0.12, 0, 1.3), 1));
    // stack of manuscript pages
    for (let k = 0; k < 6; k++) parts.add('paper', box(0.21, 0.004, 0.29, M(tx - 0.12 + (r() - 0.5) * 0.02, by + 0.003 + k * 0.004, tz + 0.22, (r() - 0.5) * 0.1), 1));
  }
  // lantern
  {
    const g = new THREE.CylinderGeometry(0.07, 0.07, 0.16, hi ? 20 : 8, 1, true);
    g.applyMatrix4(M(lampPos.x, lampPos.y, lampPos.z));
    parts.add('lampglass', g);
    const base = new THREE.CylinderGeometry(0.085, 0.09, 0.04, 16);
    base.applyMatrix4(M(lampPos.x, F + 0.81, lampPos.z));
    parts.add('metal', base);
    const cap = new THREE.ConeGeometry(0.08, 0.07, 16);
    cap.applyMatrix4(M(lampPos.x, lampPos.y + 0.12, lampPos.z));
    parts.add('metal', cap);
    const handle = new THREE.TorusGeometry(0.06, 0.006, 6, 20, Math.PI);
    handle.applyMatrix4(M(lampPos.x, lampPos.y + 0.15, lampPos.z));
    parts.add('metal', handle);
  }
  // chair
  {
    const cx = -1.9, cz = 1.2;
    parts.add('planks', box(0.45, 0.04, 0.45, M(cx, F + 0.45, cz), 2));
    for (const [dx, dz] of [[-0.2, -0.2], [0.2, -0.2], [-0.2, 0.2], [0.2, 0.2]]) parts.add('darkwood', box(0.04, 0.45, 0.04, M(cx + dx, F + 0.22, cz + dz), 2));
    for (const dx of [-0.2, 0.2]) parts.add('darkwood', box(0.04, 0.55, 0.04, M(cx + dx, F + 0.72, cz - 0.2), 2));
    for (let k = 0; k < 3; k++) parts.add('darkwood', box(0.42, 0.05, 0.03, M(cx, F + 0.62 + k * 0.15, cz - 0.21), 2));
  }
  // bed (back-east corner)
  {
    const bx = 2.3, bz = -1.6;
    parts.add('darkwood', box(1.0, 0.3, 2.0, M(bx, F + 0.2, bz), 2));
    parts.add('darkwood', box(1.05, 0.8, 0.08, M(bx, F + 0.4, bz - 1.0), 2));
    const mattress = new THREE.BoxGeometry(0.9, 0.16, 1.9, 6, 2, 12);
    const mp = mattress.attributes.position;
    for (let i = 0; i < mp.count; i++) mp.setY(i, mp.getY(i) + 0.02 * Math.sin(mp.getX(i) * 9) * Math.cos(mp.getZ(i) * 5));
    mattress.computeVertexNormals();
    mattress.applyMatrix4(M(bx, F + 0.43, bz));
    parts.add('blanket', mattress);
    const pillow = new THREE.SphereGeometry(0.2, 16, 10);
    pillow.applyMatrix4(new THREE.Matrix4().compose(new THREE.Vector3(bx, F + 0.56, bz - 0.7), new THREE.Quaternion(), new THREE.Vector3(1.6, 0.4, 0.9)));
    parts.add('paper', pillow);
    colliders.push({ x0: bx - 0.55, x1: bx + 0.55, z0: bz - 1.05, z1: bz + 1.0 });
  }
  // shelf + books (west wall)
  {
    const sx = -hw + 0.3, sz = -1.6;
    for (let k = 0; k < 3; k++) {
      const y = F + 0.9 + k * 0.45;
      parts.add('planks', box(0.28, 0.03, 1.4, M(sx, y, sz), 2));
      let z = sz - 0.65;
      while (z < sz + 0.62) {
        const t = 0.03 + r() * 0.05, h = 0.2 + r() * 0.12;
        const col = new THREE.Color().setHSL(r(), 0.4 + r() * 0.3, 0.15 + r() * 0.2);
        parts.add('books', box(0.2, h, t, M(sx, y + h / 2 + 0.015, z + t / 2, 0, 0, r() < 0.1 ? 0.2 : 0), 3, col));
        z += t + 0.005;
      }
    }
    for (const dz of [-0.7, 0.7]) parts.add('darkwood', box(0.28, 1.4, 0.03, M(sx, F + 1.2, sz + dz), 2));
    colliders.push({ x0: sx - 0.2, x1: sx + 0.2, z0: sz - 0.75, z1: sz + 0.75 });
  }
  // stove (back west corner) + pipe through roof
  {
    const sx = -2.6, sz = -2.0;
    const body = new THREE.CylinderGeometry(0.32, 0.34, 0.75, hi ? 28 : 10);
    body.applyMatrix4(M(sx, F + 0.5, sz));
    parts.add('metal', body);
    const pipe = new THREE.CylinderGeometry(0.08, 0.08, wallH + ridgeH * 0.4, 14);
    pipe.applyMatrix4(M(sx, F + 0.85 + (wallH + ridgeH * 0.4) / 2, sz));
    parts.add('metal', pipe);
    for (const [dx, dz] of [[-0.22, -0.22], [0.22, -0.22], [-0.22, 0.22], [0.22, 0.22]]) parts.add('metal', box(0.05, 0.14, 0.05, M(sx + dx, F + 0.07, sz + dz), 1));
    colliders.push({ x0: sx - 0.4, x1: sx + 0.4, z0: sz - 0.4, z1: sz + 0.4 });
    // firewood pile
    for (let k = 0; k < 9; k++) {
      const g = new GeoBuilder();
      const y = F + 0.08 + Math.floor(k / 3) * 0.14;
      const z = sz + 0.65 + (k % 3) * 0.15;
      g.tube([new THREE.Vector3(sx - 0.25, y, z), new THREE.Vector3(sx + 0.25, y, z)], [0.07, 0.07], 8, { cap: true, uScale: 1, vScale: 1 });
      parts.add('logs', g.build());
    }
  }
  // rug
  {
    const g = new THREE.PlaneGeometry(2.0, 1.4);
    g.rotateX(-Math.PI / 2);
    g.applyMatrix4(M(0.1, F + 0.008, -0.2));
    parts.add('rug', g);
  }
  // bottles on the window sill / table
  for (let k = 0; k < 3; k++) {
    const g = new THREE.LatheGeometry([new THREE.Vector2(0, 0), new THREE.Vector2(0.035, 0), new THREE.Vector2(0.035, 0.16), new THREE.Vector2(0.012, 0.22), new THREE.Vector2(0.012, 0.26), new THREE.Vector2(0, 0.26)], hi ? 16 : 6);
    g.applyMatrix4(M(tx + 0.55 - k * 0.08, F + 0.785, tz + 0.25));
    parts.add('glass', g);
  }

  // ---- wall colliders (outer shell), door gap on the front wall ----
  const t = 0.22;
  colliders.push({ x0: -hw - t, x1: hw + t, z0: -hd - t, z1: -hd + t }); // back
  colliders.push({ x0: -hw - t, x1: -hw + t, z0: -hd, z1: hd }); // west
  colliders.push({ x0: hw - t, x1: hw + t, z0: -hd, z1: hd }); // east
  colliders.push({ x0: -hw - t, x1: 0.3, z0: hd - t, z1: hd + t }); // front left of door
  colliders.push({ x0: 1.35, x1: hw + t, z0: hd - t, z1: hd + t }); // front right of door

  // ---- build meshes ----
  const group = new THREE.Group();
  let triangles = 0;
  for (const [key, list] of parts.map) {
    const g = mergeGeometries(list, false)!;
    g.computeBoundingSphere();
    triangles += g.attributes.position.count / 3;
    const mesh = new THREE.Mesh(g, mats[key]);
    mesh.name = 'cabin-' + key;
    const transparent = key === 'glass';
    mesh.castShadow = !transparent && key !== 'lampglass';
    mesh.receiveShadow = true;
    mesh.layers.enable(1); // moon shadow
    mesh.layers.enable(3); // lamp shadow
    if (transparent) mesh.renderOrder = 2;
    group.add(mesh);
  }

  const windows: CabinBuild['windows'] = [];
  for (const wall of walls)
    for (const o of wall.openings) {
      const uc = (o.u0 + o.u1) / 2;
      const isDoor = o.y0 < 0;
      const yc = F + (isDoor ? 1.05 : (o.y0 + o.y1) / 2);
      const p = wall.axis === 'x' ? new THREE.Vector3(uc, yc, wall.fixed) : new THREE.Vector3(wall.fixed, yc, uc);
      windows.push({ pos: p, dir: wall.outward.clone(), size: new THREE.Vector2(o.u1 - o.u0, isDoor ? 2.1 : o.y1 - o.y0) });
    }
  return { group, colliders, lampPos, windows, triangles };
}
