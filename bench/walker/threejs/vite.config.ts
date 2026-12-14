import { defineConfig, type Plugin } from 'vite';
import { VitePWA } from 'vite-plugin-pwa';
import fs from 'node:fs';
import path from 'node:path';

// Dev/preview-only endpoint: the in-page benchmark (?bench=1) POSTs its JSON here.
function benchCollector(): Plugin {
  const handler = (req: any, res: any, next: any) => {
    if (req.url === '/__log' && req.method === 'POST') {
      let b = '';
      req.on('data', (c: Buffer) => (b += c));
      req.on('end', () => {
        fs.mkdirSync('bench-results', { recursive: true });
        fs.appendFileSync('bench-results/log.txt', new Date().toISOString() + ' ' + b + '\n');
        res.end('ok');
      });
      return;
    }
    if (req.url !== '/__bench' || req.method !== 'POST') return next();
    let body = '';
    req.on('data', (c: Buffer) => (body += c));
    req.on('end', () => {
      fs.mkdirSync('bench-results', { recursive: true });
      const data = JSON.parse(body);
      const ua = /Safari/.test(data.ua) && !/Chrome/.test(data.ua) ? 'safari' : /Chrome/.test(data.ua) ? 'chrome' : 'other';
      const file = path.join('bench-results', `${ua}-${data.quality}-${Date.now()}.json`);
      fs.writeFileSync(file, JSON.stringify(data, null, 2));
      res.end('ok');
    });
  };
  return {
    name: 'bench-collector',
    configureServer: (s) => void s.middlewares.use(handler),
    configurePreviewServer: (s) => void s.middlewares.use(handler),
  };
}

export default defineConfig({
  server: { host: true },
  preview: { host: true },
  build: { target: 'es2022', chunkSizeWarningLimit: 1500 },
  plugins: [
    benchCollector(),
    VitePWA({
      registerType: 'autoUpdate',
      includeAssets: ['icons/*.png', 'tex/*.webp'],
      manifest: {
        name: 'Night Walk',
        short_name: 'Night Walk',
        description: 'A night walk through a forest clearing with a lakeside cabin.',
        theme_color: '#05070b',
        background_color: '#000000',
        display: 'fullscreen',
        orientation: 'landscape',
        start_url: '.',
        icons: [
          { src: 'icons/icon-192.png', sizes: '192x192', type: 'image/png' },
          { src: 'icons/icon-512.png', sizes: '512x512', type: 'image/png' },
          { src: 'icons/icon-512.png', sizes: '512x512', type: 'image/png', purpose: 'maskable' },
        ],
      },
      workbox: {
        globPatterns: ['**/*.{js,css,html,png,webp,svg}'],
        navigateFallbackDenylist: [/^\/__bench/],
      },
    }),
  ],
});
