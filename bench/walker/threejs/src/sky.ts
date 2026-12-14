import * as THREE from 'three';
import { globalUniforms } from './materials';

export function buildSky(moonDir: THREE.Vector3, noiseTex: THREE.Texture) {
  const mat = new THREE.ShaderMaterial({
    uniforms: {
      uMoonDir: { value: moonDir.clone().normalize() },
      uTime: globalUniforms.uTime,
      uNoise: { value: noiseTex },
    },
    vertexShader: /* glsl */ `
      varying vec3 vDir;
      void main() {
        vDir = normalize(position);
        vec4 p = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
        gl_Position = p.xyww; // at far plane
      }`,
    fragmentShader: /* glsl */ `
      uniform vec3 uMoonDir; uniform float uTime; uniform sampler2D uNoise;
      varying vec3 vDir;
      float hash(vec3 p) { p = fract(p * 0.3183099 + 0.1); p *= 17.0; return fract(p.x * p.y * p.z * (p.x + p.y + p.z)); }
      void main() {
        vec3 d = normalize(vDir);
        float h = max(d.y, 0.0);
        vec3 zen = vec3(0.004, 0.008, 0.022);
        vec3 hor = vec3(0.025, 0.035, 0.06);
        vec3 col = mix(hor, zen, pow(h, 0.45));
        float md = dot(d, uMoonDir);
        // moon glow
        col += vec3(0.25, 0.32, 0.45) * pow(max(md, 0.0), 180.0) * 0.6;
        col += vec3(0.06, 0.08, 0.12) * pow(max(md, 0.0), 12.0);
        // stars
        vec3 sp = d * 220.0;
        vec3 cell = floor(sp);
        float s = hash(cell);
        float star = step(0.9965, s) * smoothstep(0.5, 0.0, length(fract(sp) - 0.5));
        star *= 0.6 + 0.4 * sin(uTime * (2.0 + s * 5.0) + s * 40.0);
        col += vec3(0.9, 0.95, 1.0) * star * 1.4 * smoothstep(0.02, 0.25, d.y);
        // moon disc
        float ang = acos(clamp(md, -1.0, 1.0));
        float R = 0.028;
        if (ang < R) {
          vec3 t1 = normalize(cross(uMoonDir, vec3(0.0, 1.0, 0.0)));
          vec3 t2 = cross(t1, uMoonDir);
          vec2 uv = vec2(dot(d, t1), dot(d, t2)) / R;
          float limb = sqrt(max(0.0, 1.0 - dot(uv, uv)));
          float maria = texture2D(uNoise, uv * 0.35 + 0.3).r;
          col = vec3(1.0, 0.97, 0.9) * (3.5 + 2.0 * smoothstep(0.35, 0.65, maria)) * (0.55 + 0.45 * limb);
        }
        // clouds
        if (d.y > 0.0) {
          vec2 cuv = d.xz / (d.y + 0.15) * 0.25 + vec2(uTime * 0.002, uTime * 0.001);
          float c = texture2D(uNoise, cuv).r * 0.6 + texture2D(uNoise, cuv * 2.7).r * 0.4;
          c = smoothstep(0.45, 0.85, c) * smoothstep(0.0, 0.25, d.y);
          vec3 cc = vec3(0.03, 0.04, 0.06) + vec3(0.25, 0.3, 0.38) * pow(max(md, 0.0), 30.0);
          col = mix(col, cc, c * 0.85);
        }
        gl_FragColor = vec4(col, 1.0);
      }`,
    depthWrite: false,
    side: THREE.BackSide,
    fog: false,
  });
  const mesh = new THREE.Mesh(new THREE.SphereGeometry(800, 32, 16), mat);
  mesh.frustumCulled = false;
  mesh.renderOrder = -10;
  mesh.name = 'sky';
  return mesh;
}
