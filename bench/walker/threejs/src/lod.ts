import * as THREE from 'three';

export interface LodPart {
  geometry: THREE.BufferGeometry;
  material: THREE.Material;
  castShadow?: boolean;
}

export interface LodLevel {
  maxDist: number;
  parts: LodPart[];
}

/**
 * CPU-driven instanced LOD: each frame instances are frustum-culled and bucketed by distance
 * into one InstancedMesh per (level, part). Also owns a static "moon shadow proxy" mesh on layer 1.
 */
export class LodGroup {
  readonly object = new THREE.Group();
  readonly matrices: Float32Array;
  readonly centers: Float32Array; // xyz + radius
  readonly count: number;
  levels: { maxDist2: number; meshes: THREE.InstancedMesh[] }[] = [];
  private tmpSphere = new THREE.Sphere();
  private proxies: THREE.InstancedMesh[] = [];
  sourceTrianglesPerInstance = 0;
  levelCounts: number[] = [];

  constructor(public name: string, levels: LodLevel[], matrices: THREE.Matrix4[], boundCenterY: number, boundRadius: number, shadowLevel: number | null) {
    this.count = matrices.length;
    this.matrices = new Float32Array(this.count * 16);
    this.centers = new Float32Array(this.count * 4);
    const p = new THREE.Vector3(), q = new THREE.Quaternion(), s = new THREE.Vector3();
    matrices.forEach((m, i) => {
      m.toArray(this.matrices, i * 16);
      m.decompose(p, q, s);
      this.centers[i * 4] = p.x;
      this.centers[i * 4 + 1] = p.y + boundCenterY * s.y;
      this.centers[i * 4 + 2] = p.z;
      this.centers[i * 4 + 3] = boundRadius * Math.max(s.x, s.y, s.z);
    });
    for (const part of levels[0].parts) this.sourceTrianglesPerInstance += (part.geometry.index ? part.geometry.index.count : part.geometry.attributes.position.count) / 3;
    for (const lv of levels) {
      const meshes = lv.parts.map((part) => {
        const im = new THREE.InstancedMesh(part.geometry, part.material, this.count);
        im.instanceMatrix.setUsage(THREE.DynamicDrawUsage);
        im.count = 0;
        im.frustumCulled = false;
        im.castShadow = part.castShadow ?? true;
        im.receiveShadow = true;
        im.name = `${name}-lod`;
        this.object.add(im);
        return im;
      });
      this.levels.push({ maxDist2: lv.maxDist * lv.maxDist, meshes });
      this.levelCounts.push(0);
    }
    if (shadowLevel !== null) {
      for (const part of levels[shadowLevel].parts) {
        if (part.castShadow === false) continue;
        const im = new THREE.InstancedMesh(part.geometry, part.material, this.count);
        im.count = 0;
        im.frustumCulled = false;
        this.proxies.push(im);
        im.castShadow = true;
        im.layers.set(1); // only the moon shadow camera sees layer 1
        im.name = `${name}-moonproxy`;
        this.object.add(im);
      }
    }
  }

  /** Fill moon-shadow proxies with instances inside the (square) shadow box. */
  updateShadowProxies(cx: number, cz: number, half: number) {
    if (!this.proxies.length) return;
    let n = 0;
    const c = this.centers;
    const arr = this.proxies[0].instanceMatrix.array as Float32Array;
    for (let i = 0; i < this.count; i++) {
      const r = c[i * 4 + 3];
      if (Math.abs(c[i * 4] - cx) > half + r || Math.abs(c[i * 4 + 2] - cz) > half + r) continue;
      arr.set(this.matrices.subarray(i * 16, i * 16 + 16), n * 16);
      n++;
    }
    for (const p of this.proxies) {
      if (p !== this.proxies[0]) (p.instanceMatrix.array as Float32Array).set(arr.subarray(0, n * 16));
      p.count = n;
      p.instanceMatrix.needsUpdate = true;
    }
  }

  update(camPos: THREE.Vector3, frustum: THREE.Frustum, distScale: number) {
    const L = this.levels.length;
    const counts = this.levelCounts;
    for (let l = 0; l < L; l++) counts[l] = 0;
    const s2 = distScale * distScale;
    const c = this.centers, mats = this.matrices;
    const sph = this.tmpSphere;
    const last = this.levels[L - 1].maxDist2 * s2;
    for (let i = 0; i < this.count; i++) {
      const dx = c[i * 4] - camPos.x, dy = c[i * 4 + 1] - camPos.y, dz = c[i * 4 + 2] - camPos.z;
      const rad = c[i * 4 + 3];
      const d2 = dx * dx + dy * dy + dz * dz;
      if (d2 > last + rad * rad * 4) continue;
      sph.center.set(c[i * 4], c[i * 4 + 1], c[i * 4 + 2]);
      sph.radius = rad;
      // keep near objects regardless of frustum (flashlight shadow behind/beside the view)
      if (d2 > 36 && !frustum.intersectsSphere(sph)) continue;
      let l = 0;
      // distance minus radius so big objects switch later
      const dd = Math.max(0, Math.sqrt(d2) - rad * 0.5);
      const dd2 = dd * dd;
      while (l < L - 1 && dd2 > this.levels[l].maxDist2 * s2) l++;
      const lv = this.levels[l];
      const n = counts[l]++;
      for (const m of lv.meshes) (m.instanceMatrix.array as Float32Array).set(mats.subarray(i * 16, i * 16 + 16), n * 16);
    }
    for (let l = 0; l < L; l++) {
      for (const m of this.levels[l].meshes) {
        m.count = counts[l];
        m.instanceMatrix.clearUpdateRanges();
        if (counts[l] > 0) {
          m.instanceMatrix.addUpdateRange(0, counts[l] * 16);
          m.instanceMatrix.needsUpdate = true;
        }
      }
    }
  }
}
