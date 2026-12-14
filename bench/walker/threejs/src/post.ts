import * as THREE from 'three';
import { FullScreenQuad } from 'three/addons/postprocessing/Pass.js';

const VERT = /* glsl */ `varying vec2 vUv; void main() { vUv = uv; gl_Position = vec4(position.xy, 0.0, 1.0); }`;

export interface VolumetricLights {
  spot: THREE.SpotLight;
  spotOn: boolean;
  moon: THREE.DirectionalLight;
  windows: { pos: THREE.Vector3; dir: THREE.Vector3 }[];
  windowColor: THREE.Color;
}

export interface PostSettings {
  volScale: number; // fraction of render resolution for volumetrics
  volSteps: number;
  msaa: number;
  bloom: boolean;
}

/**
 * HDR pipeline: scene -> MSAA half-float RT (+depth) -> low-res raymarched volumetric fog
 * (flashlight cone & moon, both shadowed via their shadow maps; window light shafts)
 * -> bloom chain -> ACES tonemap + vignette + grain to screen.
 */
export class Post {
  sceneRT: THREE.WebGLRenderTarget;
  volRT: THREE.WebGLRenderTarget;
  private bloomRTs: THREE.WebGLRenderTarget[] = [];
  private volQuad: FullScreenQuad;
  private volMat: THREE.ShaderMaterial;
  private brightMat: THREE.ShaderMaterial;
  private downMat: THREE.ShaderMaterial;
  private upMat: THREE.ShaderMaterial;
  private finalMat: THREE.ShaderMaterial;
  private quad = new FullScreenQuad();
  private frame = 0;
  width = 1;
  height = 1;
  exposure = 1.0;

