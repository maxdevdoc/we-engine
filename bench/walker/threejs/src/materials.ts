import * as THREE from 'three';

export const globalUniforms = {
  uTime: { value: 0 },
  uWind: { value: 1 },
};

type Patch = (shader: THREE.WebGLProgramParametersWithUniforms) => void;

export function patch(mat: THREE.Material, key: string, fn: Patch) {
  const prev = mat.onBeforeCompile;
  mat.onBeforeCompile = (s, r) => {
    prev.call(mat, s, r);
    fn(s);
  };
  const prevKey = mat.customProgramCacheKey.bind(mat);
  mat.customProgramCacheKey = () => prevKey() + '|' + key;
  return mat;
}

/** Vertex wind sway driven by a per-vertex `sway` attribute. */
export function addWind(mat: THREE.Material, strength = 1) {
  return patch(mat, 'wind' + strength, (s) => {
    s.uniforms.uTime = globalUniforms.uTime;
    s.uniforms.uWind = globalUniforms.uWind;
    s.vertexShader = s.vertexShader
      .replace('#include <common>', '#include <common>\nattribute float sway;\nuniform float uTime;\nuniform float uWind;')
      .replace(
        '#include <begin_vertex>',
        `#include <begin_vertex>
        {
          vec3 io = vec3(0.0);
          #ifdef USE_INSTANCING
            io = instanceMatrix[3].xyz;
          #endif
          float ph = io.x * 0.21 + io.z * 0.17;
          float w = sway * uWind * ${strength.toFixed(2)};
          float gust = 0.6 + 0.4 * sin(uTime * 0.35 + io.x * 0.02);
          transformed.x += w * gust * (sin(uTime * 1.3 + ph + position.y * 0.25) * 0.07 + sin(uTime * 3.1 + position.x * 2.0) * 0.015);
          transformed.z += w * gust * (cos(uTime * 1.1 + ph + position.y * 0.2) * 0.05 + cos(uTime * 2.7 + position.z * 2.0) * 0.015);
        }`,
      );
  });
}

/** Foliage: no back-face normal flip (rounded crown normals), alpha mip compensation, subtle translucency. */
export function foliageMaterial(map: THREE.Texture, color: THREE.ColorRepresentation, a2c: boolean) {
  const m = new THREE.MeshStandardMaterial({
    map,
    color,
    alphaTest: 0.42,
    side: THREE.DoubleSide,
    roughness: 0.82,
    metalness: 0,
    alphaToCoverage: a2c,
  });
  addWind(m, 1);
  patch(m, 'foliage', (s) => {
    s.fragmentShader = s.fragmentShader
      .replace(
        '#include <normal_fragment_begin>',
        THREE.ShaderChunk.normal_fragment_begin.replace('float faceDirection = gl_FrontFacing ? 1.0 : - 1.0;', 'float faceDirection = 1.0;'),
      )
      .replace(
        '#include <alphatest_fragment>',
        `#ifdef USE_MAP
          { vec2 dx = dFdx(vMapUv * 256.0), dy = dFdy(vMapUv * 256.0);
            float lod = max(0.0, 0.5 * log2(max(dot(dx, dx), dot(dy, dy))));
            diffuseColor.a *= 1.0 + lod * 0.5; }
        #endif
        #include <alphatest_fragment>`,
      );
  });
  return m;
}

/** World-space triplanar albedo (+ optional moss on up-facing surfaces). */
export function triplanarMaterial(tex: THREE.Texture, scale: number, color: THREE.ColorRepresentation, moss: number, normalTex?: THREE.Texture) {
  const m = new THREE.MeshStandardMaterial({ color, roughness: 0.92, metalness: 0 });
  patch(m, 'tri' + scale + moss + !!normalTex, (s) => {
    s.uniforms.tpMap = { value: tex };
    s.uniforms.tpNor = { value: normalTex ?? null };
    s.vertexShader = s.vertexShader
      .replace('#include <common>', '#include <common>\nvarying vec3 vTpPos;\nvarying vec3 vTpNrm;')
      .replace(
        '#include <project_vertex>',
        `#include <project_vertex>
        {
          vec4 tw = vec4(transformed, 1.0);
          mat3 nm = mat3(modelMatrix);
          #ifdef USE_INSTANCING
            tw = instanceMatrix * tw;
            nm = nm * mat3(instanceMatrix);
          #endif
          vTpPos = (modelMatrix * tw).xyz;
          vTpNrm = normalize(nm * objectNormal);
        }`,
      );
    s.fragmentShader = s.fragmentShader
      .replace('#include <common>', `#include <common>\nvarying vec3 vTpPos;\nvarying vec3 vTpNrm;\nuniform sampler2D tpMap;\n${normalTex ? 'uniform sampler2D tpNor;' : ''}`)
      .replace(
        '#include <map_fragment>',
        `vec3 tpN = normalize(vTpNrm);
        vec3 tpB = pow(abs(tpN), vec3(4.0)); tpB /= dot(tpB, vec3(1.0));
        float tpS = ${scale.toFixed(3)};
        vec3 tpC = texture2D(tpMap, vTpPos.zy * tpS).rgb * tpB.x + texture2D(tpMap, vTpPos.xz * tpS).rgb * tpB.y + texture2D(tpMap, vTpPos.xy * tpS).rgb * tpB.z;
        // texture is sRGB-decoded by the GPU
        float mossAmt = ${moss.toFixed(2)} * smoothstep(0.45, 0.85, tpN.y + (tpC.g - 0.25) * 0.8);
        tpC = mix(tpC, vec3(0.05, 0.08, 0.025), mossAmt);
        diffuseColor.rgb *= tpC;`,
      );
    if (normalTex) {
      s.fragmentShader = s.fragmentShader.replace(
        '#include <normal_fragment_maps>',
        `{
          vec3 nx = texture2D(tpNor, vTpPos.zy * tpS).xyz * 2.0 - 1.0;
          vec3 ny = texture2D(tpNor, vTpPos.xz * tpS).xyz * 2.0 - 1.0;
          vec3 nz = texture2D(tpNor, vTpPos.xy * tpS).xyz * 2.0 - 1.0;
          // whiteout blend in world space
          vec3 wn = normalize(tpN + (vec3(0.0, nx.y, nx.x) * tpB.x + vec3(ny.x, 0.0, ny.y) * tpB.y + vec3(nz.x, nz.y, 0.0) * tpB.z) * 0.8);
          normal = normalize((viewMatrix * vec4(wn, 0.0)).xyz);
        }`,
      );
    }
  });
  return m;
}
