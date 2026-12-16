// Serves the published fixture and runs its worker in headless Chromium:
//   node run.mjs [--chromium <executable>] [--root <publish wwwroot>]
// Prints the worker's report and exits 1 unless every observation published
// what the desktop host does, nothing was refused and the lifecycle
// operations were accepted.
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
// What the desktop host publishes for the same eight observations: the
// world is held until W goes down, steps once an observation while it is
// held, and is held again at the release. An observation that changes
// nothing publishes no HUD.
const expected = [
    { step: 0, held: true },
    { step: 0, held: false },
    { step: 1, held: false },
    { step: 2, held: false },
    { step: 3, held: false },
    { step: 4, held: true },
    null,
    null,
];
const observations = report.observations ?? [];
const problems = [];
if (report.failed) problems.push(report.failed);
if (report.started !== 0) problems.push(`started=${report.started}`);
if (!report.attached?.kinds.includes('complete-baseline')) problems.push('no complete baseline at attach');
if (report.attached?.error) problems.push(`attach error: ${JSON.stringify(report.attached.error)}`);
if (observations.length !== expected.length) problems.push(`${observations.length} observations`);
observations.forEach((observation, index) => {
    const hud = observation.hud && { step: observation.hud.step, held: observation.hud.held };
    if (JSON.stringify(hud) !== JSON.stringify(expected[index])) {
        problems.push(`observation ${index}: ${JSON.stringify(hud)}, expected ${JSON.stringify(expected[index])}`);
    }
    if (observation.accepted !== 1) problems.push(`observation ${index}: accepted=${observation.accepted}`);
    if (observation.refused?.length) problems.push(`observation ${index}: refused ${JSON.stringify(observation.refused)}`);
    if (observation.error) problems.push(`observation ${index}: ${JSON.stringify(observation.error)}`);
});
if (JSON.stringify(report.lifecycle) !== '[1,1,1]') problems.push(`lifecycle=${JSON.stringify(report.lifecycle)}`);
if (report.afterLifecycle) problems.push(`after lifecycle: ${JSON.stringify(report.afterLifecycle)}`);
console.log(problems.length === 0 ? 'PASS' : `FAIL\n${problems.join('\n')}`);
process.exit(problems.length === 0 ? 0 : 1);