  constructor(private renderer: THREE.WebGLRenderer, public settings: PostSettings, noiseTex: THREE.Texture) {
    const depthTexture = new THREE.DepthTexture(1, 1, THREE.UnsignedIntType);
    this.sceneRT = new THREE.WebGLRenderTarget(1, 1, {
      type: THREE.HalfFloatType,
      samples: settings.msaa,
      depthTexture,
      depthBuffer: true,
    });
    this.sceneRT.texture.generateMipmaps = false;
    this.volRT = new THREE.WebGLRenderTarget(1, 1, { type: THREE.HalfFloatType });
    for (let i = 0; i < 5; i++) this.bloomRTs.push(new THREE.WebGLRenderTarget(1, 1, { type: THREE.HalfFloatType }));

    this.volMat = new THREE.ShaderMaterial({
      defines: { STEPS: settings.volSteps, NWIN: 5 },
      uniforms: {
        tDepth: { value: depthTexture },
        uInvProj: { value: new THREE.Matrix4() },
        uCamWorld: { value: new THREE.Matrix4() },
        uCamPos: { value: new THREE.Vector3() },
        uSpotPos: { value: new THREE.Vector3() },
        uSpotDir: { value: new THREE.Vector3() },
        uSpotCos: { value: new THREE.Vector2() },
        uSpotCol: { value: new THREE.Color() },
        uSpotMat: { value: new THREE.Matrix4() },
        uSpotShadow: { value: null },
        uMoonDir: { value: new THREE.Vector3() },
        uMoonCol: { value: new THREE.Color() },
        uMoonMat: { value: new THREE.Matrix4() },
        uMoonShadow: { value: null },
        uWinPos: { value: Array.from({ length: 5 }, () => new THREE.Vector3(0, -1000, 0)) },
        uWinDir: { value: Array.from({ length: 5 }, () => new THREE.Vector3(0, 1, 0)) },
        uWinCol: { value: new THREE.Color() },
        uAmbient: { value: new THREE.Color(0.012, 0.017, 0.03) },
        uDensity: { value: 0.05 },
        uFogBase: { value: 0.0 },
        uFogHeight: { value: 2.6 },
        uMaxDist: { value: 70 },
        uTime: { value: 0 },
        uFrame: { value: 0 },
        uNoise: { value: noiseTex },
        uLake: { value: new THREE.Vector3(3, 36, 23) },
      },
      vertexShader: VERT,
      fragmentShader: /* glsl */ `
        precision highp float;
        precision highp sampler2DShadow;
        uniform sampler2D tDepth; uniform sampler2D uNoise;
        uniform mat4 uInvProj, uCamWorld, uSpotMat, uMoonMat;
        uniform vec3 uCamPos, uSpotPos, uSpotDir, uSpotCol, uMoonDir, uMoonCol, uWinCol, uAmbient;
        uniform vec2 uSpotCos;
        uniform sampler2DShadow uSpotShadow, uMoonShadow;
        uniform vec3 uWinPos[NWIN]; uniform vec3 uWinDir[NWIN];
        uniform float uDensity, uFogBase, uFogHeight, uMaxDist, uTime, uFrame;
        uniform vec3 uLake;
        varying vec2 vUv;
        float hg(float c, float g) { float g2 = g * g; return (1.0 - g2) / (12.566 * pow(1.0 + g2 - 2.0 * g * c, 1.5)); }
        void main() {
          float z = texture2D(tDepth, vUv).r;
          vec4 v = uInvProj * vec4(vUv * 2.0 - 1.0, z * 2.0 - 1.0, 1.0);
          v /= v.w;
          vec3 wp = (uCamWorld * vec4(v.xyz, 1.0)).xyz;
          vec3 rd = wp - uCamPos;
          float dist = length(rd);
          rd /= dist;
          float L = min(dist, uMaxDist);
          float stepL = L / float(STEPS);
          float jit = fract(52.9829189 * fract(dot(gl_FragCoord.xy + uFrame * 5.588238, vec2(0.06711056, 0.00583715))));
          vec3 scat = vec3(0.0);
          float T = 1.0;
          float phSpotG = 0.55;
          float cMoon = dot(rd, uMoonDir);
          float phMoon = hg(cMoon, 0.6) * 0.7 + 0.3 / 12.566;
          for (int i = 0; i < STEPS; i++) {
            float t = (float(i) + jit) * stepL;
            vec3 p = uCamPos + rd * t;
            float hf = exp(-max(p.y - uFogBase, 0.0) / uFogHeight);
            vec2 nuv = p.xz * 0.018 + vec2(uTime * 0.006, uTime * 0.003);
            float n = texture2D(uNoise, nuv).r * texture2D(uNoise, p.xz * 0.06 - vec2(uTime * 0.01, 0.0) + p.y * 0.05).g * 2.2;
            n = n * n * 1.5;
            float lakeF = smoothstep(uLake.z + 10.0, uLake.z - 4.0, length(p.xz - uLake.xy));
            float dens = uDensity * (hf * (0.25 + 1.6 * n) * (1.0 + 2.2 * lakeF * exp(-max(p.y, 0.0) / 1.2)) + 0.1);
            vec3 light = uAmbient;
            // flashlight
            vec3 lv = p - uSpotPos;
            float ld = length(lv);
            vec3 ldir = lv / ld;
            float cs = dot(ldir, uSpotDir);
            if (cs > uSpotCos.x && ld > 0.3) {
              float cone = smoothstep(uSpotCos.x, uSpotCos.y, cs);
              vec4 sc = uSpotMat * vec4(p, 1.0);
              sc.xyz /= sc.w;
              float sh = 1.0;
              if (sc.z < 1.0 && sc.z > 0.0 && sc.x > 0.0 && sc.x < 1.0 && sc.y > 0.0 && sc.y < 1.0) sh = texture(uSpotShadow, vec3(sc.xy, sc.z - 0.0015));
              // soften the apex: a real beam is not blinding right at the lens
              float apex = smoothstep(0.5, 6.0, ld) * (0.35 + 0.65 * n);
              light += uSpotCol * cone * sh * apex * hg(dot(rd, ldir), phSpotG) / (ld * ld + 2.0);
            }
            // moon
            vec4 mc = uMoonMat * vec4(p, 1.0);
            float msh = 1.0;
            if (mc.x > 0.0 && mc.x < 1.0 && mc.y > 0.0 && mc.y < 1.0 && mc.z < 1.0) msh = texture(uMoonShadow, vec3(mc.xy, mc.z - 0.001));
            light += uMoonCol * msh * phMoon;
            // window light shafts
            for (int k = 0; k < NWIN; k++) {
              vec3 wv = p - uWinPos[k];
              float d2 = dot(wv, wv);
              float facing = dot(wv, uWinDir[k]) * inversesqrt(d2 + 1e-4);
              light += uWinCol * smoothstep(0.1, 0.8, facing) / (d2 + 0.6);
            }
            scat += T * dens * light * stepL;
            T *= exp(-dens * stepL);
          }
          gl_FragColor = vec4(scat, T);
        }`,
      depthTest: false,
      depthWrite: false,
    });
    this.volQuad = new FullScreenQuad(this.volMat);

    this.brightMat = new THREE.ShaderMaterial({
      uniforms: { tScene: { value: null }, tVol: { value: null }, uThreshold: { value: 1.0 } },
      vertexShader: VERT,
      fragmentShader: /* glsl */ `
        uniform sampler2D tScene, tVol; uniform float uThreshold; varying vec2 vUv;
        void main() {
          vec4 vol = texture2D(tVol, vUv);
          vec3 c = texture2D(tScene, vUv).rgb * vol.a + vol.rgb;
          float l = max(c.r, max(c.g, c.b));
          float k = max(l - uThreshold, 0.0) / max(l, 1e-4);
          gl_FragColor = vec4(min(c * k, vec3(40.0)), 1.0);
        }`,
    });
    this.downMat = new THREE.ShaderMaterial({
      uniforms: { tSrc: { value: null }, uTexel: { value: new THREE.Vector2() } },
      vertexShader: VERT,
      fragmentShader: /* glsl */ `
        uniform sampler2D tSrc; uniform vec2 uTexel; varying vec2 vUv;
        void main() {
          vec3 c = texture2D(tSrc, vUv).rgb * 4.0;
          c += texture2D(tSrc, vUv + vec2(-1.0, -1.0) * uTexel).rgb;
          c += texture2D(tSrc, vUv + vec2(1.0, -1.0) * uTexel).rgb;
          c += texture2D(tSrc, vUv + vec2(-1.0, 1.0) * uTexel).rgb;
          c += texture2D(tSrc, vUv + vec2(1.0, 1.0) * uTexel).rgb;
          gl_FragColor = vec4(c / 8.0, 1.0);
        }`,
    });
    this.upMat = new THREE.ShaderMaterial({
      uniforms: { tSrc: { value: null }, uTexel: { value: new THREE.Vector2() } },
      vertexShader: VERT,
      fragmentShader: /* glsl */ `
        uniform sampler2D tSrc; uniform vec2 uTexel; varying vec2 vUv;
        void main() {
          vec3 c = vec3(0.0);
          c += texture2D(tSrc, vUv + vec2(-2.0, 0.0) * uTexel).rgb;
          c += texture2D(tSrc, vUv + vec2(2.0, 0.0) * uTexel).rgb;
          c += texture2D(tSrc, vUv + vec2(0.0, -2.0) * uTexel).rgb;
          c += texture2D(tSrc, vUv + vec2(0.0, 2.0) * uTexel).rgb;
          c += texture2D(tSrc, vUv + vec2(-1.0, -1.0) * uTexel).rgb * 2.0;
          c += texture2D(tSrc, vUv + vec2(1.0, -1.0) * uTexel).rgb * 2.0;
          c += texture2D(tSrc, vUv + vec2(-1.0, 1.0) * uTexel).rgb * 2.0;
          c += texture2D(tSrc, vUv + vec2(1.0, 1.0) * uTexel).rgb * 2.0;
          gl_FragColor = vec4(c / 12.0, 1.0);
        }`,
      blending: THREE.AdditiveBlending,
      depthTest: false,
      depthWrite: false,
      transparent: true,
    });
    this.finalMat = new THREE.ShaderMaterial({
      uniforms: {
        tScene: { value: this.sceneRT.texture },
        tVol: { value: this.volRT.texture },
        tBloom: { value: this.bloomRTs[0].texture },
        uVolTexel: { value: new THREE.Vector2() },
        uBloom: { value: settings.bloom ? 0.12 : 0 },
        uExposure: { value: 1 },
        uTime: { value: 0 },
        uRes: { value: new THREE.Vector2() },
      },
      vertexShader: VERT,
      fragmentShader: /* glsl */ `
        uniform sampler2D tScene, tVol, tBloom; uniform vec2 uVolTexel, uRes; uniform float uBloom, uExposure, uTime;
        varying vec2 vUv;
        vec3 aces(vec3 x) {
          const mat3 m1 = mat3(0.59719, 0.07600, 0.02840, 0.35458, 0.90834, 0.13383, 0.04823, 0.01566, 0.83777);
          const mat3 m2 = mat3(1.60475, -0.10208, -0.00327, -0.53108, 1.10813, -0.07276, -0.07367, -0.00605, 1.07602);
          vec3 v = m1 * x;
          vec3 a = v * (v + 0.0245786) - 0.000090537;
          vec3 b = v * (0.983729 * v + 0.4329510) + 0.238081;
          return clamp(m2 * (a / b), 0.0, 1.0);
        }
        vec3 srgb(vec3 c) { return mix(c * 12.92, 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, step(0.0031308, c)); }
        float hash(vec2 p) { return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453); }
        void main() {
          vec4 vol = texture2D(tVol, vUv + vec2(-0.5, -0.5) * uVolTexel) + texture2D(tVol, vUv + vec2(0.5, -0.5) * uVolTexel)
                   + texture2D(tVol, vUv + vec2(-0.5, 0.5) * uVolTexel) + texture2D(tVol, vUv + vec2(0.5, 0.5) * uVolTexel);
          vol *= 0.25;
          vec3 c = texture2D(tScene, vUv).rgb * vol.a + vol.rgb;
          c += texture2D(tBloom, vUv).rgb * uBloom;
          c *= uExposure;
          // subtle cool shadows / warm highlights grade
          float l = dot(c, vec3(0.2126, 0.7152, 0.0722));
          c = mix(c * vec3(0.92, 0.98, 1.08), c * vec3(1.05, 1.0, 0.94), smoothstep(0.05, 0.6, l));
          c = aces(c * 1.6);
          vec2 q = vUv - 0.5;
          c *= 1.0 - dot(q, q) * 0.9;
          c = srgb(c);
          c += (hash(vUv * uRes + fract(uTime) * 100.0) - 0.5) * 0.035;
          gl_FragColor = vec4(c, 1.0);
        }`,
      depthTest: false,
      depthWrite: false,
    });
  }

