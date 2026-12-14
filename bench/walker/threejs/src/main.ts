import * as THREE from 'three';
import { pickQuality, params, IS_MOBILE } from './quality';
import { globalUniforms, foliageMaterial, triplanarMaterial, addWind } from './materials';
import { buildConifer, buildDeadTree, FIR, SPRUCE } from './trees';
import { buildRock, buildLog, buildStump, buildFern } from './props';
import { LodGroup } from './lod';
import { buildTerrain, bakeGroundTexture } from './terrain';
import { Grass } from './grass';
import { Water } from './water';
import { buildSky } from './sky';
import { buildCabin } from './cabin';
import { Post } from './post';
import { Collision, Player } from './player';
import { Input } from './input';
import { Sound } from './audio';
import { makeFrondTexture, makeCrownTexture, makeFernTexture, makeCookieTexture, makeNoiseTexture, makeWaterNormal, makeRugTexture, makeBlanketTexture } from './textures';
import { mulberry32 } from './noise';
import { CABIN, LAKE, PATH, PLAY_RADIUS, lakeMask, pathDist, terrainHeight, lakeRadius, PORCH } from './world';
import { triCount } from './geom';

const T0 = performance.now();
// remote log (bench mode only): lets headless/remote runs (e.g. Safari) report errors to the dev server
const rlog = (msg: string) => {
  if (!new URLSearchParams(location.search).has('bench')) return;
  fetch('/__log', { method: 'POST', body: `[${navigator.userAgent.includes('Chrome') ? 'chrome' : 'safari'}] ${msg}` }).catch(() => {});
};
addEventListener('error', (e) => rlog('error: ' + e.message));
addEventListener('unhandledrejection', (e) => rlog('rejection: ' + String(e.reason)));
rlog('boot');
const Q = pickQuality();
const BENCH = params.has('bench');
const SHOT = params.get('shot');
// ?cold: make every shader source unique so driver/browser shader caches miss (measures first-visit compile)
if (params.has('cold')) {
  const salt = `\n// cold ${Math.random()}\n`;
  THREE.ShaderChunk.common += salt;
  THREE.ShaderChunk.fog_pars_fragment += salt;
}
const LOD_BIAS = parseFloat(params.get('lodbias') ?? '1');

const loadingEl = document.getElementById('loading')!;
const barEl = document.getElementById('bar')!;
const statsEl = document.getElementById('stats')!;
const startEl = document.getElementById('start')!;
const ui = document.getElementById('ui')!;
const phases: Record<string, number> = {};
const setProgress = (p: number, label: string) => {
  phases[label] = Math.round(performance.now());
  barEl.style.width = `${Math.round(p * 100)}%`;
  loadingEl.querySelector('.label')!.textContent = label;
};
const nextFrame = () => new Promise((r) => requestAnimationFrame(() => r(null)));

// ---------------------------------------------------------------- renderer
const canvas = document.getElementById('c') as HTMLCanvasElement;
const renderer = new THREE.WebGLRenderer({ canvas, antialias: false, powerPreference: 'high-performance', stencil: false });
renderer.shadowMap.enabled = true;
renderer.shadowMap.type = THREE.PCFShadowMap;
renderer.shadowMap.autoUpdate = false;
renderer.toneMapping = THREE.NoToneMapping;
renderer.info.autoReset = false;
let renderScale = Q.renderScale;
const DPR = Math.min(window.devicePixelRatio || 1, 3);

canvas.addEventListener('webglcontextlost', (e) => {
  e.preventDefault();
  loadingEl.classList.remove('hidden');
  loadingEl.querySelector('.label')!.textContent = 'GPU context lost — reload the page';
  rlog('webglcontextlost');
});

const scene = new THREE.Scene();
const FOG_COLOR = new THREE.Color(0x0b1018);
scene.fog = new THREE.FogExp2(FOG_COLOR, 0.0085);
const camera = new THREE.PerspectiveCamera(70, innerWidth / innerHeight, 0.05, 1000);
scene.add(camera);

