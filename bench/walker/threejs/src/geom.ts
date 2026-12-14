import * as THREE from 'three';

const _v = new THREE.Vector3();

/** Tiny mesh builder: positions/normals/uvs/indices with helpers for tubes and bent cards. */
export class GeoBuilder {
  pos: number[] = [];
  nrm: number[] = [];
  uv: number[] = [];
  idx: number[] = [];
  extra: number[] = []; // per-vertex "sway" weight (0 = rigid)

  get vertCount() {
    return this.pos.length / 3;
  }

  vert(p: THREE.Vector3, n: THREE.Vector3, u: number, v: number, sway = 0) {
    this.pos.push(p.x, p.y, p.z);
    this.nrm.push(n.x, n.y, n.z);
    this.uv.push(u, v);
    this.extra.push(sway);
    return this.vertCount - 1;
  }

  tri(a: number, b: number, c: number) {
    this.idx.push(a, b, c);
  }

  /** Tube along a polyline. radii per point. */
  tube(
    pts: THREE.Vector3[],
    radii: number[],
    radial: number,
    opts: { uScale?: number; vScale?: number; sway?: (i: number) => number; disp?: (p: THREE.Vector3, a: number, t: number) => number; cap?: boolean } = {},
  ) {
    const uScale = opts.uScale ?? 1;
    const vScale = opts.vScale ?? 1;
    const base = this.vertCount;
    const tangent = new THREE.Vector3();
    let normal = new THREE.Vector3();
    const binormal = new THREE.Vector3();
    let vAcc = 0;
    // initial frame
    tangent.subVectors(pts[1], pts[0]).normalize();
    normal.set(1, 0, 0);
    if (Math.abs(tangent.dot(normal)) > 0.9) normal.set(0, 0, 1);
    normal.sub(_v.copy(tangent).multiplyScalar(tangent.dot(normal))).normalize();
    for (let i = 0; i < pts.length; i++) {
      if (i > 0) vAcc += pts[i].distanceTo(pts[i - 1]);
      if (i < pts.length - 1) tangent.subVectors(pts[i + 1], pts[i]).normalize();
      // parallel transport
      normal.sub(_v.copy(tangent).multiplyScalar(tangent.dot(normal))).normalize();
      binormal.crossVectors(tangent, normal);
      const t = i / (pts.length - 1);
      const sway = opts.sway ? opts.sway(i) : 0;
      for (let j = 0; j <= radial; j++) {
        const a = (j / radial) * Math.PI * 2;
        const c = Math.cos(a), s = Math.sin(a);
        const n = new THREE.Vector3().copy(normal).multiplyScalar(c).addScaledVector(binormal, s);
        let r = radii[i];
        if (opts.disp) r *= opts.disp(pts[i], a, t);
        const p = new THREE.Vector3().copy(pts[i]).addScaledVector(n, r);
        this.vert(p, n, (j / radial) * uScale, vAcc * vScale, sway);
      }
    }
    const ring = radial + 1;
    for (let i = 0; i < pts.length - 1; i++) {
      for (let j = 0; j < radial; j++) {
        const a = base + i * ring + j;
        const b = a + ring;
        // outward-facing winding: (dTheta x dT) points along the ring normal
        this.tri(a, a + 1, b);
        this.tri(a + 1, b + 1, b);
      }
    }
    if (opts.cap) {
      // flat end caps with "tree ring" UV centred at (0.5,0.5)+offset into second half of texture
      for (const end of [0, pts.length - 1]) {
        const dir = end === 0 ? -1 : 1;
        const t2 = new THREE.Vector3().subVectors(pts[Math.min(end + (dir < 0 ? 1 : 0), pts.length - 1)], pts[Math.max(end - (dir > 0 ? 1 : 0), 0)]).normalize().multiplyScalar(dir);
        const c = this.vert(pts[end], t2, 0.5, 0.5, 0);
        const first = this.vertCount;
        for (let j = 0; j <= radial; j++) {
          const vi = base + end * ring + j;
          const p = new THREE.Vector3(this.pos[vi * 3], this.pos[vi * 3 + 1], this.pos[vi * 3 + 2]);
          const a = (j / radial) * Math.PI * 2;
          this.vert(p, t2, 0.5 + 0.5 * Math.cos(a), 0.5 + 0.5 * Math.sin(a), 0);
        }
        for (let j = 0; j < radial; j++) {
          if (dir > 0) this.tri(c, first + j, first + j + 1);
          else this.tri(c, first + j + 1, first + j);
        }
      }
    }
  }

  /**
   * A bent card: origin at base-centre, extends `len` along `along`, `width` across `side`.
   * Bend pulls the tip towards `-up` quadratically. `nOverride` gives a fake (rounded) normal.
   */
  card(
    origin: THREE.Vector3,
    along: THREE.Vector3,
    side: THREE.Vector3,
    len: number,
    width: number,
    segL: number,
    segW: number,
    bend: number,
    uv: [number, number, number, number],
    normalFn: (p: THREE.Vector3) => THREE.Vector3,
    swayFn: (p: THREE.Vector3) => number,
  ) {
    const up = new THREE.Vector3().crossVectors(side, along).normalize();
    const base = this.vertCount;
    const p = new THREE.Vector3();
    for (let i = 0; i <= segL; i++) {
      const t = i / segL;
      for (let j = 0; j <= segW; j++) {
        const s = j / segW - 0.5;
        p.copy(origin)
          .addScaledVector(along, t * len)
          .addScaledVector(side, s * width)
          .addScaledVector(up, -bend * t * t * len + Math.abs(s) * width * 0.25);
        const n = normalFn(p);
        this.vert(p, n, uv[0] + (s + 0.5) * (uv[2] - uv[0]), uv[1] + t * (uv[3] - uv[1]), swayFn(p));
      }
    }
    const row = segW + 1;
    for (let i = 0; i < segL; i++) {
      for (let j = 0; j < segW; j++) {
        const a = base + i * row + j;
        this.tri(a, a + row, a + 1);
        this.tri(a + 1, a + row, a + row + 1);
      }
    }
  }

  build(withSway = false): THREE.BufferGeometry {
    const g = new THREE.BufferGeometry();
    g.setAttribute('position', new THREE.Float32BufferAttribute(this.pos, 3));
    g.setAttribute('normal', new THREE.Float32BufferAttribute(this.nrm, 3));
    g.setAttribute('uv', new THREE.Float32BufferAttribute(this.uv, 2));
    if (withSway) g.setAttribute('sway', new THREE.Float32BufferAttribute(this.extra, 1));
    const n = this.vertCount;
    g.setIndex(n > 65535 ? new THREE.Uint32BufferAttribute(this.idx, 1) : new THREE.Uint16BufferAttribute(this.idx, 1));
    g.computeBoundingSphere();
    g.computeBoundingBox();
    return g;
  }
}

export function triCount(g: THREE.BufferGeometry) {
  return g.index ? g.index.count / 3 : g.attributes.position.count / 3;
}