  setSize(w: number, h: number) {
    this.width = w;
    this.height = h;
    this.sceneRT.setSize(w, h);
    const vw = Math.max(1, Math.floor(w * this.settings.volScale)), vh = Math.max(1, Math.floor(h * this.settings.volScale));
    this.volRT.setSize(vw, vh);
    this.finalMat.uniforms.uVolTexel.value.set(1 / vw, 1 / vh);
    this.finalMat.uniforms.uRes.value.set(w, h);
    let bw = Math.floor(w / 2), bh = Math.floor(h / 2);
    for (const rt of this.bloomRTs) {
      rt.setSize(Math.max(1, bw), Math.max(1, bh));
      bw = Math.floor(bw / 2);
      bh = Math.floor(bh / 2);
    }
  }

  updateVolumetric(camera: THREE.PerspectiveCamera, L: VolumetricLights, time: number) {
    const u = this.volMat.uniforms;
    u.uInvProj.value.copy(camera.projectionMatrixInverse);
    u.uCamWorld.value.copy(camera.matrixWorld);
    u.uCamPos.value.setFromMatrixPosition(camera.matrixWorld);
    const s = L.spot;
    u.uSpotPos.value.setFromMatrixPosition(s.matrixWorld);
    u.uSpotDir.value.setFromMatrixPosition(s.target.matrixWorld).sub(u.uSpotPos.value).normalize();
    u.uSpotCos.value.set(Math.cos(s.angle), Math.cos(s.angle * (1 - s.penumbra)));
    u.uSpotCol.value.copy(s.color).multiplyScalar(L.spotOn ? s.intensity * 0.08 : 0);
    u.uSpotMat.value.copy(s.shadow.matrix);
    u.uSpotShadow.value = s.shadow.map?.depthTexture ?? null;
    u.uMoonDir.value.copy(L.moon.position).sub(L.moon.target.position).normalize();
    u.uMoonCol.value.copy(L.moon.color).multiplyScalar(L.moon.intensity * 0.55);
    u.uMoonMat.value.copy(L.moon.shadow.matrix);
    u.uMoonShadow.value = L.moon.shadow.map?.depthTexture ?? null;
    L.windows.forEach((w, i) => {
      if (i < 5) {
        u.uWinPos.value[i].copy(w.pos);
        u.uWinDir.value[i].copy(w.dir);
      }
    });
    u.uWinCol.value.copy(L.windowColor);
    u.uTime.value = time;
    u.uFrame.value = this.frame++ % 64;
  }

