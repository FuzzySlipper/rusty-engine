// Draws a scene snapshot with the renderer module in headless Chromium:
//   node run.mjs <snapshot.rscene> [--out <png>] [--width 1920] [--height 1080]
//                [--frames 240] [--choose id=value]... [--report <json>]
//                [--trace <json>] [--profile <dir>] [--chromium <executable>]
// Prints the worker's report with frame statistics (from the worker's start
// to the first frame shown, and the longest draw call after it), and writes
// the canvas as the page shows it after the last frame. `doneMs` is how long
// after its draw call the GPU finished a frame: the runner does not wait for
// one frame before drawing the next, so on a scene the GPU cannot draw in a
// frame it measures the runner's queue, never input delay. --trace writes a Chromium trace
// with the worker's CPU profile. Exits 1 if nothing drew or the console
// took an error.
import { createServer } from 'node:http';
import { existsSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { extname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = fileURLToPath(new URL('.', import.meta.url));
const arguments_ = process.argv.slice(2);
const option = (name, fallback) => {
    const at = arguments_.indexOf(name);
    return at < 0 ? fallback : arguments_[at + 1];
};
const snapshot = arguments_[0];
if (!snapshot || !existsSync(snapshot)) {
    console.error('usage: node run.mjs <snapshot.rscene> [--out <png>] [--width W] [--height H] [--frames N] [--choose id=value]...');
    process.exit(2);
}
const [width, height, frames] = [option('--width', '1920'), option('--height', '1080'), option('--frames', '240')].map(Number);
const choices = {};
arguments_.forEach((argument, at) => {
    if (argument !== '--choose') return;
    const [id, value] = arguments_[at + 1].split('=');
    // As `rusty-scene-render --choose`: numbers and booleans as themselves,
    // a quoted string or anything else as a name.
    let parsed = value;
    try {
        const json = JSON.parse(value);
        if (['number', 'boolean', 'string'].includes(typeof json)) parsed = json;
    } catch { /* a bare name */ }
    choices[id] = parsed;
});
// Playwright is the render workspace's.
const { chromium } = createRequire(join(here, '../../render/package.json'))('@playwright/test');

const types = { '.js': 'application/javascript', '.mjs': 'application/javascript', '.wasm': 'application/wasm' };
const page_ = `<!doctype html><link rel="icon" href="data:,"><style>html,body{margin:0;background:#000}canvas{display:block}</style><canvas width="${width}" height="${height}"></canvas>`;
const server = createServer((request, response) => {
    const path = request.url.split('?')[0];
    if (path === '/') return response.writeHead(200, { 'Content-Type': 'text/html' }).end(page_);
    const file = path === '/snapshot' ? snapshot : join(here, path);
    if (!existsSync(file)) return response.writeHead(404).end();
    response.writeHead(200, { 'Content-Type': types[extname(file)] ?? 'application/octet-stream' }).end(readFileSync(file));
});
await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
// WebGPU on Linux Chromium is behind these switches; the headless shell has
// no GPU, so this is the full browser's new headless mode.
const launch = {
    headless: true,
    channel: 'chromium',
    executablePath: option('--chromium'),
    args: ['--enable-unsafe-webgpu', '--enable-features=Vulkan', '--use-angle=vulkan', '--ignore-gpu-blocklist'],
};
// A profile directory keeps the browser's own shader and pipeline caches
// between runs, as a returning player's does; without one every run is a
// first visit.
const context = option('--profile')
    ? await chromium.launchPersistentContext(option('--profile'), { ...launch, viewport: { width, height } })
    : await (await chromium.launch(launch)).newContext({ viewport: { width, height } });
const browser = context.browser();
let report;
// What the page wrote to the console as errors: the renderer reports a
// device's validation errors there and goes on.
const errors = [];
try {
    const page = await context.newPage();
    page.on('console', (message) => {
        if (message.type() === 'error') errors.push(message.text().slice(0, 4000));
        console.error(`console: ${message.text().slice(0, 4000)}`);
    });
    page.on('pageerror', (error) => console.error(`page: ${error.message}`));
    if (option('--trace')) await browser.startTracing(page, { categories: ['disabled-by-default-v8.cpu_profiler', 'v8', 'devtools.timeline'] });
    await page.goto(`http://127.0.0.1:${server.address().port}`);
    report = await page.evaluate(async ({ frames, choices }) => {
        const snapshot = await (await fetch('/snapshot')).arrayBuffer();
        const canvas = document.querySelector('canvas').transferControlToOffscreen();
        const worker = new Worker('./worker.mjs', { type: 'module' });
        return new Promise((resolve) => {
            worker.onmessage = (event) => resolve(event.data);
            worker.onerror = (event) => resolve({ failed: `worker error: ${event.message}` });
            worker.postMessage({ canvas, snapshot, frames, choices }, [canvas, snapshot]);
            setTimeout(() => resolve({ failed: 'timeout' }), 300000);
        });
    }, { frames, choices });
    if (option('--trace')) writeFileSync(option('--trace'), await browser.stopTracing());
    const out = option('--out');
    if (out && !report.failed) writeFileSync(out, await page.locator('canvas').screenshot());
    report.chromium = browser.version();
} finally {
    await context.close();
    await browser?.close();
    server.close();
}
const median = (values) => values.length ? [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)] : null;
const percentile = (values, p) => values.length ? [...values].sort((a, b) => a - b)[Math.min(values.length - 1, Math.floor(values.length * p))] : null;
const drawn = (report.frames ?? []).filter((frame) => !frame.skipped);
const warm = drawn.slice(Math.min(30, drawn.length));
const summary = {
    chromium: report.chromium,
    wasmBytes: statSync(join(here, 'pkg/rusty_web_renderer_bg.wasm')).size,
    moduleMs: report.moduleMs,
    openMs: report.openMs,
    opened: report.opened,
    // From the worker's start (module, snapshot, device, first draw) to the
    // GPU having finished the first frame, and the longest draw call after.
    firstShownMs: report.firstShownMs,
    longestDrawAfterFirstMs: Math.max(...drawn.slice(1).map((frame) => frame.drawMs)),
    firstFrames: drawn.slice(0, 4).map((frame) => ({ drawMs: frame.drawMs, doneMs: frame.doneMs, sinceLastMs: frame.sinceLastMs, pipelinesCreated: frame.pipelinesCreated })),
    warmFrames: warm.length,
    drawMs: { median: median(warm.map((frame) => frame.drawMs)), p95: percentile(warm.map((frame) => frame.drawMs), 0.95), max: Math.max(...warm.map((frame) => frame.drawMs)) },
    doneMs: { median: median(warm.map((frame) => frame.doneMs)), p95: percentile(warm.map((frame) => frame.doneMs), 0.95), max: Math.max(...warm.map((frame) => frame.doneMs)) },
    intervalMs: { median: median(warm.map((frame) => frame.sinceLastMs)), p95: percentile(warm.map((frame) => frame.sinceLastMs), 0.95), max: Math.max(...warm.map((frame) => frame.sinceLastMs)) },
    lastFrame: drawn.at(-1),
    readout: report.readout,
    failed: report.failed,
    consoleErrors: errors,
};
if (option('--report')) writeFileSync(option('--report'), JSON.stringify(report));
console.log(JSON.stringify(summary, null, 1));
process.exit(!report.failed && errors.length === 0 && drawn.some((frame) => frame.draws > 0) ? 0 : 1);
