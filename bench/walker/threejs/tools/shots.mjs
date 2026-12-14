// Usage: node tools/shots.mjs <url> <outdir> [--small] ; poses below
import { chromium } from 'playwright-core';
import { execSync } from 'node:child_process';
const [url, outdir] = process.argv.slice(2);
const small = process.argv.includes('--small');
const only = (process.argv.find((a) => a.startsWith('--only=')) || '').slice(7).split(',').filter(Boolean);
const poses = [
  ['01-start', -17, -21, 3.76, -0.06, true],
  ['02-cabin-front', 7.5, 9.5, 0.62, 0.03, false],
  ['03-porch-lake', -1.6, 4.4, 2.95, -0.1, true],
  ['04-interior', 1.2, 1.6, 0.9, -0.25, false],
  ['05-lake-shore', 16, 14, 3.6, -0.08, true],
  ['06-forest', -45, -30, 0.9, 0.05, true],
  ['07-back-window', -3, -9, 3.3, 0.05, false],
].filter((p) => !only.length || only.some((o) => p[0].startsWith(o)));
const browser = await chromium.launch({
  executablePath: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  headless: true,
  args: ['--use-angle=metal', '--enable-gpu', '--ignore-gpu-blocklist'],
});
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
const errs = [];
page.on('pageerror', (e) => errs.push(e.message));
page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text().slice(0, 400)); });
await page.goto(url);
await page.waitForFunction(() => window.__firstFrame, null, { timeout: 120000 });
await page.evaluate(() => document.getElementById('start').classList.add('hidden'));
for (const [name, x, z, yaw, pitch, flash] of poses) {
  await page.evaluate(([x, z, yaw, pitch, flash]) => { window.__game.setPose(x, z, yaw, pitch); window.__game.setFlash(flash); }, [x, z, yaw, pitch, flash]);
  await page.waitForTimeout(1800);
  const f = `${outdir}/${name}.png`;
  await page.screenshot({ path: f });
  if (small) execSync(`sips -Z 800 ${f} --out ${f.replace('.png', '-s.jpg')} -s format jpeg >/dev/null`);
}
if (errs.length) console.log('ERRORS', errs.slice(0, 5));
await browser.close();