  render(time: number) {
    const r = this.renderer;
    // volumetrics
    r.setRenderTarget(this.volRT);
    this.volQuad.render(r);
    // bloom
    if (this.settings.bloom) {
      this.quad.material = this.brightMat;
      this.brightMat.uniforms.tScene.value = this.sceneRT.texture;
      this.brightMat.uniforms.tVol.value = this.volRT.texture;
      r.setRenderTarget(this.bloomRTs[0]);
      this.quad.render(r);
      this.quad.material = this.downMat;
      for (let i = 1; i < this.bloomRTs.length; i++) {
        const src = this.bloomRTs[i - 1];
        this.downMat.uniforms.tSrc.value = src.texture;
        this.downMat.uniforms.uTexel.value.set(1 / src.width, 1 / src.height);
        r.setRenderTarget(this.bloomRTs[i]);
        this.quad.render(r);
      }
      this.quad.material = this.upMat;
      for (let i = this.bloomRTs.length - 1; i > 0; i--) {
        const src = this.bloomRTs[i];
        this.upMat.uniforms.tSrc.value = src.texture;
        this.upMat.uniforms.uTexel.value.set(1 / src.width, 1 / src.height);
        r.setRenderTarget(this.bloomRTs[i - 1]);
        r.autoClear = false;
        this.quad.render(r);
        r.autoClear = true;
      }
    }
    this.finalMat.uniforms.uTime.value = time;
    this.finalMat.uniforms.uExposure.value = this.exposure;
    this.quad.material = this.finalMat;
    r.setRenderTarget(null);
    this.quad.render(r);
  }

  set volDensity(v: number) {
    this.volMat.uniforms.uDensity.value = v;
  }
}
