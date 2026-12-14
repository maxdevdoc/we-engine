const ua = navigator.userAgent;
export const IS_MOBILE = /iPhone|iPad|iPod|Android/i.test(ua) || (navigator.maxTouchPoints > 1 && /Macintosh/.test(ua));
export const params = new URLSearchParams(location.search);

export interface Quality {
  name: 'high' | 'low';
  renderScale: number; // x CSS pixels
  minScale: number;
  maxScale: number;
  terrainSeg: number;
  treeLod: [number, number, number];
  rockLod: [number, number, number];
  smallLod: number; // ferns/stumps max distance
  grassBlades: number;
  grassRange: number;
  spotShadow: number;
  moonShadow: number;
  lampShadow: number;
  volSteps: number;
  volScale: number;
  msaa: number;
  reflScale: number;
  reflEvery: number;
  targetFps: number;
  bloom: boolean;
  cabinHi: boolean;
}

const HIGH: Quality = {
  name: 'high',
  renderScale: 1.3,
  minScale: 0.75,
  maxScale: 1.5,
  terrainSeg: 320,
  treeLod: [16, 55, 230],
  rockLod: [14, 45, 140],
  smallLod: 45,
  grassBlades: 3200,
  grassRange: 32,
  spotShadow: 1024,
  moonShadow: 2048,
  lampShadow: 512,
  volSteps: 28,
  volScale: 0.5,
  msaa: 4,
  reflScale: 0.5,
  reflEvery: 1,
  targetFps: 60,
  bloom: true,
  cabinHi: true,
};

const LOW: Quality = {
  name: 'low',
  renderScale: 1.15,
  minScale: 0.7,
  maxScale: 1.3,
  terrainSeg: 180,
  treeLod: [10, 34, 125],
  rockLod: [8, 28, 90],
  smallLod: 26,
  grassBlades: 1100,
  grassRange: 18,
  spotShadow: 512,
  moonShadow: 1024,
  lampShadow: 256,
  volSteps: 14,
  volScale: 0.34,
  msaa: 2,
  reflScale: 0.3,
  reflEvery: 2,
  targetFps: 30,
  bloom: true,
  cabinHi: false,
};

export function pickQuality(): Quality {
  const q = params.get('q');
  const base = q === 'low' ? LOW : q === 'high' ? HIGH : IS_MOBILE ? LOW : HIGH;
  const out = { ...base };
  if (params.get('scale')) out.renderScale = out.maxScale = parseFloat(params.get('scale')!);
  if (params.get('fps')) out.targetFps = parseFloat(params.get('fps')!);
  return out;
}
