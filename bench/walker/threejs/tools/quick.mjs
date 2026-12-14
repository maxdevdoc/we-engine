// quick uncapped fps at the start pose for several URL variants
import { chromium } from 'playwright-core';
const base = process.argv[2];
const variants = process.argv.slice(3);
const browser = await chromium.launch({ executablePath: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', headless: true, args: ['--use-angle=metal', '--enable-gpu', '--ignore-gpu-blocklist', '--disable-gpu-vsync', '--disable-frame-rate-limit'] });
for (const v of variants) {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  await page.goto(base + '?scale=1.5&shot=1&' + v);
  await page.waitForFunction(() => window.__firstFrame);
  await page.waitForTimeout(1500);
  const r = await page.evaluate(async () => {
    const log = window.__game.renderLog; const n0 = log.length; await new Promise((r) => setTimeout(r, 3000));
    const seg = log.slice(n0 + 1); return seg.reduce((a, e) => a + e.dt, 0) / seg.length;
  });
  console.log(v.padEnd(30), r.toFixed(2), 'ms');
  await page.close();
}
await browser.close();
