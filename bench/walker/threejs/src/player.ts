import * as THREE from 'three';
import { CABIN, PORCH, PLAY_RADIUS, WATER_Y, terrainHeight } from './world';
import type { Box2 } from './cabin';

const RADIUS = 0.32;
const EYE = 1.68;

/** Static colliders: circles in a uniform hash grid + axis-aligned boxes. */
export class Collision {
  private cell = 4;
  private grid = new Map<number, number[]>();
  circles: number[] = []; // x, z, r triples
  boxes: Box2[] = [];

  private key(i: number, j: number) {
    return (i + 1000) * 4000 + (j + 1000);
  }

  addCircle(x: number, z: number, r: number) {
    const id = this.circles.length / 3;
    this.circles.push(x, z, r);
    const i0 = Math.floor((x - r) / this.cell), i1 = Math.floor((x + r) / this.cell);
    const j0 = Math.floor((z - r) / this.cell), j1 = Math.floor((z + r) / this.cell);
    for (let i = i0; i <= i1; i++)
      for (let j = j0; j <= j1; j++) {
        const k = this.key(i, j);
        if (!this.grid.has(k)) this.grid.set(k, []);
        this.grid.get(k)!.push(id);
      }
  }

  /** push point (x,z) out of all colliders; returns adjusted pos */
  resolve(p: THREE.Vector2) {
    for (let iter = 0; iter < 3; iter++) {
      const i = Math.floor(p.x / this.cell), j = Math.floor(p.y / this.cell);
      for (let di = -1; di <= 1; di++)
        for (let dj = -1; dj <= 1; dj++) {
          const list = this.grid.get(this.key(i + di, j + dj));
          if (!list) continue;
          for (const id of list) {
            const cx = this.circles[id * 3], cz = this.circles[id * 3 + 1], cr = this.circles[id * 3 + 2] + RADIUS;
            const dx = p.x - cx, dz = p.y - cz;
            const d2 = dx * dx + dz * dz;
            if (d2 < cr * cr && d2 > 1e-8) {
              const d = Math.sqrt(d2);
              p.x = cx + (dx / d) * cr;
              p.y = cz + (dz / d) * cr;
            }
          }
        }
      for (const b of this.boxes) {
        const qx = Math.max(b.x0, Math.min(p.x, b.x1)), qz = Math.max(b.z0, Math.min(p.y, b.z1));
        const dx = p.x - qx, dz = p.y - qz;
        const d2 = dx * dx + dz * dz;
        if (d2 < RADIUS * RADIUS) {
          if (d2 > 1e-8) {
            const d = Math.sqrt(d2);
            p.x = qx + (dx / d) * RADIUS;
            p.y = qz + (dz / d) * RADIUS;
          } else {
            // centre inside box: push along smallest axis
            const l = p.x - b.x0, r = b.x1 - p.x, f = p.y - b.z0, k = b.z1 - p.y;
            const m = Math.min(l, r, f, k);
            if (m === l) p.x = b.x0 - RADIUS;
            else if (m === r) p.x = b.x1 + RADIUS;
            else if (m === f) p.y = b.z0 - RADIUS;
            else p.y = b.z1 + RADIUS;
          }
        }
      }
    }
    return p;
  }
}

/** Walkable floor height at (x,z): terrain, cabin floor, porch, steps. */
export function floorHeight(x: number, z: number) {
  const lx = x - CABIN.x, lz = z - CABIN.z;
  const inX = Math.abs(lx) < CABIN.w / 2 + 0.25;
  if (inX && lz > -CABIN.d / 2 - 0.1 && lz < PORCH.z1) return CABIN.floorY;
  if (Math.abs(lx) < 0.85 && lz >= PORCH.z1 && lz < PORCH.z1 + 1.1) {
    const t = (lz - PORCH.z1) / 1.1;
    return Math.max(terrainHeight(x, z), CABIN.floorY - t * (CABIN.floorY - CABIN.groundY));
  }
  return terrainHeight(x, z);
}

function isBlockedByWater(x: number, z: number) {
  return terrainHeight(x, z) < WATER_Y + 0.22 && floorHeight(x, z) < WATER_Y + 0.22;
}

export interface InputState {
  move: THREE.Vector2; // x = strafe, y = forward, magnitude <= 1
  run: boolean;
  lookDX: number;
  lookDY: number;
}

export class Player {
  pos = new THREE.Vector3();
  yaw = 0;
  pitch = 0;
  private eyeY = 0;
  private bob = 0;
  stepDist = 0;
  speed = 0;
  onWood = false;
  onStep: (wood: boolean, run: boolean) => void = () => {};

  constructor(public camera: THREE.PerspectiveCamera, public col: Collision) {}

  spawn(x: number, z: number, yaw: number) {
    this.pos.set(x, floorHeight(x, z), z);
    this.eyeY = this.pos.y + EYE;
    this.yaw = yaw;
  }

  update(dt: number, inp: InputState) {
    this.yaw -= inp.lookDX;
    this.pitch = THREE.MathUtils.clamp(this.pitch - inp.lookDY, -1.35, 1.35);
    const maxSpeed = inp.run ? 5.2 : 2.3;
    const m = inp.move;
    const len = Math.min(1, m.length());
    const target = len * maxSpeed;
    this.speed += (target - this.speed) * Math.min(1, dt * 8);
    if (len > 0.01) {
      const fx = -Math.sin(this.yaw), fz = -Math.cos(this.yaw);
      const rx = Math.cos(this.yaw), rz = -Math.sin(this.yaw);
      const dirx = (fx * m.y + rx * m.x) / Math.max(len, 1e-3);
      const dirz = (fz * m.y + rz * m.x) / Math.max(len, 1e-3);
      const step = this.speed * dt;
      // move in sub-steps to avoid tunnelling
      const n = Math.ceil(step / 0.15);
      for (let i = 0; i < n; i++) {
        const nx = this.pos.x + (dirx * step) / n, nz = this.pos.z + (dirz * step) / n;
        const p = this.col.resolve(new THREE.Vector2(nx, nz));
        // water & world bounds: try full move, then axis-separated slide
        const ok = (x: number, z: number) => !isBlockedByWater(x, z) && Math.hypot(x, z) < PLAY_RADIUS;
        if (ok(p.x, p.y)) {
          this.pos.x = p.x;
          this.pos.z = p.y;
        } else if (ok(p.x, this.pos.z)) this.pos.x = p.x;
        else if (ok(this.pos.x, p.y)) this.pos.z = p.y;
      }
      this.stepDist += step;
      const stride = inp.run ? 0.95 : 0.72;
      if (this.stepDist > stride) {
        this.stepDist = 0;
        this.onStep(this.onWood, inp.run);
      }
    }
    const fh = floorHeight(this.pos.x, this.pos.z);
    this.onWood = fh === CABIN.floorY || (Math.abs(this.pos.x) < 0.85 && this.pos.z > PORCH.z1 && this.pos.z < PORCH.z1 + 1.1);
    this.pos.y = fh;
    const targetEye = fh + EYE;
    this.eyeY += (targetEye - this.eyeY) * Math.min(1, dt * 12);
    this.bob += dt * this.speed * 2.3;
    const bobAmt = Math.min(1, this.speed / 2.3) * 0.035;
    this.camera.position.set(this.pos.x, this.eyeY + Math.sin(this.bob * 2) * bobAmt, this.pos.z);
    this.camera.rotation.set(this.pitch, this.yaw, Math.sin(this.bob) * bobAmt * 0.15, 'YXZ');
  }
}
