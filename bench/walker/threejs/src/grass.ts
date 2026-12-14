import * as THREE from 'three';
import { globalUniforms, patch } from './materials';
import { mulberry32 } from './noise';

/**
 * GPU-placed grass: one shared chunk of N blades (5 verts / 3 tris each) instanced over a grid of
 * chunks around the camera. Height + density come from a baked half-float ground texture.
 */
export class Grass {
  mesh: THREE.InstancedMesh;
  private chunk: number;
  private range: number;
  private maxChunks: number;
  private box = new THREE.Box3();
  bladesPerChunk: number;

  constructor(groundTex: THREE.DataTexture, groundHalf: number, bladesPerChunk: number, chunk: number, range: number) {
    this.chunk = chunk;
    this.range = range;
    this.bladesPerChunk = bladesPerChunk;
    const r = mulberry32(5);
    const N = bladesPerChunk;
    const root = new Float32Array(N * 5 * 4);
    const shape = new Float32Array(N * 5 * 2);
    const idx: number[] = [];
    const shapeVerts = [
      [-0.5, 0], [0.5, 0], [-0.32, 0.5], [0.32, 0.5], [0, 1],
    ];
    for (let b = 0; b < N; b++) {
      const x = r() * chunk, z = r() * chunk, a = r() * Math.PI * 2, rnd = r();
      for (let v = 0; v < 5; v++) {
        const k = b * 5 + v;
        root.set([x, z, a, rnd], k * 4);
        shape.set(shapeVerts[v], k * 2);
      }
      const o = b * 5;
      idx.push(o, o + 1, o + 2, o + 2, o + 1, o + 3, o + 2, o + 3, o + 4);
    }
    const g = new THREE.BufferGeometry();
    g.setAttribute('position', new THREE.BufferAttribute(new Float32Array(N * 5 * 3), 3));
    g.setAttribute('root', new THREE.BufferAttribute(root, 4));
    g.setAttribute('shape', new THREE.BufferAttribute(shape, 2));
    g.setIndex(N * 5 > 65535 ? new THREE.Uint32BufferAttribute(idx, 1) : new THREE.Uint16BufferAttribute(idx, 1));
    g.boundingSphere = new THREE.Sphere(new THREE.Vector3(), 1e5);

    const mat = new THREE.MeshStandardMaterial({ color: 0xffffff, roughness: 0.75, side: THREE.DoubleSide });
    patch(mat, 'grass', (s) => {
      s.uniforms.uGround = { value: groundTex };
      s.uniforms.uGroundHalf = { value: groundHalf };
      s.uniforms.uRange = { value: range };
      s.uniforms.uTime = globalUniforms.uTime;
      s.uniforms.uWind = globalUniforms.uWind;
      s.vertexShader = s.vertexShader
        .replace(
          '#include <common>',
          `#include <common>
          attribute vec4 root; attribute vec2 shape;
          uniform sampler2D uGround; uniform float uGroundHalf; uniform float uRange; uniform float uTime; uniform float uWind;
          varying vec2 vBlade;`,
        )
        .replace(
          '#include <beginnormal_vertex>',
          `vec3 bladePos;
          {
            vec2 org = vec2(0.0);
            #ifdef USE_INSTANCING
              org = instanceMatrix[3].xz;
            #endif
            vec2 wxz = org + root.xy;
            vec4 gd = texture(uGround, (wxz + uGroundHalf) / (2.0 * uGroundHalf));
            float dens = gd.g;
            float rnd = root.w;
            float camD = length(wxz - cameraPosition.xz);
            float fade = smoothstep(uRange, uRange * 0.6, camD);
            // thin out with distance first, then shrink
            float keep = step(rnd, dens * mix(0.35, 1.0, fade));
            float h = (0.12 + 0.33 * fract(rnd * 7.31) + 0.18 * gd.b) * keep * (0.35 + 0.65 * fade);
            float w = 0.05 * (0.7 + fract(rnd * 3.7) * 0.6) * (1.0 + (1.0 - fade) * 1.5);
            float a = root.z;
            vec2 fwd = vec2(cos(a), sin(a));
            vec2 side = vec2(-fwd.y, fwd.x);
            float t = shape.y;
            float wave = sin(uTime * 1.7 + wxz.x * 0.35 + wxz.y * 0.2) * 0.5 + sin(uTime * 3.3 + wxz.x * 1.3) * 0.2;
            float bend = (0.15 + 0.25 * fract(rnd * 13.1)) + wave * 0.18 * uWind;
            vec2 off = side * shape.x * w * (1.0 - t * 0.85) + fwd * bend * t * t * h;
            bladePos = vec3(root.x + off.x, gd.r + h * t * (1.0 - 0.3 * bend * t), root.y + off.y);
            vBlade = vec2(t, rnd);
          }
          vec3 objectNormal = normalize(vec3(0.0, 1.0, 0.0) + vec3(side.x, 0.0, side.y) * shape.x * 0.6);
          #ifdef USE_TANGENT
            vec3 objectTangent = vec3(1.0, 0.0, 0.0);
          #endif`,
        )
        .replace('#include <begin_vertex>', 'vec3 transformed = bladePos;');
      s.fragmentShader = s.fragmentShader
        .replace('#include <common>', '#include <common>\nvarying vec2 vBlade;')
        .replace(
          '#include <color_fragment>',
          `{
            vec3 base = vec3(0.1, 0.12, 0.06);
            vec3 tip = mix(vec3(0.26, 0.3, 0.14), vec3(0.33, 0.3, 0.16), fract(vBlade.y * 5.3));
            diffuseColor.rgb = mix(base, tip, smoothstep(0.0, 1.0, vBlade.x));
          }`,
        )
        .replace(
          '#include <normal_fragment_begin>',
          THREE.ShaderChunk.normal_fragment_begin.replace('float faceDirection = gl_FrontFacing ? 1.0 : - 1.0;', 'float faceDirection = 1.0;'),
        );
    });
    // the 'side' variable must be visible for objectNormal: declared inside block above; hoist
    mat.onBeforeCompile = ((orig) => (s: any, r: any) => {
      orig(s, r);
      s.vertexShader = s.vertexShader.replace('vec3 bladePos;\n          {', 'vec3 bladePos; vec2 side;\n          {').replace('vec2 side = vec2(-fwd.y, fwd.x);', 'side = vec2(-fwd.y, fwd.x);');
    })(mat.onBeforeCompile);

    const cells = Math.ceil((range * 2) / chunk) + 2;
    this.maxChunks = cells * cells;
    this.mesh = new THREE.InstancedMesh(g, mat, this.maxChunks);
    this.mesh.frustumCulled = false;
    this.mesh.castShadow = false;
    this.mesh.receiveShadow = true;
    this.mesh.count = 0;
    this.mesh.name = 'grass';
  }

