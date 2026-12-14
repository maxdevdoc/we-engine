// Usage: node tools/shot.mjs <url> <out.png> [x z yaw pitch] [--headed] [--flash=0]
import { chromium } from 'playwright-core';
const args = process.argv.slice(2);
const headed = args.includes('--headed');
const flashOff = args.includes('--flash=0');
const pos = args.filter((a) => !a.startsWith('--'));
const [url, out, x, z, yaw, pitch] = pos;
const browser = await chromium.launch({
  executablePath: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  headless: !headed,
  args: ['--use-angle=metal', '--enable-gpu', '--ignore-gpu-blocklist', '--enable-unsafe-swiftshader=false'],
});
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
const logs = [];
page.on('console', (m) => logs.push(`[${m.type()}] ${m.text()}`));
page.on('pageerror', (e) => logs.push(`[pageerror] ${e.message}`));
const t0 = Date.now();
await page.goto(url);
await page.waitForFunction(() => window.__firstFrame, null, { timeout: 120000 });
console.log('first frame after', Date.now() - t0, 'ms; in-page', await page.evaluate(() => Math.round(window.__firstFrame)));
if (x !== undefined) await page.evaluate(([x, z, yaw, pitch]) => window.__game.setPose(+x, +z, +yaw, +pitch), [x, z, yaw, pitch]);
if (flashOff) await page.evaluate(() => window.__game.setFlash(false));
await page.evaluate(() => document.getElementById('start').classList.add('hidden'));
await page.waitForTimeout(2500);
await page.screenshot({ path: out });
const info = await page.evaluate(() => ({ ...window.__game.info, src: window.__game.sourceTris(), gl: (() => { const gl = window.__game.renderer.getContext(); const e = gl.getExtension('WEBGL_debug_renderer_info'); return e ? gl.getParameter(e.UNMASKED_RENDERER_WEBGL) : '?'; })() }));
console.log(JSON.stringify(info));
console.log(logs.filter((l) => !l.includes('[vite]') && !l.includes('useProgram')).map((l) => l.split('\n').filter((s) => /ERROR|error|warn|pageerror|THREE/i.test(s)).join('\n')).filter(Boolean).slice(0, 30).join('\n'));
await browser.close();
