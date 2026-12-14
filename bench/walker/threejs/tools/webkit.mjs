// WebKit (Playwright build, Safari engine) run: shot + bench. Usage: node tools/webkit.mjs <url> <out.png> [--headed] [--iphone]
import { webkit } from 'playwright-core';
const [url, out] = process.argv.slice(2);
const browser = await webkit.launch({ headless: !process.argv.includes('--headed') });
const iphone = process.argv.includes('--iphone');
const ctx = await browser.newContext(iphone
  ? { viewport: { width: 852, height: 393 }, deviceScaleFactor: 3, isMobile: true, hasTouch: true }
  : { viewport: { width: 1440, height: 900 } });
const page = await ctx.newPage();
const errs = [];
page.on('pageerror', (e) => errs.push('pageerror ' + e.message));
page.on('console', (m) => { if (m.type() === 'error' || m.type() === 'warning') errs.push(m.text().slice(0, 300)); });
await page.goto(url);
await page.waitForFunction(() => window.__firstFrame || document.querySelector('#loading .label')?.textContent?.startsWith('Error'), null, { timeout: 180000 });
console.log('label', await page.evaluate(() => document.querySelector('#loading .label').textContent), 'ff', await page.evaluate(() => window.__firstFrame), JSON.stringify(await page.evaluate(() => window.__phases)), await page.evaluate(() => window.__game.renderer.info.programs.length));
await page.evaluate(() => document.getElementById('start').classList.add('hidden'));
await page.waitForTimeout(3000);
await page.screenshot({ path: out });
if (url.includes('bench')) {
  await page.waitForFunction(() => document.title === 'BENCH DONE', null, { timeout: 180000 });
  console.log(JSON.stringify(await page.evaluate(() => window.__benchResult), null, 1));
}
console.log(errs.slice(0, 10).join('\n'));
await browser.close();
