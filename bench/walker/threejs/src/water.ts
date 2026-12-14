import * as THREE from 'three';
import { globalUniforms } from './materials';
import { LAKE, WATER_Y } from './world';

/** Planar-reflection lake with ripple normals, fresnel, flashlight + moon speculars and soft shore. */
export class Water {
  mesh: THREE.Mesh;
  rt: THREE.WebGLRenderTarget;
  private reflCam = new THREE.PerspectiveCamera();
  private textureMatrix = new THREE.Matrix4();
  private scale: number;
  uniforms: Record<string, THREE.IUniform>;

  constructor(normalTex: THREE.Texture, groundTex: THREE.Texture, groundHalf: number, scale: number) {
    this.scale = scale;
    this.rt = new THREE.WebGLRenderTarget(16, 16, { type: THREE.HalfFloatType, samples: 0 });
    this.rt.texture.generateMipmaps = false;
    this.uniforms = {
      uRefl: { value: this.rt.texture },
      uTexMat: { value: this.textureMatrix },
      uNormal: { value: normalTex },
      uGround: { value: groundTex },
      uGroundHalf: { value: groundHalf },
      uTime: globalUniforms.uTime,
      uMoonDir: { value: new THREE.Vector3(0, 1, 0) },
      uMoonCol: { value: new THREE.Color() },
      uSpotPos: { value: new THREE.Vector3() },
      uSpotDir: { value: new THREE.Vector3() },
      uSpotCol: { value: new THREE.Color() },
      uSpotCos: { value: new THREE.Vector2() },
      fogColor: { value: new THREE.Color() },
      fogDensity: { value: 0 },
    };
    const mat = new THREE.ShaderMaterial({
      uniforms: this.uniforms,
      transparent: true,
      depthWrite: true,
      vertexShader: /* glsl */ `
        uniform mat4 uTexMat;
        varying vec4 vRefl; varying vec3 vW; varying float vFogDepth;
        void main() {
          vec4 w = modelMatrix * vec4(position, 1.0);
          vW = w.xyz;
          vRefl = uTexMat * w;
          vec4 mv = viewMatrix * w;
          vFogDepth = -mv.z;
          gl_Position = projectionMatrix * mv;
        }`,
      fragmentShader: /* glsl */ `
        uniform sampler2D uRefl, uNormal, uGround;
        uniform float uGroundHalf, uTime;
        uniform vec3 uMoonDir, uMoonCol, uSpotPos, uSpotDir, uSpotCol;
        uniform vec2 uSpotCos;
        uniform vec3 fogColor; uniform float fogDensity;
        varying vec4 vRefl; varying vec3 vW; varying float vFogDepth;
        void main() {
          vec2 uv = vW.xz;
          vec3 n1 = texture2D(uNormal, uv * 0.11 + vec2(uTime * 0.012, uTime * 0.007)).xyz * 2.0 - 1.0;
          vec3 n2 = texture2D(uNormal, uv * 0.23 - vec2(uTime * 0.009, -uTime * 0.013)).xyz * 2.0 - 1.0;
          vec3 n3 = texture2D(uNormal, uv * 0.9 + vec2(uTime * 0.03, uTime * 0.02)).xyz * 2.0 - 1.0;
          vec3 nn = normalize(vec3(n1.xy + n2.xy + n3.xy * 0.4, 6.0));
          vec3 N = normalize(vec3(nn.x, nn.z, nn.y));
          vec3 V = normalize(cameraPosition - vW);
          float camDist = length(cameraPosition - vW);
          vec2 distort = N.xz * 0.045 / (1.0 + camDist * 0.04);
          vec3 refl = texture2D(uRefl, vRefl.xy / vRefl.w + distort).rgb;
          float cosT = max(dot(N, V), 0.0);
          float F = 0.02 + 0.98 * pow(1.0 - cosT, 5.0);
          F = mix(F, 1.0, 0.25);
          vec3 deep = vec3(0.004, 0.007, 0.009);
          vec3 col = mix(deep, refl, F);
          // moon specular glitter
          vec3 H = normalize(uMoonDir + V);
          col += uMoonCol * pow(max(dot(N, H), 0.0), 600.0) * 18.0;
          // flashlight
          vec3 L = uSpotPos - vW; float d = length(L); L /= d;
          float cone = smoothstep(uSpotCos.x, uSpotCos.y, dot(-L, uSpotDir));
          float att = cone / (1.0 + d * d * 0.08);
          vec3 Hs = normalize(L + V);
          col += uSpotCol * att * (pow(max(dot(N, Hs), 0.0), 300.0) * 3.0 + 0.015 * max(dot(N, L), 0.0));
          // shore softness from baked bed height
          vec4 gd = texture2D(uGround, (vW.xz + uGroundHalf) / (2.0 * uGroundHalf));
          float depth = ${WATER_Y.toFixed(2)} - gd.r;
          float alpha = smoothstep(0.0, 0.35, depth);
          col = mix(col, col + vec3(0.02, 0.025, 0.03) * (1.0 - smoothstep(0.0, 0.12, depth)), 0.5);
          float fogF = 1.0 - exp(-fogDensity * fogDensity * vFogDepth * vFogDepth);
          col = mix(col, fogColor, fogF);
          gl_FragColor = vec4(col, alpha);
        }`,
    });
    const geo = new THREE.CircleGeometry(LAKE.r + 14, 96);
    geo.rotateX(-Math.PI / 2);
    this.mesh = new THREE.Mesh(geo, mat);
    this.mesh.position.set(LAKE.x, WATER_Y, LAKE.z);
    this.mesh.renderOrder = 1;
    this.mesh.name = 'water';
  }

