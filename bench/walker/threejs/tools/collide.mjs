// Collision sanity test: drives the Player directly and checks it never enters water / trees / walls.
import { chromium } from 'playwright-core';
const browser = await chromium.launch({ executablePath: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', headless: true, args: ['--use-angle=metal'] });
const page = await browser.newPage({ viewport: { width: 640, height: 400 } });
await page.goto((process.argv[2] || 'http://localhost:5173/') + '?shot=1');
await page.waitForFunction(() => window.__firstFrame);
const res = await page.evaluate(() => {
  const g = window.__game, P = g.player;
  const walk = (x, z, yaw, secs, run = false) => {
    g.setPose(x, z, yaw, 0);
    const mv = { move: { x: 0, y: 1, length() { return 1; } }, run, lookDX: 0, lookDY: 0 };
    let minY = 1e9;
    for (let i = 0; i < secs * 60; i++) { P.update(1 / 60, mv); minY = Math.min(minY, P.pos.y); }
    return { end: [+P.pos.x.toFixed(2), +P.pos.z.toFixed(2)], minFloorY: +minY.toFixed(2) };
  };
  const circles = g.col.circles;
  const insideTree = () => { for (let i = 0; i < circles.length; i += 3) if (Math.hypot(P.pos.x - circles[i], P.pos.z - circles[i + 1]) < circles[i + 2] - 0.01) return true; return false; };
  const out = {};
  out.porchToLake = walk(0.5, 4.2, Math.PI, 20, true);   // straight at the lake
  out.intoBackWall = walk(0, -8, 0 + Math.PI, 10);      // from behind, towards back wall (+z)
  out.throughDoor = walk(0.85, 7.5, 0, 6);               // up the steps, through the door (-z)
  out.forestRun = walk(-40, -40, 0.7, 30, true); out.forestRun.inTree = insideTree();
  out.worldEdge = walk(100, 0, -Math.PI / 2, 30, true);  // towards +x edge
  out.worldEdge.r = +Math.hypot(P.pos.x, P.pos.z).toFixed(1);
  return out;
});
console.log(JSON.stringify(res, null, 1));
await browser.close();
