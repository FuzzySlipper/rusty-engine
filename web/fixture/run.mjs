// Serves the published fixture and runs its worker in headless Chromium:
//   node run.mjs [--chromium <executable>] [--root <publish wwwroot>]
// Prints the worker's report and exits 1 unless the world moved only while W
// was held.
import { createServer } from 'node:http';
import { existsSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { extname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = fileURLToPath(new URL('.', import.meta.url));
const option = (name) => {
    const at = process.argv.indexOf(name);
    return at < 0 ? undefined : process.argv[at + 1];
};
const root = option('--root') ?? join(here, 'bin/Release/net10.0/publish/wwwroot');
// Playwright is the render workspace's.
const { chromium } = createRequire(join(here, '../../render/package.json'))('@playwright/test');

const types = { '.js': 'application/javascript', '.mjs': 'application/javascript', '.wasm': 'application/wasm', '.json': 'application/json' };
let [files, bytes] = [0, 0];
const server = createServer((request, response) => {
    const path = request.url.split('?')[0];
    if (path === '/') {
        return response.writeHead(200, { 'Content-Type': 'text/html' }).end('<!doctype html><link rel="icon" href="data:,">');
    }
    const file = path === '/worker.mjs' ? join(here, 'worker.mjs') : join(root, path);
    if (!existsSync(file)) return response.writeHead(404).end();
    const data = readFileSync(file);
    files += 1;
    bytes += data.byteLength;
    response.writeHead(200, { 'Content-Type': types[extname(file)] ?? 'application/octet-stream' }).end(data);
});
await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
const browser = await chromium.launch({ headless: true, executablePath: option('--chromium') });
let report;
try {
    const page = await browser.newPage();
    page.on('console', (message) => console.log(message.text().slice(0, 2000)));
    page.on('pageerror', (error) => console.error(error.message));
    await page.goto(`http://127.0.0.1:${server.address().port}`);
    report = await page.evaluate(() => new Promise((resolve) => {
        const worker = new Worker('./worker.mjs', { type: 'module' });
        worker.onmessage = (event) => resolve(event.data);
        worker.onerror = (event) => resolve({ failed: `worker error: ${event.message}` });
        setTimeout(() => resolve({ failed: 'timeout' }), 120000);
    }));
    console.log(JSON.stringify({ chromium: browser.version(), files, bytes, report }, null, 1));
} finally {
    await browser.close();
    server.close();
}
// An observation that changes nothing publishes no HUD: the step stands.
const steps = [];
for (const observation of report.observations ?? []) steps.push(observation.hud?.step ?? steps.at(-1));
const moved = steps.map((step, index) => index > 0 && step !== steps[index - 1]);
const expected = [false, false, true, true, true, true, false, false];
const passed = report.started === 0 && report.attached?.kinds.includes('complete-baseline')
    && moved.every((value, index) => value === expected[index])
    && report.lifecycle?.every((accepted) => accepted === 1);
console.log(passed ? 'PASS' : `FAIL steps=${JSON.stringify(steps)}`);
process.exit(passed ? 0 : 1);