  update(camPos: THREE.Vector3, frustum: THREE.Frustum) {
    const c = this.chunk, R = this.range;
    const x0 = Math.floor((camPos.x - R) / c), x1 = Math.floor((camPos.x + R) / c);
    const z0 = Math.floor((camPos.z - R) / c), z1 = Math.floor((camPos.z + R) / c);
    const arr = this.mesh.instanceMatrix.array as Float32Array;
    let n = 0;
    for (let i = x0; i <= x1; i++)
      for (let j = z0; j <= z1; j++) {
        const cx = i * c, cz = j * c;
        // distance from camera to chunk rect
        const dx = Math.max(cx - camPos.x, 0, camPos.x - (cx + c));
        const dz = Math.max(cz - camPos.z, 0, camPos.z - (cz + c));
        if (dx * dx + dz * dz > R * R) continue;
        this.box.min.set(cx, camPos.y - 6, cz);
        this.box.max.set(cx + c, camPos.y + 3, cz + c);
        if (!frustum.intersectsBox(this.box)) continue;
        if (n >= this.maxChunks) break;
        const o = n * 16;
        arr.fill(0, o, o + 16);
        arr[o] = 1; arr[o + 5] = 1; arr[o + 10] = 1; arr[o + 15] = 1;
        arr[o + 12] = cx; arr[o + 14] = cz;
        n++;
      }
    this.mesh.count = n;
    this.mesh.instanceMatrix.clearUpdateRanges();
    this.mesh.instanceMatrix.addUpdateRange(0, n * 16);
    this.mesh.instanceMatrix.needsUpdate = true;
  }

  get trianglesOnScreen() {
    return this.mesh.count * this.bladesPerChunk * 3;
  }
}
