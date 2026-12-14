import * as THREE from 'three';
import { grassDensity, lakeMask, pathDist, terrainHeight, WORLD_HALF, CABIN, PORCH } from './world';
import { patch } from './materials';
import { fbm2, smoothstep } from './noise';

export function buildTerrain(segments: number, tex: { diff: THREE.Texture; nor: THREE.Texture }) {
  const size = WORLD_HALF * 2;
  const g = new THREE.PlaneGeometry(size, size, segments, segments);
  g.rotateX(-Math.PI / 2);
  const pos = g.attributes.position;
  const col = new Float32Array(pos.count * 3);
  for (let i = 0; i < pos.count; i++) {
    const x = pos.getX(i), z = pos.getZ(i);
    pos.setY(i, terrainHeight(x, z));
    const grass = grassDensity(x, z);
    const lx = Math.abs(x - CABIN.x), lz = z - CABIN.z;
    const nearCabin = lx < CABIN.w / 2 + 1.2 && lz > -CABIN.d / 2 - 1.2 && lz < PORCH.z1 + 1.5 ? 1 : 0;
    const dirt = Math.max(1 - smoothstep(0.5, 1.8, pathDist(x, z)), nearCabin * 0.7);
    const wet = smoothstep(0.1, 0.6, lakeMask(x, z));
    col[i * 3] = grass;
    col[i * 3 + 1] = dirt;
    col[i * 3 + 2] = wet;
  }
  g.setAttribute('color', new THREE.BufferAttribute(col, 3));
  g.computeVertexNormals();
  // world-scaled uv
  const uv = g.attributes.uv;
  for (let i = 0; i < pos.count; i++) uv.setXY(i, pos.getX(i) * 0.33, pos.getZ(i) * 0.33);

  const mat = new THREE.MeshStandardMaterial({
    map: tex.diff,
    normalMap: tex.nor,
    normalScale: new THREE.Vector2(1.2, 1.2),
    roughness: 0.95,
    vertexColors: true,
  });
  patch(mat, 'terrain', (s) => {
    s.fragmentShader = s.fragmentShader
      .replace(
        '#include <color_fragment>',
        `// vColor holds (grass, dirt, wet) masks, not a colour`,
      )
      .replace(
        '#include <map_fragment>',
        `vec3 masks = vColor.rgb;
        vec4 g1 = texture2D(map, vMapUv);
        vec4 g2 = texture2D(map, vMapUv * 0.27 + 0.13);
        vec3 alb = mix(g1.rgb, g2.rgb, 0.4);
        vec3 grassTint = alb * vec3(0.55, 0.85, 0.42);
        vec3 dirtTint = alb * vec3(0.85, 0.75, 0.62) * 0.8;
        vec3 mudTint = alb * vec3(0.35, 0.32, 0.28);
        vec3 c = mix(alb, grassTint, masks.r * 0.8);
        c = mix(c, dirtTint, masks.g);
        c = mix(c, mudTint, masks.b);
        diffuseColor.rgb *= c;`,
      )
      .replace(
        '#include <roughnessmap_fragment>',
        `float roughnessFactor = mix(roughness, 0.35, masks.b);`,
      );
  });
  const mesh = new THREE.Mesh(g, mat);
  mesh.receiveShadow = true;
  mesh.castShadow = false;
  mesh.name = 'terrain';
  return mesh;
}

/** Height (R) + grass density (G) baked into a half-float texture for GPU grass placement. */
export function bakeGroundTexture(half: number, res: number) {
  const data = new Uint16Array(res * res * 4);
  const toHalf = THREE.DataUtils.toHalfFloat;
  for (let j = 0; j < res; j++)
    for (let i = 0; i < res; i++) {
      const x = -half + ((i + 0.5) / res) * half * 2;
      const z = -half + ((j + 0.5) / res) * half * 2;
      const k = (j * res + i) * 4;
      data[k] = toHalf(terrainHeight(x, z));
      data[k + 1] = toHalf(grassDensity(x, z));
      data[k + 2] = toHalf(0.5 + 0.5 * fbm2(x * 0.05, z * 0.05, 2));
      data[k + 3] = toHalf(1);
    }
  const t = new THREE.DataTexture(data, res, res, THREE.RGBAFormat, THREE.HalfFloatType);
  t.magFilter = THREE.LinearFilter;
  t.minFilter = THREE.LinearFilter;
  t.needsUpdate = true;
  return t;
}