async function main() {
  setProgress(0.05, 'textures');
  const tl = new THREE.TextureLoader();
  const load = async (name: string, srgb: boolean) => {
    const t = await tl.loadAsync(`${import.meta.env.BASE_URL}tex/${name}.webp`);
    t.colorSpace = srgb ? THREE.SRGBColorSpace : THREE.NoColorSpace;
    t.wrapS = t.wrapT = THREE.RepeatWrapping;
    t.anisotropy = IS_MOBILE ? 4 : 8;
    return t;
  };
  const [barkD, barkN, groundD, groundN, rockD, rockN, plankD, plankN] = await Promise.all([
    load('pine_bark_diff', true), load('pine_bark_nor_gl', false),
    load('forest_ground_04_diff', true), load('forest_ground_04_nor_gl', false),
    load('rock_boulder_dry_diff', true), load('rock_boulder_dry_nor_gl', false),
    load('weathered_planks_diff', true), load('weathered_planks_nor_gl', false),
  ]);
  const frondTex = makeFrondTexture(IS_MOBILE ? 128 : 256);
  const fernTex = makeFernTexture(128);
  const noiseTex = makeNoiseTexture(128);
  const waterNor = makeWaterNormal(256);
  const cookie = makeCookieTexture(128);

  // ---------------------------------------------------------- lights
  const moonDir = new THREE.Vector3(0.25, 0.42, 1).normalize();
  const hemi = new THREE.HemisphereLight(0x34466e, 0x0e0b08, 0.6);
  scene.add(hemi);
  const moon = new THREE.DirectionalLight(0xa8bcff, 0.7);
  moon.castShadow = true;
  moon.shadow.mapSize.setScalar(Q.moonShadow);
  const sc = moon.shadow.camera as THREE.OrthographicCamera;
  sc.left = sc.bottom = -60;
  sc.right = sc.top = 60;
  sc.near = 1;
  sc.far = 320;
  moon.shadow.bias = -0.0006;
  moon.shadow.normalBias = 0.04;
  moon.shadow.radius = 2;
  moon.shadow.autoUpdate = false;
  moon.shadow.camera.layers.set(1);
  scene.add(moon, moon.target);
  const moonCenter = new THREE.Vector3(1e9, 0, 0);

  const flash = new THREE.SpotLight(0xfff1dc, 140, 48, 0.44, 0.5, 2);
  if (!params.has('nocookie')) flash.map = cookie;
  flash.castShadow = true;
  flash.shadow.mapSize.setScalar(Q.spotShadow);
  flash.shadow.camera.near = 0.25;
  flash.shadow.camera.far = 48;
  flash.shadow.bias = -0.00025;
  flash.shadow.normalBias = 0.025;
  flash.shadow.radius = 3;
  let flashOn = true;

  // ---------------------------------------------------------- world
  setProgress(0.15, 'terrain');
  await nextFrame();
  const terrain = buildTerrain(Q.terrainSeg, { diff: groundD, nor: groundN });
  scene.add(terrain);
  const GROUND_HALF = 85;
  const groundTex = bakeGroundTexture(GROUND_HALF, IS_MOBILE ? 192 : 256);
  scene.add(buildSky(moonDir, noiseTex));
  const water = new Water(waterNor, groundTex, GROUND_HALF, Q.reflScale);
  scene.add(water.mesh);

  setProgress(0.3, 'cabin');
  await nextFrame();
  const planksM = (color: number, vc = false) =>
    new THREE.MeshStandardMaterial({ map: plankD, normalMap: plankN, color, roughness: 0.9, vertexColors: vc });
  const stoneM = triplanarMaterial(rockD, 1.4, 0x8a8580, 0.35, rockN);
  const cabinMats: Record<string, THREE.Material> = {
    logs: new THREE.MeshStandardMaterial({ map: plankD, normalMap: plankN, color: 0x8c7a66, roughness: 0.9 }),
    planks: planksM(0xa89580, true),
    darkwood: planksM(0x5a4636),
    stone: stoneM,
    metal: new THREE.MeshStandardMaterial({ color: 0x1d1d1f, roughness: 0.45, metalness: 0.85 }),
    glass: new THREE.MeshStandardMaterial({ color: 0x1a2430, roughness: 0.05, metalness: 0.2, transparent: true, opacity: 0.28, depthWrite: false }),
    paper: new THREE.MeshStandardMaterial({ color: 0xd9d2c2, roughness: 0.85 }),
    rug: new THREE.MeshStandardMaterial({ map: makeRugTexture(), roughness: 1 }),
    blanket: new THREE.MeshStandardMaterial({ map: makeBlanketTexture(), roughness: 1 }),
    books: new THREE.MeshStandardMaterial({ color: 0xffffff, roughness: 0.8, vertexColors: true }),
    lampglass: new THREE.MeshStandardMaterial({ color: 0x000000, emissive: 0xffa04a, emissiveIntensity: 14 }),
  };
  const cabin = buildCabin(cabinMats, Q.cabinHi);
  scene.add(cabin.group);
  const lamp = new THREE.PointLight(0xff9c4f, 26, 30, 2);
  lamp.position.copy(cabin.lampPos);
  lamp.castShadow = !params.has('nolampshadow');
  lamp.shadow.mapSize.setScalar(Q.lampShadow);
  lamp.shadow.camera.near = 0.12;
  lamp.shadow.camera.far = 30;
  lamp.shadow.bias = -0.004;
  lamp.shadow.normalBias = 0.03;
  lamp.shadow.radius = 4;
  lamp.shadow.autoUpdate = false;
  lamp.shadow.needsUpdate = true;
  lamp.shadow.camera.layers.set(3);
  scene.add(lamp);
  const col = new Collision();
  col.boxes.push(...cabin.colliders);

  // ---------------------------------------------------------- trees
  setProgress(0.4, 'forest');
  await nextFrame();
  const rnd = mulberry32(2024);
  const barkM = addWind(new THREE.MeshStandardMaterial({ map: barkD, normalMap: barkN, color: 0x8f8579, roughness: 0.95 }), 0.25);
  const deadM = addWind(new THREE.MeshStandardMaterial({ map: barkD, normalMap: barkN, color: 0x7d7d7a, roughness: 1 }), 0.15);
  const a2c = Q.msaa > 0;
  const firFol = foliageMaterial(frondTex, 0xc0cfa8, a2c);
  const spruceFol = foliageMaterial(frondTex, 0x9fb5a6, a2c);
  const crownTex = makeCrownTexture(128);
  const firFolFar = foliageMaterial(crownTex, 0xc0cfa8, a2c);
  const spruceFolFar = foliageMaterial(crownTex, 0x9fb5a6, a2c);

  const lodSets: LodGroup[] = [];
  const stats = { sourceTris: 0, instances: 0 };
  type Placement = THREE.Matrix4[];
  const firP: Placement = [], spruceP: Placement = [], deadP: Placement = [];
  const okForest = (x: number, z: number) => {
    if (Math.hypot(x - CABIN.x, z - CABIN.z) < 15) return false;
    if (lakeMask(x, z) > 0.01) return false;
    if (terrainHeight(x, z) < 0.7) return false;
    if (pathDist(x, z) < 2.6) return false;
    return true;
  };
  const SP = 6.2;
  for (let gx = -205; gx < 205; gx += SP)
    for (let gz = -205; gz < 205; gz += SP) {
      const x = gx + (rnd() - 0.5) * SP * 0.9, z = gz + (rnd() - 0.5) * SP * 0.9;
      const r = Math.hypot(x, z);
      if (r > 205) continue;
      if (!okForest(x, z)) continue;
      // natural gaps
      if (rnd() < 0.18) continue;
      const y = terrainHeight(x, z) - 0.15;
      const k = rnd();
      const s = 0.7 + rnd() * 0.55;
      const m = new THREE.Matrix4().compose(
        new THREE.Vector3(x, y, z),
        new THREE.Quaternion().setFromEuler(new THREE.Euler((rnd() - 0.5) * 0.06, rnd() * Math.PI * 2, (rnd() - 0.5) * 0.06)),
        new THREE.Vector3(s, s * (0.9 + rnd() * 0.25), s),
      );
      let trunkR: number;
      if (k < 0.5) { firP.push(m); trunkR = FIR.trunkR * s; }
      else if (k < 0.9) { spruceP.push(m); trunkR = SPRUCE.trunkR * s; }
      else { deadP.push(m); trunkR = 0.38 * s; }
      if (r < PLAY_RADIUS + 5) col.addCircle(x, z, trunkR + 0.12);
    }
  // young spruces at the clearing edge (undergrowth)
  for (let i = 0; i < 160; i++) {
    const a = rnd() * Math.PI * 2, d = 15 + rnd() * 25;
    const x = Math.cos(a) * d, z = Math.sin(a) * d;
    if (!okForest(x, z)) continue;
    const s = 0.22 + rnd() * 0.25;
    spruceP.push(new THREE.Matrix4().compose(new THREE.Vector3(x, terrainHeight(x, z) - 0.05, z), new THREE.Quaternion().setFromEuler(new THREE.Euler(0, rnd() * 6.28, 0)), new THREE.Vector3(s, s, s)));
    col.addCircle(x, z, 0.35 + s * 0.4);
  }

  const lodsFor = (b: (d: 0 | 1 | 2) => { trunk: THREE.BufferGeometry; foliage: THREE.BufferGeometry | null }, fol: THREE.Material, trunkMat: THREE.Material, dists: number[], folFar?: THREE.Material) => {
    return ([0, 1, 2] as const).map((d) => {
      const t = b(d);
      const parts = [{ geometry: t.trunk, material: trunkMat }];
      if (t.foliage) parts.push({ geometry: t.foliage, material: d === 2 && folFar ? folFar : fol });
      return { maxDist: dists[d], parts };
    });
  };
  const treeSets: [string, any[], Placement, number, number][] = [
    ['fir', lodsFor((d) => buildConifer(FIR, d), firFol, barkM, Q.treeLod, firFolFar), firP, FIR.height * 0.5, FIR.height * 0.55],
    ['spruce', lodsFor((d) => buildConifer(SPRUCE, d), spruceFol, barkM, Q.treeLod, spruceFolFar), spruceP, SPRUCE.height * 0.5, SPRUCE.height * 0.6],
    ['dead', lodsFor((d) => buildDeadTree(77, d), firFol, deadM, Q.treeLod), deadP, 7, 9],
  ];
  for (const [name, levels, P, cy, rad] of treeSets) {
    const g = new LodGroup(name, levels, P, cy, rad, 1);
    lodSets.push(g);
    scene.add(g.object);
  }

  // ---------------------------------------------------------- rocks, logs, stumps, ferns
  setProgress(0.6, 'rocks');
  await nextFrame();
  const rockM = triplanarMaterial(rockD, 0.45, 0x9a958e, 0.85, rockN);
  const rockVariants = 4;
  const rockP: Placement[] = Array.from({ length: rockVariants }, () => []);
  const placeRock = (x: number, z: number, s: number, sink = 0.25) => {
    const v = Math.floor(rnd() * rockVariants);
    const y = terrainHeight(x, z) - sink * s;
    rockP[v].push(new THREE.Matrix4().compose(new THREE.Vector3(x, y, z), new THREE.Quaternion().setFromEuler(new THREE.Euler(0, rnd() * 6.28, 0)), new THREE.Vector3(s, s, s)));
    if (s > 0.35 && Math.hypot(x, z) < PLAY_RADIUS + 5) col.addCircle(x, z, s * 1.05);
  };
  for (let i = 0; i < 420; i++) {
    const x = (rnd() - 0.5) * 360, z = (rnd() - 0.5) * 360;
    if (Math.hypot(x - CABIN.x, z - CABIN.z) < 9 || lakeMask(x, z) > 0.3 || pathDist(x, z) < 1.8) continue;
    const s = rnd() < 0.08 ? 1.8 + rnd() * 1.4 : 0.25 + rnd() * rnd() * 1.4;
    placeRock(x, z, s);
  }
  for (let i = 0; i < 46; i++) {
    const a = (i / 46) * Math.PI * 2 + rnd() * 0.1;
    const R = lakeRadius(a) + 0.5 + rnd() * 4;
    const x = LAKE.x + Math.cos(a) * R, z = LAKE.z + Math.sin(a) * R;
    if (Math.hypot(x - CABIN.x, z - CABIN.z) < 9 || pathDist(x, z) < 1.5) continue;
    placeRock(x, z, 0.4 + rnd() * 1.3, 0.35);
  }
  for (let v = 0; v < rockVariants; v++) {
    const levels = [40, 10, 3].map((sub, i) => ({ maxDist: Q.rockLod[i], parts: [{ geometry: buildRock(100 + v * 7, IS_MOBILE && i === 0 ? 24 : sub), material: rockM }] }));
    const g = new LodGroup('rock' + v, levels, rockP[v], 0.2, 1.8, 2);
    lodSets.push(g);
    scene.add(g.object);
  }

  const logM = new THREE.MeshStandardMaterial({ map: barkD, normalMap: barkN, color: 0x6e6255, roughness: 1 });
  const logP: Placement[] = [[], [], []];
  for (let i = 0; i < 70; i++) {
    const x = (rnd() - 0.5) * 300, z = (rnd() - 0.5) * 300;
    if (Math.hypot(x - CABIN.x, z - CABIN.z) < 10 || lakeMask(x, z) > 0.05 || pathDist(x, z) < 3) continue;
    const v = i % 3;
    const yaw = rnd() * Math.PI * 2;
    const y = terrainHeight(x, z) + 0.12;
    logP[v].push(new THREE.Matrix4().compose(new THREE.Vector3(x, y, z), new THREE.Quaternion().setFromEuler(new THREE.Euler(0, yaw, (rnd() - 0.5) * 0.08)), new THREE.Vector3(1, 1, 1)));
    if (Math.hypot(x, z) < PLAY_RADIUS + 5) for (let k = -3; k <= 3; k++) col.addCircle(x + Math.cos(yaw) * k * 1.1, z - Math.sin(yaw) * k * 1.1, 0.4);
  }
  // a couple of logs by the cabin (firewood / sitting log by the lake)
  logP[0].push(new THREE.Matrix4().compose(new THREE.Vector3(6.5, terrainHeight(6.5, 10) + 0.15, 10), new THREE.Quaternion().setFromEuler(new THREE.Euler(0, 0.4, 0)), new THREE.Vector3(1, 1, 1)));
  for (let k = -3; k <= 3; k++) col.addCircle(6.5 + Math.cos(0.4) * k * 1.1, 10 - Math.sin(0.4) * k * 1.1, 0.4);
  for (let v = 0; v < 3; v++) {
    const levels = ([0, 1, 2] as const).map((d) => ({ maxDist: [16, 50, 120][d], parts: [{ geometry: buildLog(300 + v, d), material: logM }] }));
    const g = new LodGroup('log' + v, levels, logP[v], 0.3, 4.5, 2);
    lodSets.push(g);
    scene.add(g.object);
  }
  const stumpP: Placement = [];
  for (let i = 0; i < 90; i++) {
    const x = (rnd() - 0.5) * 260, z = (rnd() - 0.5) * 260;
    if (Math.hypot(x - CABIN.x, z - CABIN.z) < 8 || lakeMask(x, z) > 0.05 || pathDist(x, z) < 2) continue;
    const s = 0.7 + rnd() * 0.6;
    stumpP.push(new THREE.Matrix4().compose(new THREE.Vector3(x, terrainHeight(x, z), z), new THREE.Quaternion().setFromEuler(new THREE.Euler(0, rnd() * 6.28, 0)), new THREE.Vector3(s, s, s)));
    if (Math.hypot(x, z) < PLAY_RADIUS + 5) col.addCircle(x, z, 0.5 * s);
  }
  {
    const levels = [0, 1].map((d) => ({ maxDist: [14, Q.smallLod * 1.5][d], parts: [{ geometry: buildStump(9, d as 0 | 1), material: logM }] }));
    const g = new LodGroup('stump', levels, stumpP, 0.2, 0.8, 1);
    lodSets.push(g);
    scene.add(g.object);
  }
  const fernM = foliageMaterial(fernTex, 0x9aa088, a2c);
  const fernP: Placement = [];
  for (let i = 0; i < 2600; i++) {
    const x = (rnd() - 0.5) * 240, z = (rnd() - 0.5) * 240;
    if (Math.hypot(x - CABIN.x, z - CABIN.z) < 7 || lakeMask(x, z) > 0.15 || pathDist(x, z) < 1.4) continue;
    const s = 0.6 + rnd() * 0.9;
    fernP.push(new THREE.Matrix4().compose(new THREE.Vector3(x, terrainHeight(x, z) - 0.05, z), new THREE.Quaternion().setFromEuler(new THREE.Euler(0, rnd() * 6.28, 0)), new THREE.Vector3(s, s * (0.7 + rnd() * 0.5), s)));
  }
  {
    const levels = [0, 1].map((d) => ({ maxDist: [10, Q.smallLod][d], parts: [{ geometry: buildFern(5, d as 0 | 1), material: fernM, castShadow: d === 0 }] }));
    const g = new LodGroup('fern', levels, fernP, 0.4, 1.2, null);
    lodSets.push(g);
    scene.add(g.object);
  }
  for (const g of lodSets) {
    stats.sourceTris += g.sourceTrianglesPerInstance * g.count;
    stats.instances += g.count;
  }

  setProgress(0.8, 'grass');
  await nextFrame();
  const grass = new Grass(groundTex, GROUND_HALF, Q.grassBlades, 6, Q.grassRange);
  scene.add(grass.mesh);
  // grass "source" = blades over the whole baked meadow area at full density
  const grassSourceTris = Math.round(((GROUND_HALF * 2) / 6) ** 2 * Q.grassBlades * 3 * 0.45);

  // ---------------------------------------------------------- flashlight model
  const torch = new THREE.Group();
  {
    const metal = new THREE.MeshStandardMaterial({ color: 0x17181a, roughness: 0.35, metalness: 0.9 });
    const body = new THREE.Mesh(new THREE.CylinderGeometry(0.016, 0.016, 0.2, 20), metal);
    body.rotation.x = Math.PI / 2;
    body.position.z = 0.1;
    const head = new THREE.Mesh(new THREE.CylinderGeometry(0.03, 0.02, 0.06, 24), metal);
    head.rotation.x = Math.PI / 2;
    head.position.z = -0.02;
    const lensMat = new THREE.MeshStandardMaterial({ color: 0x000000, emissive: 0xfff3dd, emissiveIntensity: 3 });
    const lens = new THREE.Mesh(new THREE.CircleGeometry(0.027, 24), lensMat);
    lens.position.z = -0.051;
    lens.rotation.y = Math.PI;
    const grip = new THREE.Mesh(new THREE.CylinderGeometry(0.0195, 0.0195, 0.08, 20, 1, true), new THREE.MeshStandardMaterial({ color: 0x0c0c0c, roughness: 0.9 }));
    grip.rotation.x = Math.PI / 2;
    grip.position.z = 0.13;
    torch.add(body, head, lens, grip);
    for (const m of [body, head, lens, grip]) {
      m.castShadow = false;
      m.receiveShadow = false;
    }
    torch.userData.lens = lensMat;
    torch.position.set(0.17, -0.2, -0.36);
    camera.add(torch);
    flash.position.set(0, 0, -0.06);
    flash.target.position.set(0, 0, -10);
    torch.add(flash, flash.target);
  }

  // ---------------------------------------------------------- post / player / input
  const post = new Post(renderer, { volScale: Q.volScale, volSteps: Q.volSteps, msaa: Q.msaa, bloom: Q.bloom }, noiseTex);
  post.volDensity = 0.022;
  post.exposure = parseFloat(params.get('exposure') ?? '2.6');
  const player = new Player(camera, col);
  player.spawn(-17, -21, Math.PI + 0.62);
  const input = new Input(canvas, ui);
  const sound = new Sound();
  player.onStep = (wood, run) => sound.step(wood, run);
  input.onFirstGesture = () => {
    sound.start();
    startEl.classList.add('hidden');
  };
  input.onToggleLight = () => {
    flashOn = !flashOn;
    sound.click();
  };

  const resize = () => {
    const w = Math.floor(innerWidth * renderScale), h = Math.floor(innerHeight * renderScale);
    renderer.setPixelRatio(1);
    renderer.setSize(w, h, false);
    canvas.style.width = innerWidth + 'px';
    canvas.style.height = innerHeight + 'px';
    camera.aspect = innerWidth / innerHeight;
    camera.updateProjectionMatrix();
    post.setSize(w, h);
    water.setSize(w, h);
  };
  void DPR;
  resize();
  addEventListener('resize', resize);

  // ---------------------------------------------------------- frame
  const frustum = new THREE.Frustum();
  const projScreen = new THREE.Matrix4();
  const lakeSphere = new THREE.Sphere(new THREE.Vector3(LAKE.x, 0, LAKE.z), LAKE.r + 12);
  const windowLights = cabin.windows.map((w) => ({ pos: w.pos.clone().addScaledVector(w.dir, 0.25), dir: w.dir }));
  const windowColor = new THREE.Color(0xff9a4c).multiplyScalar(0.05);
  const torchRot = new THREE.Euler();
  let lastYaw = 0, lastPitch = 0;
  let frameNo = 0;
  let last = performance.now();
  let lastRender = 0;
  let lastRenderStamp = 0;
  let firstFrameMs = 0;
  const frameTimes: number[] = [];
  let fastTimer = 0, lastResize = 0, lastDown = -1e9;
  const drWin: number[] = [];
  let statsOn = params.has('stats') || BENCH;
  addEventListener('keydown', (e) => {
    if (e.code === 'Backquote' || e.code === 'KeyP') statsOn = !statsOn;
  });
  const info = { tris: 0, calls: 0 };
  const flashBase = flash.intensity;

  // objects skipped in the (low-res) lake reflection
  const noRefl: THREE.Object3D[] = [grass.mesh, torch];
  for (const g of lodSets) {
    if (/fern|stump/.test(g.name)) noRefl.push(g.object);
    else if (Q.name === 'low') noRefl.push(...g.levels[0].meshes);
  }
  // GPU timing (EXT_disjoint_timer_query_webgl2), when the browser exposes it
  const gl = renderer.getContext() as WebGL2RenderingContext;
  const tq = gl.getExtension('EXT_disjoint_timer_query_webgl2');
  let pendingQuery: WebGLQuery | null = null;
  let gpuMs = 0;
  const renderLog: { dt: number; cpu: number; gpu: number }[] = [];

  function render(now: number) {
    const cpuStart = performance.now();
    let queryStarted = false;
    if (tq && !pendingQuery && (statsOn || BENCH)) {
      pendingQuery = gl.createQuery();
      gl.beginQuery(tq.TIME_ELAPSED_EXT, pendingQuery!);
      queryStarted = true;
    }
    const dt = Math.min(0.05, (now - last) / 1000);
    last = now;
    const t = now / 1000;
    globalUniforms.uTime.value = t;

    // input & player
    const inp = input.poll();
    if (!BENCH && !SHOT) player.update(dt, inp);
    input.consumeLook();

    // torch lags behind view rotation a bit
    const dyaw = player.yaw - lastYaw, dpitch = player.pitch - lastPitch;
    lastYaw = player.yaw;
    lastPitch = player.pitch;
    torchRot.y = THREE.MathUtils.clamp(torchRot.y * 0.86 - dyaw * 0.9, -0.25, 0.25);
    torchRot.x = THREE.MathUtils.clamp(torchRot.x * 0.86 - dpitch * 0.9, -0.25, 0.25);
    torch.rotation.set(torchRot.x + 0.04 + Math.sin(t * 1.3) * 0.004, torchRot.y + 0.05 + Math.sin(t * 0.9) * 0.005, 0);
    flash.intensity = flashOn ? flashBase * (0.97 + 0.03 * Math.sin(t * 23) * Math.sin(t * 7.7)) : 0;
    torch.userData.lens.emissiveIntensity = flashOn ? 3 : 0.02;
    flash.castShadow = flashOn && !params.has('noflashshadow');

    camera.updateMatrixWorld();
    projScreen.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse);
    frustum.setFromProjectionMatrix(projScreen);
    const cp = camera.position;
    const distScale = Math.min(1.25, renderScale / Q.renderScale + 0.1) * LOD_BIAS;
    for (const g of lodSets) g.update(cp, frustum, distScale);
    grass.update(cp, frustum);

    // moon shadow: re-render only when the player moved far from the last centre
    if (moonCenter.distanceTo(new THREE.Vector3(cp.x, 0, cp.z)) > 16) {
      moonCenter.set(Math.round(cp.x), 0, Math.round(cp.z));
      moon.target.position.copy(moonCenter);
      moon.position.copy(moonCenter).addScaledVector(moonDir, 150);
      moon.target.updateMatrixWorld();
      moon.updateMatrixWorld();
      moon.shadow.needsUpdate = true;
      for (const g of lodSets) g.updateShadowProxies(moonCenter.x, moonCenter.z, 62);
    }

    // water uniforms
    const wu = water.uniforms;
    wu.uMoonDir.value.copy(moonDir);
    wu.uMoonCol.value.copy(moon.color).multiplyScalar(moon.intensity);
    flash.updateMatrixWorld();
    wu.uSpotPos.value.setFromMatrixPosition(flash.matrixWorld);
    wu.uSpotDir.value.setFromMatrixPosition(flash.target.matrixWorld).sub(wu.uSpotPos.value).normalize();
    wu.uSpotCol.value.copy(flash.color).multiplyScalar(flash.intensity * 0.02);
    wu.uSpotCos.value.set(Math.cos(flash.angle), Math.cos(flash.angle * (1 - flash.penumbra)));
    wu.fogColor.value.copy(FOG_COLOR);
    wu.fogDensity.value = (scene.fog as THREE.FogExp2).density;

    renderer.info.reset();
    renderer.shadowMap.needsUpdate = true;
    const doRefl = frustum.intersectsSphere(lakeSphere) && frameNo % Q.reflEvery === 0;
    if (doRefl) {
      for (const m of noRefl) m.visible = false;
      water.renderReflection(renderer, scene, camera);
      for (const m of noRefl) m.visible = true;
      renderer.shadowMap.needsUpdate = false;
    }
    renderer.setRenderTarget(post.sceneRT);
    renderer.clear();
    renderer.render(scene, camera);
    renderer.shadowMap.needsUpdate = false;
    info.tris = renderer.info.render.triangles;
    info.calls = renderer.info.render.calls;
    post.updateVolumetric(camera, { spot: flash, spotOn: flashOn && !params.has('novolspot'), moon, windows: windowLights, windowColor }, t);
    post.render(t);
    frameNo++;
    if (queryStarted) gl.endQuery(tq.TIME_ELAPSED_EXT);
    else if (pendingQuery && gl.getQueryParameter(pendingQuery, gl.QUERY_RESULT_AVAILABLE)) {
      if (!gl.getParameter(tq.GPU_DISJOINT_EXT)) gpuMs = gl.getQueryParameter(pendingQuery, gl.QUERY_RESULT) / 1e6;
      gl.deleteQuery(pendingQuery);
      pendingQuery = null;
    }
    renderLog.push({ dt: now - lastRenderStamp, cpu: performance.now() - cpuStart, gpu: gpuMs });
    lastRenderStamp = now;
    if (renderLog.length > 20000) renderLog.splice(0, 10000);

    // sound: water proximity
    const dLake = Math.hypot(cp.x - LAKE.x, cp.z - LAKE.z) - LAKE.r;
    sound.setWaterProximity(THREE.MathUtils.clamp(1 - dLake / 15, 0, 1));
  }

  function loop(now: number) {
    if ((window as any).__stop) return; // bench finished: free the GPU
    requestAnimationFrame(loop);
    const minInterval = 1000 / Q.targetFps;
    // frame cap (30 fps on phones keeps thermals and frame pacing stable)
    if (Q.targetFps < 55 && now - lastRender < minInterval - 3) return;
    const frameDt = now - lastRender;
    lastRender = now;
    render(now);
    if (!firstFrameMs) {
      firstFrameMs = performance.now();
      loadingEl.classList.add('hidden');
      if (!BENCH && !SHOT) startEl.classList.remove('hidden');
      (window as any).__firstFrame = firstFrameMs;
      (window as any).__phases = phases;
      rlog('first frame ' + Math.round(firstFrameMs));
    }
    frameTimes.push(frameDt);
    if (frameTimes.length > 120) frameTimes.shift();
    // dynamic resolution: judge the mean frame time over a ~1 s window (vsync hides headroom,
    // so we only step up after a long clean streak and never right after stepping down)
    if (!params.get('scale') && frameNo > 30) {
      drWin.push(frameDt);
      if (drWin.length >= 45) {
        const avg = drWin.reduce((a, b) => a + b, 0) / drWin.length;
        drWin.length = 0;
        if (avg > minInterval * 1.04 && renderScale > Q.minScale && now - lastResize > 1000) {
          renderScale = Math.max(Q.minScale, renderScale * 0.9);
          resize();
          lastResize = lastDown = now;
          fastTimer = 0;
        } else if (avg < minInterval * 1.02) {
          fastTimer += avg * 45;
          if (fastTimer > 10000 && now - lastDown > 30000 && renderScale < Q.maxScale) {
            renderScale = Math.min(Q.maxScale, renderScale * 1.05);
            resize();
            lastResize = now;
            fastTimer = 0;
          }
        } else fastTimer = 0;
      }
    }
    if (statsOn && frameNo % 10 === 0) {
      const avg = frameTimes.reduce((a, b) => a + b, 0) / frameTimes.length;
      statsEl.style.display = 'block';
      statsEl.textContent =
        `${(1000 / avg).toFixed(1)} fps  ${avg.toFixed(1)} ms  cpu ${renderLog[renderLog.length - 1].cpu.toFixed(1)}  gpu ${tq ? gpuMs.toFixed(1) : 'n/a'}\n` +
        `tris ${(info.tris / 1e6).toFixed(2)}M  calls ${info.calls}\n` +
        `scale ${renderScale.toFixed(2)}  ${renderer.domElement.width}x${renderer.domElement.height}  q=${Q.name}\n` +
        `source ${(stats.sourceTris / 1e6).toFixed(0)}M tris / ${stats.instances} inst\n` +
        `pos ${camera.position.x.toFixed(1)} ${camera.position.z.toFixed(1)}`;
    } else if (!statsOn) statsEl.style.display = 'none';
  }

  // expose for tooling (benchmarks / screenshots)
  (window as any).__game = {
    renderer, scene, camera, player, stats, info, Q, lodSets, grass, col,
    sourceTris: () => stats.sourceTris + grassSourceTris + cabin.triangles + triCount(terrain.geometry),
    setPose: (x: number, z: number, yaw: number, pitch: number) => {
      player.spawn(x, z, yaw);
      player.pitch = pitch;
      player.update(0.016, { move: new THREE.Vector2(), run: false, lookDX: 0, lookDY: 0 });
    },
    setFlash: (on: boolean) => (flashOn = on),
    get renderScale() { return renderScale; },
    frameTimes,
    renderLog,
    hasGpuTimer: !!tq,
    T0,
  };

  setProgress(0.95, 'shaders');
  await nextFrame();
  // compile all programs before the first visible frame
  try {
    await renderer.compileAsync(scene, camera, post.sceneRT as any);
  } catch {
    /* compileAsync unsupported -> compile lazily */
  }
  player.update(0.016, { move: new THREE.Vector2(), run: false, lookDX: 0, lookDY: 0 });
  requestAnimationFrame(loop);
  if (BENCH) runBench();
}

