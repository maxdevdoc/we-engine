// Renders the app icon (procedural SVG) to PNGs via headless Chrome.
import { chromium } from 'playwright-core';
const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512">
<defs><radialGradient id="m" cx="0.68" cy="0.3" r="0.6"><stop offset="0" stop-color="#3a4f78"/><stop offset="1" stop-color="#05070c"/></radialGradient>
<radialGradient id="w" cx="0.5" cy="0.5" r="0.5"><stop offset="0" stop-color="#ffcf7a"/><stop offset="1" stop-color="#ff8a2a" stop-opacity="0"/></radialGradient></defs>
<rect width="512" height="512" fill="url(#m)"/>
<circle cx="350" cy="150" r="46" fill="#f3ecdc"/>
<g fill="#020305">
<path d="M60 430 L110 170 L160 430Z"/><path d="M120 440 L180 120 L240 440Z"/><path d="M380 440 L430 190 L480 440Z"/>
<path d="M200 330 L256 285 L312 330 L312 400 L200 400Z"/></g>
<rect x="236" y="345" width="22" height="22" fill="#ffb45a"/>
<circle cx="247" cy="356" r="40" fill="url(#w)"/>
<rect y="400" width="512" height="112" fill="#020305"/>
<path d="M0 420 Q256 404 512 420 L512 512 L0 512Z" fill="#0c1422"/>
</svg>`;
const browser = await chromium.launch({ executablePath: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', headless: true });
for (const s of [512, 192, 180]) {
  const page = await browser.newPage({ viewport: { width: s, height: s } });
  await page.setContent(`<html><body style="margin:0">${svg.replace('<svg ', `<svg width="${s}" height="${s}" `)}</body></html>`);
  await page.screenshot({ path: `public/icons/icon-${s}.png` });
  await page.close();
}
await browser.close();
