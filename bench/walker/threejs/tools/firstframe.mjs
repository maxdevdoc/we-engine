// First-frame time under CPU + network throttling (rough phone-on-Wi-Fi proxy). Usage: node tools/firstframe.mjs <url> <cpuRate> <mbps>
import { chromium } from 'playwright-core';
const [url, rate = '4', mbps = '20'] = process.argv.slice(2);
const browser = await chromium.launch({ executablePath: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', headless: true, args: ['--use-angle=metal', '--enable-gpu', '--ignore-gpu-blocklist'] });
const ctx = await browser.newContext({ viewport: { width: 852, height: 393 }, deviceScaleFactor: 3, isMobile: true, hasTouch: true, userAgent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1' });
const page = await ctx.newPage();
const cdp = await ctx.newCDPSession(page);
await cdp.send('Network.enable');
await cdp.send('Network.setCacheDisabled', { cacheDisabled: true });
await cdp.send('Network.emulateNetworkConditions', { offline: false, latency: 30, downloadThroughput: (+mbps * 1e6) / 8, uploadThroughput: 5e6 / 8 });
await cdp.send('Emulation.setCPUThrottlingRate', { rate: +rate });
const t0 = Date.now();
await page.goto(url);
await page.waitForFunction(() => window.__firstFrame, null, { timeout: 120000 });
const wall = Date.now() - t0;
const r = await page.evaluate(() => ({ ff: Math.round(window.__firstFrame), phases: window.__phases, bytes: performance.getEntriesByType('resource').reduce((a, e) => a + (e.transferSize || 0), 0) + (performance.getEntriesByType('navigation')[0]?.transferSize || 0) }));
console.log(JSON.stringify({ cpuRate: +rate, mbps: +mbps, wallMs: wall, ...r }));
await browser.close();
