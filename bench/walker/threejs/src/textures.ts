import * as THREE from 'three';
import { mulberry32, noise2 } from './noise';

function canvas(w: number, h: number) {
  const c = document.createElement('canvas');
  c.width = w;
  c.height = h;
  return [c, c.getContext('2d')!] as const;
}

function toTex(c: HTMLCanvasElement, srgb = true, repeat = false) {
  const t = new THREE.CanvasTexture(c);
  t.colorSpace = srgb ? THREE.SRGBColorSpace : THREE.NoColorSpace;
  t.anisotropy = 4;
  if (repeat) t.wrapS = t.wrapT = THREE.RepeatWrapping;
  t.needsUpdate = true;
  return t;
}

/** Conifer frond (twig along +V, needles to both sides), RGBA with alpha cut-out. */
export function makeFrondTexture(size = 256) {
  const [c, g] = canvas(size, size * 2);
  const r = mulberry32(7);
  const W = size, H = size * 2;
  g.clearRect(0, 0, W, H);
  g.lineCap = 'round';
  const twig = (x0: number, y0: number, x1: number, y1: number, nlen: number, density: number) => {
    const len = Math.hypot(x1 - x0, y1 - y0);
    const dx = (x1 - x0) / len, dy = (y1 - y0) / len;
    g.strokeStyle = '#3a2a1a';
    g.lineWidth = 2;
    g.beginPath();
    g.moveTo(x0, y0);
    g.lineTo(x1, y1);
    g.stroke();
    const n = Math.floor(len * density);
    for (let i = 0; i < n; i++) {
      const t = i / n;
      const px = x0 + (x1 - x0) * t, py = y0 + (y1 - y0) * t;
      const taper = 0.55 + 0.45 * Math.sin(Math.PI * Math.min(1, t * 1.15));
      for (const side of [-1, 1]) {
        const ang = side * (0.9 + r() * 0.5);
        const ca = Math.cos(ang), sa = Math.sin(ang);
        const nx = dx * ca - dy * sa, ny = dx * sa + dy * ca;
        const L = nlen * taper * (0.7 + r() * 0.5);
        const gC = 50 + r() * 45, rC = 22 + r() * 25, bC = 20 + r() * 18;
        g.strokeStyle = `rgb(${rC | 0},${gC | 0},${bC | 0})`;
        g.lineWidth = 1.6 + r() * 1.4;
        g.beginPath();
        g.moveTo(px, py);
        g.lineTo(px + nx * L, py + ny * L);
        g.stroke();
      }
    }
  };
  // main twig bottom -> top
  twig(W * 0.5, H * 0.98, W * 0.5, H * 0.04, W * 0.16, 0.55);
  // side twiglets
  for (let i = 0; i < 9; i++) {
    const t = 0.12 + i * 0.09;
    const y = H * (0.98 - t * 0.92);
    const side = i % 2 ? 1 : -1;
    const len = W * (0.38 - t * 0.22);
    twig(W * 0.5, y, W * 0.5 + side * len * 0.85, y - len * 0.75, W * 0.11, 0.6);
  }
  const t = toTex(c);
  t.generateMipmaps = true;
  t.minFilter = THREE.LinearMipmapLinearFilter;
  return t;
}

/** Dense needle mass for far-LOD crown cards (high alpha coverage, survives mipmapping). */
export function makeCrownTexture(size = 128) {
  const [c, g] = canvas(size, size * 2);
  const r = mulberry32(11);
  const W = size, H = size * 2;
  g.lineCap = 'round';
  for (let i = 0; i < 2600; i++) {
    const v = r();
    const half = W * 0.48 * (0.35 + 0.65 * Math.sin(Math.PI * Math.min(1, v * 1.05)));
    const x = W / 2 + (r() * 2 - 1) * half, y = H * (1 - v);
    const a = r() * Math.PI * 2, L = 4 + r() * 7;
    g.strokeStyle = `rgb(${(20 + r() * 25) | 0},${(45 + r() * 40) | 0},${(18 + r() * 18) | 0})`;
    g.lineWidth = 1.5 + r() * 1.5;
    g.beginPath();
    g.moveTo(x, y);
    g.lineTo(x + Math.cos(a) * L, y + Math.sin(a) * L);
    g.stroke();
  }
  const t = toTex(c);
  t.minFilter = THREE.LinearMipmapLinearFilter;
  return t;
}