// --------------------------------------------------------------------------- benchmark mode
async function runBench() {
  const g = (window as any).__game;
  const poses: [string, number, number, number, number][] = [
    ['start (forest edge, looking at cabin)', -17, -21, Math.PI + 0.62, -0.05],
    ['porch looking at lake', 0.5, 4.2, Math.PI, -0.08],
    ['inside cabin', -0.5, -0.5, Math.PI * 0.75, -0.15],
    ['lake shore', 14, 16, Math.PI * 1.25, -0.1],
    ['deep forest', -60, -40, 0.8, 0],
    ['forest looking to clearing', 25, -30, 2.6, 0.02],
  ];
  const results: any[] = [];
  await new Promise((r) => setTimeout(r, 2500));
  for (const [name, x, z, yaw, pitch] of poses) {
    rlog('pose ' + name);
    g.setPose(x, z, yaw, pitch);
    await new Promise((r) => setTimeout(r, 1200));
    const log = g.renderLog as { dt: number; cpu: number; gpu: number }[];
    const from = log.length;
    const t0 = performance.now();
    let tris = 0, calls = 0;
    await new Promise<void>((res) => {
      const tick = () => {
        tris = Math.max(tris, g.info.tris);
        calls = Math.max(calls, g.info.calls);
        if (performance.now() - t0 < 4000) requestAnimationFrame(tick);
        else res();
      };
      requestAnimationFrame(tick);
    });
    const seg = log.slice(from + 1);
    const ft = seg.map((e) => e.dt);
    const cpu = seg.reduce((a, e) => a + e.cpu, 0) / seg.length;
    const gpuVals = seg.map((e) => e.gpu).filter((v) => v > 0);
    const gpu = gpuVals.length ? gpuVals.reduce((a, b) => a + b, 0) / gpuVals.length : null;
    ft.sort((a, b) => a - b);
    const avg = ft.reduce((a, b) => a + b, 0) / ft.length;
    results.push({
      name, frames: ft.length, avgMs: +avg.toFixed(2), fps: +(1000 / avg).toFixed(1),
      p95Ms: +ft[Math.floor(ft.length * 0.95)].toFixed(2), maxMs: +ft[ft.length - 1].toFixed(2),
      cpuMs: +cpu.toFixed(2), gpuMs: gpu === null ? null : +gpu.toFixed(2),
      tris, calls, renderScale: +g.renderScale.toFixed(2), res: `${g.renderer.domElement.width}x${g.renderer.domElement.height}`,
    });
  }
  const res = performance.getEntriesByType('resource') as PerformanceResourceTiming[];
  const nav = performance.getEntriesByType('navigation')[0] as PerformanceNavigationTiming | undefined;
  const bytes = res.reduce((a, r) => a + (r.transferSize || 0), 0) + (nav?.transferSize || 0);
  const decoded = res.reduce((a, r) => a + (r.decodedBodySize || 0), 0) + (nav?.decodedBodySize || 0);
  const out = {
    ua: navigator.userAgent,
    quality: g.Q.name,
    viewport: `${innerWidth}x${innerHeight}@${devicePixelRatio}`,
    firstFrameMs: Math.round((window as any).__firstFrame),
    phases,
    transferBytes: bytes,
    decodedBytes: decoded,
    sourceTriangles: g.sourceTris(),
    geometryMB: (() => {
      const seen = new Set<any>();
      let b = 0;
      g.scene.traverse((o: any) => {
        if (!o.geometry || seen.has(o.geometry)) return;
        seen.add(o.geometry);
        for (const a of Object.values(o.geometry.attributes) as any[]) b += a.array.byteLength;
        if (o.geometry.index) b += o.geometry.index.array.byteLength;
        if (o.instanceMatrix) b += o.instanceMatrix.array.byteLength;
      });
      return +(b / 1048576).toFixed(1);
    })(),
    jsHeapMB: (performance as any).memory ? Math.round((performance as any).memory.usedJSHeapSize / 1048576) : null,
    instances: g.stats.instances,
    gl: (() => {
      const gl = g.renderer.getContext();
      const ext = gl.getExtension('WEBGL_debug_renderer_info');
      return ext ? gl.getParameter(ext.UNMASKED_RENDERER_WEBGL) : gl.getParameter(gl.RENDERER);
    })(),
    results,
  };
  (window as any).__benchResult = out;
  try {
    await fetch('/__bench', { method: 'POST', body: JSON.stringify(out) });
  } catch {
    /* no collector */
  }
  document.title = 'BENCH DONE';
  if (!params.has('keep')) (window as any).__stop = true;
}

main().catch((e) => {
  console.error(e);
  loadingEl.querySelector('.label')!.textContent = 'Error: ' + e.message;
});

void PATH;
void PORCH;
