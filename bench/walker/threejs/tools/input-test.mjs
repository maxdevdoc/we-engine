// Input smoke test: keyboard (desktop) and touch stick / swipe / flashlight button (mobile emulation).
import { chromium } from 'playwright-core';
const base = process.argv[2] || 'http://localhost:5173/';
const browser = await chromium.launch({ executablePath: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', headless: true, args: ['--use-angle=metal'] });
const pos = (p) => p.evaluate(() => { const g = window.__game; return { x: +g.player.pos.x.toFixed(2), z: +g.player.pos.z.toFixed(2), yaw: +g.player.yaw.toFixed(2), light: g.renderer && document.body.className }; });
// desktop
{
  const page = await browser.newPage({ viewport: { width: 1000, height: 600 } });
  await page.goto(base);
  await page.waitForFunction(() => window.__firstFrame);
  await page.mouse.click(500, 300);
  const a = await pos(page);
  await page.keyboard.down('KeyW'); await page.waitForTimeout(1000); await page.keyboard.up('KeyW');
  const b = await pos(page);
  await page.keyboard.down('ShiftLeft'); await page.keyboard.down('KeyW'); await page.waitForTimeout(1000); await page.keyboard.up('KeyW'); await page.keyboard.up('ShiftLeft');
  const c = await pos(page);
  console.log('desktop walk 1s:', Math.hypot(b.x - a.x, b.z - a.z).toFixed(2), 'm; run 1s:', Math.hypot(c.x - b.x, c.z - b.z).toFixed(2), 'm');
  await page.close();
}
// touch
{
  const ctx = await browser.newContext({ viewport: { width: 852, height: 393 }, deviceScaleFactor: 3, isMobile: true, hasTouch: true });
  const page = await ctx.newPage();
  await page.goto(base);
  await page.waitForFunction(() => window.__firstFrame);
  const cdp = await ctx.newCDPSession(page);
  const t = (type, pts) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints: pts });
  await t('touchStart', [{ x: 400, y: 200, id: 9 }]); await t('touchEnd', []); // dismiss "tap to start"
  await page.waitForTimeout(700);
  const a = await pos(page);
  await t('touchStart', [{ x: 150, y: 300, id: 1 }]);
  for (let i = 0; i < 10; i++) { await t('touchMove', [{ x: 150, y: 300 - i * 4, id: 1 }]); await page.waitForTimeout(16); }
  await page.waitForTimeout(1000);
  await t('touchEnd', []);
  const b = await pos(page);
  await t('touchStart', [{ x: 600, y: 200, id: 2 }]);
  for (let i = 0; i < 10; i++) { await t('touchMove', [{ x: 600 + i * 10, y: 200, id: 2 }]); await page.waitForTimeout(16); }
  await t('touchEnd', []);
  const c = await pos(page);
  const before = await page.evaluate(() => window.__game.scene.getObjectByProperty('isSpotLight', true).intensity);
  const btn = await page.$('#lightBtn');
  const box = await btn.boundingBox();
  await t('touchStart', [{ x: box.x + 30, y: box.y + 30, id: 3 }]); await t('touchEnd', []);
  await page.waitForTimeout(200);
  const after = await page.evaluate(() => window.__game.scene.getObjectByProperty('isSpotLight', true).intensity);
  console.log('touch stick moved:', Math.hypot(b.x - a.x, b.z - a.z).toFixed(2), 'm; swipe yaw change:', (c.yaw - b.yaw).toFixed(2), '; flashlight intensity', before.toFixed(0), '->', after.toFixed(0), '; body class:', c.light);
}
await browser.close();