/** Fern frond: leaflets on a curved rachis. */
export function makeFernTexture(size = 256) {
  const [c, g] = canvas(size, size * 2);
  const r = mulberry32(21);
  const W = size, H = size * 2;
  g.lineCap = 'round';
  g.strokeStyle = '#2e3a18';
  g.lineWidth = 3;
  g.beginPath();
  g.moveTo(W / 2, H);
  g.lineTo(W / 2, 4);
  g.stroke();
  for (let i = 0; i < 34; i++) {
    const t = i / 34;
    const y = H * (0.97 - t * 0.93);
    const L = W * 0.46 * Math.sin(Math.PI * (0.1 + t * 0.85)) * (1 - t * 0.3);
    for (const s of [-1, 1]) {
      const col = `rgb(${(35 + r() * 25) | 0},${(70 + r() * 40) | 0},${(25 + r() * 15) | 0})`;
      g.fillStyle = col;
      g.beginPath();
      g.moveTo(W / 2, y);
      g.quadraticCurveTo(W / 2 + s * L * 0.5, y - 10, W / 2 + s * L, y - L * 0.25);
      g.quadraticCurveTo(W / 2 + s * L * 0.5, y + 4, W / 2, y + 5);
      g.fill();
    }
  }
  const t = toTex(c);
  t.minFilter = THREE.LinearMipmapLinearFilter;
  return t;
}

/** Flashlight cookie: hot centre, faint outer ring, a few lens imperfections. */
export function makeCookieTexture(size = 256) {
  const [c, g] = canvas(size, size);
  const id = g.createImageData(size, size);
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const u = (x / size) * 2 - 1, v = (y / size) * 2 - 1;
      const d = Math.hypot(u, v);
      let I = 0.55 + Math.exp(-d * d * 5) * 0.45 + 0.2 * Math.exp(-Math.pow((d - 0.7) / 0.05, 2));
      I *= 0.92 + 0.08 * noise2(u * 6, v * 6);
      I *= 1 - THREE.MathUtils.smoothstep(d, 0.88, 1.0);
      I = Math.min(1, I);
      const b = Math.min(255, I * 255);
      const i4 = (y * size + x) * 4;
      id.data[i4] = b;
      id.data[i4 + 1] = b * 0.97;
      id.data[i4 + 2] = b * 0.9;
      id.data[i4 + 3] = 255;
    }
  }
  g.putImageData(id, 0, 0);
  return toTex(c, false);
}

/** Tileable value-noise texture (R,G = two octave sets) for water normals / fog / wind. */
export function makeNoiseTexture(size = 128) {
  const data = new Uint8Array(size * size * 4);
  const p = 8; // period in noise cells (tileable)
  const tile = (x: number, y: number, per: number) => {
    // tileable 2D noise via torus mapping blend
    const a = noise2(x, y), b = noise2(x - per, y), cc = noise2(x, y - per), d = noise2(x - per, y - per);
    const fx = x / per, fy = y / per;
    return (a * (1 - fx) + b * fx) * (1 - fy) + (cc * (1 - fx) + d * fx) * fy;
  };
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const u = (x / size) * p, v = (y / size) * p;
      const n1 = tile(u, v, p) + 0.5 * tile(u * 2, v * 2, p * 2) + 0.25 * tile(u * 4, v * 4, p * 4);
      const n2 = tile(u + 31.7, v + 11.3, p) * 0.6 + 0.4 * tile(u * 3 + 5, v * 3 + 9, p * 3);
      const i = (y * size + x) * 4;
      data[i] = Math.max(0, Math.min(255, (n1 * 0.6 + 0.5) * 255));
      data[i + 1] = Math.max(0, Math.min(255, (n2 * 0.7 + 0.5) * 255));
      data[i + 2] = Math.floor(mulberry32(i)() * 255);
      data[i + 3] = 255;
    }
  }
  const t = new THREE.DataTexture(data, size, size, THREE.RGBAFormat);
  t.wrapS = t.wrapT = THREE.RepeatWrapping;
  t.magFilter = THREE.LinearFilter;
  t.minFilter = THREE.LinearMipmapLinearFilter;
  t.generateMipmaps = true;
  t.needsUpdate = true;
  return t;
}

