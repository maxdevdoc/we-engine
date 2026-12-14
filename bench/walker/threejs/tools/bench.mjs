// Usage: node tools/bench.mjs <url> [--uncapped] [--headed] [--mobile]
import { chromium } from 'playwright-core';
const args = process.argv.slice(2);
const url = args.find((a) => !a.startsWith('--'));
const flags = ['--use-angle=metal', '--enable-gpu', '--ignore-gpu-blocklist'];
if (args.includes('--uncapped')) flags.push('--disable-gpu-vsync', '--disable-frame-rate-limit');
const browser = await chromium.launch({
  executablePath: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  headless: !args.includes('--headed'),
  args: flags,
});
const ctx = args.includes('--mobile')
  ? await browser.newContext({ viewport: { width: 852, height: 393 }, deviceScaleFactor: 3, isMobile: true, hasTouch: true, userAgent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1' })
  : await browser.newContext({ viewport: { width: 1440, height: 900 } });
const page = await ctx.newPage();
const errs = [];
page.on('pageerror', (e) => errs.push(e.message));
page.on('console', (m) => { if (m.type() === 'error') errs.push(m.text().slice(0, 300)); });
await page.goto(url);
await page.waitForFunction(() => document.title === 'BENCH DONE', null, { timeout: 180000 });
const r = await page.evaluate(() => window.__benchResult);
console.log(JSON.stringify(r, null, 1));
if (errs.length) console.log('ERRORS', errs.slice(0, 5));
await browser.close();