  setSize(w: number, h: number) {
    this.rt.setSize(Math.max(64, Math.floor(w * this.scale)), Math.max(64, Math.floor(h * this.scale)));
  }

  /** Render the mirrored scene (same math as three's Reflector). Caller hides objects that must not appear. */
  renderReflection(renderer: THREE.WebGLRenderer, scene: THREE.Scene, camera: THREE.PerspectiveCamera) {
    const cam = this.reflCam;
    if (camera.position.y < WATER_Y + 0.05) return;
    const normal = new THREE.Vector3(0, 1, 0);
    const mirrorPos = new THREE.Vector3(camera.position.x, WATER_Y, camera.position.z);
    const camPos = camera.position.clone();
    const rot = new THREE.Matrix4().extractRotation(camera.matrixWorld);
    const view = new THREE.Vector3().subVectors(mirrorPos, camPos).reflect(normal).negate().add(mirrorPos);
    const look = new THREE.Vector3(0, 0, -1).applyMatrix4(rot).add(camPos);
    const target = new THREE.Vector3().subVectors(mirrorPos, look).reflect(normal).negate().add(mirrorPos);
    cam.position.copy(view);
    cam.up.set(0, 1, 0).applyMatrix4(rot).reflect(normal);
    cam.lookAt(target);
    cam.far = camera.far;
    cam.updateMatrixWorld();
    cam.projectionMatrix.copy(camera.projectionMatrix);
    cam.projectionMatrix.elements[8] *= -1;
    cam.projectionMatrix.elements[12] *= -1;
    this.textureMatrix.set(0.5, 0, 0, 0.5, 0, 0.5, 0, 0.5, 0, 0, 0.5, 0.5, 0, 0, 0, 1);
    this.textureMatrix.multiply(cam.projectionMatrix).multiply(cam.matrixWorldInverse);
    const plane = new THREE.Plane().setFromNormalAndCoplanarPoint(normal, mirrorPos);
    plane.applyMatrix4(cam.matrixWorldInverse);
    const cp = new THREE.Vector4(plane.normal.x, plane.normal.y, plane.normal.z, plane.constant);
    const P = cam.projectionMatrix;
    const q = new THREE.Vector4(
      (Math.sign(cp.x) + P.elements[8]) / P.elements[0],
      (Math.sign(cp.y) + P.elements[9]) / P.elements[5],
      -1.0,
      (1.0 + P.elements[10]) / P.elements[14],
    );
    cp.multiplyScalar(2.0 / cp.dot(q));
    P.elements[2] = cp.x;
    P.elements[6] = cp.y;
    P.elements[10] = cp.z + 1.0 - 0.003;
    P.elements[14] = cp.w;
    cam.projectionMatrixInverse.copy(P).invert();
    cam.layers.mask = camera.layers.mask;

    const prevRT = renderer.getRenderTarget();
    this.mesh.visible = false;
    renderer.setRenderTarget(this.rt);
    renderer.state.buffers.depth.setMask(true);
    renderer.clear();
    renderer.render(scene, cam);
    renderer.setRenderTarget(prevRT);
    this.mesh.visible = true;
  }
}