/** Water ripple normal map (tileable) derived from layered sine/noise height. */
export function makeWaterNormal(size = 256) {
  const h = new Float32Array(size * size);
  const per = 8;
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const u = (x / size) * Math.PI * 2, v = (y / size) * Math.PI * 2;
      let s = 0;
      for (let k = 1; k <= 6; k++) {
        const r = mulberry32(k * 13);
        const ax = Math.round(r() * 6 - 3) || 1, ay = Math.round(r() * 6 - 3);
        s += Math.sin(u * ax * k * 0.5 + v * ay * k * 0.5 + r() * 6) / k;
      }
      s += 0.6 * noise2((x / size) * per, (y / size) * per);
      h[y * size + x] = s;
    }
  }
  const data = new Uint8Array(size * size * 4);
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const hl = h[y * size + ((x - 1 + size) % size)], hr = h[y * size + ((x + 1) % size)];
      const hd = h[((y - 1 + size) % size) * size + x], hu = h[((y + 1) % size) * size + x];
      const n = new THREE.Vector3((hl - hr) * 1.5, (hd - hu) * 1.5, 1).normalize();
      const i = (y * size + x) * 4;
      data[i] = (n.x * 0.5 + 0.5) * 255;
      data[i + 1] = (n.y * 0.5 + 0.5) * 255;
      data[i + 2] = (n.z * 0.5 + 0.5) * 255;
      data[i + 3] = 255;
    }
  }
  const t = new THREE.DataTexture(data, size, size, THREE.RGBAFormat);
  t.wrapS = t.wrapT = THREE.RepeatWrapping;
  t.minFilter = THREE.LinearMipmapLinearFilter;
  t.magFilter = THREE.LinearFilter;
  t.generateMipmaps = true;
  t.needsUpdate = true;
  return t;
}

/** Log end-grain (tree rings) texture. */
export function makeRingsTexture(size = 128) {
  const [c, g] = canvas(size, size);
  const id = g.createImageData(size, size);
  for (let y = 0; y < size; y++)
    for (let x = 0; x < size; x++) {
      const u = x / size - 0.5, v = y / size - 0.5;
      const d = Math.hypot(u, v) * 2 + noise2(u * 8, v * 8) * 0.04;
      const ring = 0.5 + 0.5 * Math.sin(d * 70);
      const edge = d > 0.92 ? 0.35 : 1;
      const i = (y * size + x) * 4;
      id.data[i] = (120 + ring * 40) * edge;
      id.data[i + 1] = (92 + ring * 30) * edge;
      id.data[i + 2] = (60 + ring * 20) * edge;
      id.data[i + 3] = 255;
    }
  g.putImageData(id, 0, 0);
  return toTex(c);
}

/** Small cloth/rug pattern and book spine colours for the cabin interior. */
export function makeRugTexture(size = 128) {
  const [c, g] = canvas(size, size);
  g.fillStyle = '#5a1e17';
  g.fillRect(0, 0, size, size);
  const cols = ['#7a3a1e', '#2f3d4a', '#a07a3a', '#3b1612'];
  for (let i = 0; i < 12; i++) {
    g.strokeStyle = cols[i % 4];
    g.lineWidth = 3 + (i % 3) * 2;
    g.strokeRect(6 + i * 4, 6 + i * 4, size - 12 - i * 8, size - 12 - i * 8);
  }
  const t = toTex(c);
  return t;
}

export function makeBlanketTexture(size = 128) {
  const [c, g] = canvas(size, size);
  g.fillStyle = '#6b1c1c';
  g.fillRect(0, 0, size, size);
  g.fillStyle = 'rgba(20,20,20,0.55)';
  for (let i = 0; i < size; i += 32) {
    g.fillRect(i, 0, 14, size);
    g.fillRect(0, i, size, 14);
  }
  const t = toTex(c, true, true);
  return t;
}

const loader = new THREE.TextureLoader();
export function loadTex(url: string, srgb: boolean, repeat = true) {
  const t = loader.load(url);
  t.colorSpace = srgb ? THREE.SRGBColorSpace : THREE.NoColorSpace;
  if (repeat) t.wrapS = t.wrapT = THREE.RepeatWrapping;
  t.anisotropy = 8;
  return t;
}
