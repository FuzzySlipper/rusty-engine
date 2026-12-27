// Opens a page `rusty build --web` wrote for the Gameplay Time fixture in
// headless Chromium, then runs the fixture's worker on the page's modules:
//   node run.mjs --page <directory> [--chromium <executable>]
//                [--renderer] [--out <directory>] [--serve]
// The page itself is opened first: it must connect, with every file it asks
// for there and nothing written to the console as an error. Chromium's
// software WebGPU adapter draws it, so no GPU is needed.
// With --renderer the worker also starts the renderer module and draws each
// observation from the product's own publications, on this machine's GPU;
// --out keeps those pictures. The check then also asks that the picture
// changed exactly when the step did, and that the page's own frame loop
// (`live.html`) runs the world only while W is held.
// With --serve nothing is checked: the page is served for a browser with
// WebGPU until this is stopped.
// Prints the worker's report and exits 1 unless the page connected, every
// observation published what the desktop host does, nothing was refused and
// the lifecycle operations were accepted.
import { createServer } from 'node:http';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { extname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = fileURLToPath(new URL('.', import.meta.url));
const option = (name) => {
    const at = process.argv.indexOf(name);
    return at < 0 ? undefined : process.argv[at + 1];
};
const root = option('--page');
if (!root) {
    console.error('usage: node run.mjs --page <directory> [--chromium <executable>] [--renderer] [--out <directory>] [--serve]');
    process.exit(2);
}
const renderer = process.argv.includes('--renderer');
const [width, height] = [1920, 1080];
// Playwright is the render workspace's.
const { chromium } = createRequire(join(here, '../../render/package.json'))('@playwright/test');

const types = { '.html': 'text/html', '.js': 'application/javascript', '.mjs': 'application/javascript', '.wasm': 'application/wasm', '.json': 'application/json' };
let [files, bytes] = [0, 0];
const missing = [];
const server = createServer((request, response) => {
    const path = request.url.split('?')[0];
    if (path === '/') {
        return response.writeHead(200, { 'Content-Type': 'text/html' }).end(`<!doctype html><link rel="icon" href="data:,"><canvas width="${width}" height="${height}"></canvas>`);
    }
    const file = path === '/worker.mjs' ? join(here, 'worker.mjs')
        : path === '/live.html' ? join(here, 'live.html')
        : join(root, path);
    if (!existsSync(file)) {
        missing.push(path);
        return response.writeHead(404).end();
    }
    const data = readFileSync(file);
    files += 1;
    bytes += data.byteLength;
    response.writeHead(200, { 'Content-Type': types[extname(file)] ?? 'application/octet-stream' }).end(data);
});
await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
if (process.argv.includes('--serve')) {
    console.log(`http://127.0.0.1:${server.address().port}/live.html`);
    await new Promise(() => {});
}
// WebGPU on Linux Chromium is behind these switches. A GPU needs the full
// browser's new headless mode; the headless shell draws in software, the
// page's canvas (ANGLE, Vulkan) as well as WebGPU.
const browser = await chromium.launch(renderer
    ? { headless: true, channel: 'chromium', executablePath: option('--chromium'), args: ['--enable-unsafe-webgpu', '--enable-features=Vulkan', '--use-angle=vulkan', '--ignore-gpu-blocklist'] }
    : { headless: true, executablePath: option('--chromium'), args: ['--enable-unsafe-webgpu', '--use-webgpu-adapter=swiftshader', '--enable-features=Vulkan', '--use-vulkan=swiftshader', '--use-angle=swiftshader'] });
// What the page wrote to the console as errors: the renderer reports a
// device's validation errors there and goes on.
const errors = [];
let report;
const watched = async () => {
    const page = await browser.newPage();
    page.on('console', (message) => {
        if (message.type() === 'error') errors.push(message.text().slice(0, 2000));
        console.log(message.text().slice(0, 2000));
    });
    page.on('pageerror', (error) => {
        errors.push(error.message);
        console.error(error.message);
    });
    return page;
};
// The page as a player opens it: ready once its product is connected and its
// first frame shown, and a second later still; or the reason it gives for
// having no game.
const opened = async () => {
    const page = await watched();
    await page.goto(`http://127.0.0.1:${server.address().port}/index.html`);
    const state = () => page.waitForFunction(() => {
        const failure = document.querySelector('#rusty-runtime-shell-failure')?.textContent;
        const state = document.body.dataset.rustyProductHostState ?? 'starting';
        return failure || (state === 'starting' ? undefined : state);
    }, undefined, { timeout: 120000 }).then((handle) => handle.jsonValue(), (error) => error.message);
    let outcome = await state();
    if (outcome === 'ready') {
        // The first gesture starts the sound.
        await page.keyboard.press('Shift');
        await page.waitForTimeout(1000);
        outcome = await state();
        // A playtest page names its debug commands.
        const named = await page.evaluate(() => window.rustyDebug?.catalog().then(({ available, commands }) => available && commands.length > 0, String));
        if (named !== undefined && named !== true) outcome = `the page does not name its debug commands: ${named}`;
    }
    await page.close();
    return outcome;
};
try {
    const connected = await opened();
    const page = await watched();
    // One worker's run on a fresh page.
    const run = async (renderer, late) => {
        await page.goto(`http://127.0.0.1:${server.address().port}`);
        return page.evaluate(([renderer, late]) => new Promise((resolve) => {
            const worker = new Worker('./worker.mjs', { type: 'module' });
            // Pictures cross to Node as base64 text.
            const text = (picture) => btoa(Array.from(new Uint8Array(picture), (byte) => String.fromCharCode(byte)).join(''));
            worker.onmessage = (event) => resolve({ ...event.data, pictures: (event.data.pictures ?? []).map(text) });
            worker.onerror = (event) => resolve({ failed: `worker error: ${event.message}` });
            const canvas = renderer ? document.querySelector('canvas').transferControlToOffscreen() : undefined;
            worker.postMessage({ canvas, late }, canvas ? [canvas] : []);
            setTimeout(() => resolve({ failed: 'timeout' }), 120000);
        }), [renderer, late]);
    };
    report = await run(renderer, false);
    const pictures = (report.pictures ?? []).map((picture) => Buffer.from(picture, 'base64'));
    delete report.pictures;
    report.pictures = pictures.map((picture) => picture.length);
    if (option('--out')) {
        mkdirSync(option('--out'), { recursive: true });
        // The first picture is the attached world; the rest follow the observations.
        pictures.forEach((picture, index) => writeFileSync(join(option('--out'), index === 0 ? 'attached.png' : `observation-${index - 1}.png`), picture));
    }
    report.connected = connected;
    report.same = pictures.slice(1).map((picture, index) => picture.equals(pictures[index]));
    if (renderer) {
        // A renderer handed nothing until the product is destroyed draws
        // the attached world as the run above drew it.
        const late = await run(true, true);
        report.late = late.failed ? late : { ...late.late, same: Buffer.from(late.pictures[0], 'base64').equals(pictures[0]) };
        // The page's own loop: the step stands, runs while W is down, and
        // stands again. `busy` is the page with a GPU that takes 120 ms
        // over each frame, so most steps are not drawn.
        const live = async (query) => {
            await page.goto(`http://127.0.0.1:${server.address().port}/live.html${query}`);
            await page.waitForFunction(() => window.fixture.hud || window.fixture.failed, undefined, { timeout: 60000 });
            const step = () => page.evaluate(() => window.fixture.hud?.step);
            const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
            const steps = [await step()];
            await pause(500);
            steps.push(await step());
            await page.keyboard.down('KeyW');
            await pause(1000);
            await page.keyboard.up('KeyW');
            await pause(400);
            steps.push(await step());
            await pause(500);
            steps.push(await step());
            return { steps, ...(await page.evaluate(() => ({ frames: window.fixture.frames, late: window.fixture.late, apart: window.fixture.apart, refusals: window.fixture.refusals, failed: window.fixture.failed, opened: window.fixture.opened, standing: window.fixture.standing }))) };
        };
        report.live = await live('');
        if (option('--out')) await page.screenshot({ path: join(option('--out'), 'live.png') });
        report.busy = await live('?busy=120');
        // The host's lifecycle on the page's loop, with W held throughout:
        // paused, the product's Clear while paused, resumed, shut down.
        const lifecycle = async () => {
            await page.goto(`http://127.0.0.1:${server.address().port}/live.html`);
            await page.waitForFunction(() => window.fixture.hud || window.fixture.failed, undefined, { timeout: 60000 });
            const look = () => page.evaluate(() => ({ step: window.fixture.hud?.step, pausedClears: window.fixture.hud?.pausedClears, frames: window.fixture.frames }));
            const send = (message) => page.evaluate((message) => window.fixture.send(message), message);
            const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
            const looks = {};
            await page.keyboard.down('KeyW');
            await pause(400);
            await send({ lifecycle: 0 });
            await pause(200);
            looks.paused = await look();
            await pause(1000);
            looks.stillPaused = await look();
            await send({ clear: true });
            await pause(300);
            looks.cleared = await look();
            // The release is taken under the paused binding, a frame
            // before the resume replaces it.
            await page.keyboard.up('KeyW');
            await pause(100);
            await send({ lifecycle: 1 });
            await pause(200);
            await page.keyboard.down('KeyW');
            await pause(100);
            looks.resumed = await look();
            await pause(500);
            looks.ranOn = await look();
            await page.keyboard.up('KeyW');
            await send({ lifecycle: 2 });
            await pause(300);
            looks.shutDown = await look();
            await pause(700);
            looks.rested = await look();
            return { looks, ...(await page.evaluate(() => ({ answers: window.fixture.lifecycle, refusals: window.fixture.refusals, failed: window.fixture.failed }))) };
        };
        report.lifecycleLive = await lifecycle();
        // A lost graphics device: the picture comes back as it was, and the
        // world runs on from where it stood.
        const loss = async () => {
            await page.goto(`http://127.0.0.1:${server.address().port}/live.html`);
            await page.waitForFunction(() => window.fixture.frames > 10 || window.fixture.failed, undefined, { timeout: 60000 });
            const before = await page.screenshot();
            const lost = Date.now();
            await page.evaluate(() => window.fixture.send({ lose: true }));
            const back = await page.waitForFunction((frames) => {
                const { devices, failed } = window.fixture;
                if (devices < 2) frames.count = window.fixture.frames;
                return failed || (devices === 2 && window.fixture.frames > frames.count + 10);
            }, { count: 0 }, { timeout: 30000 }).then(() => Date.now() - lost, (error) => error.message);
            const same = before.equals(await page.screenshot());
            await page.keyboard.down('KeyW');
            await new Promise((resolve) => setTimeout(resolve, 500));
            await page.keyboard.up('KeyW');
            return { back, same, ...(await page.evaluate(() => ({ step: window.fixture.hud?.step, devices: window.fixture.devices, refusals: window.fixture.refusals, failed: window.fixture.failed }))) };
        };
        // The loss is written to the console as an error, once.
        const known = errors.length;
        report.loss = await loss();
        const told = errors.slice(known).findIndex((error) => error.includes('the wgpu device was lost'));
        if (told >= 0) errors.splice(known + told, 1);
    }
    console.log(JSON.stringify({ chromium: browser.version(), files, bytes, report }, null, 1));
} finally {
    await browser.close();
    server.close();
}
// What the desktop host publishes attaching the page and for the same eight
// observations: the world is held until W goes down, steps once an
// observation while it is held, and is held again at the release. An
// observation that changes nothing publishes no HUD.
const [attached, ...expected] = [
    { step: 0, held: true },
    null,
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
if (report.connected !== 'ready') problems.push(`the page did not connect: ${report.connected}`);
if (missing.length) problems.push(`the page has no ${[...new Set(missing)].join(', ')}`);
if (report.failed) problems.push(report.failed);
if (report.named !== 0 || report.started !== 1) problems.push(`named=${report.named} started=${report.started}`);
if (!report.attached?.kinds.includes('complete-baseline')) problems.push('no complete baseline at attach');
if (report.attached?.error) problems.push(`attach error: ${JSON.stringify(report.attached.error)}`);
if (observations.length !== expected.length) problems.push(`${observations.length} observations`);
const named = (hud) => hud && { step: hud.step, held: hud.held };
if (JSON.stringify(named(report.attached?.hud)) !== JSON.stringify(attached)) problems.push(`attach: ${JSON.stringify(report.attached?.hud)}, expected ${JSON.stringify(attached)}`);
observations.forEach((observation, index) => {
    const hud = named(observation.hud);
    if (JSON.stringify(hud) !== JSON.stringify(expected[index])) {
        problems.push(`observation ${index}: ${JSON.stringify(hud)}, expected ${JSON.stringify(expected[index])}`);
    }
    if (observation.accepted !== 1) problems.push(`observation ${index}: accepted=${observation.accepted}`);
    if (observation.refused?.length) problems.push(`observation ${index}: refused ${JSON.stringify(observation.refused)}`);
    if (observation.error) problems.push(`observation ${index}: ${JSON.stringify(observation.error)}`);
});
if (JSON.stringify(report.lifecycle) !== '[1,1,1]') problems.push(`lifecycle=${JSON.stringify(report.lifecycle)}`);
// A key from a binding the runtime does not have is answered as not taken.
const stale = report.staleInput?.receipts?.find((receipt) => receipt.kind === 'input');
if (!stale || stale.result.accepted !== false) problems.push(`stale input: ${JSON.stringify(report.staleInput)}`);
errors.forEach((error) => problems.push(`console: ${error.slice(0, 300)}`));
if (renderer) {
    if (!observations.every((observation) => observation.drawn?.draws > 0)) problems.push('an observation drew nothing');
    // The renderer goes on from Create into Start with what each handed it,
    // and a resynchronized binding leaves the picture as it was.
    if (report.attached?.renderer?.rebaselines !== 0) problems.push(`attach: ${JSON.stringify(report.attached?.renderer)}`);
    if (!report.same?.[expected.length]) problems.push('the picture changed after a stale input');
    // The runner's body crosses from the product module once.
    if (report.link?.resources !== 1) problems.push(`the renderer read ${report.link?.resources} resource bodies (${report.link?.resourceBytes} bytes) for one runner`);
    const late = report.late ?? {};
    if (!late.same || late.pulled?.resources !== report.link?.resources || Object.keys(late.readout?.skippedOps ?? { none: 1 }).length) {
        problems.push(`a renderer handed its calls after the product was destroyed: ${JSON.stringify(late).slice(0, 600)}`);
    }
    for (const [name, live] of [['live', report.live ?? {}], ['busy', report.busy ?? {}]]) {
        const [before, stood, ran, after] = live.steps ?? [];
        if (live.failed || live.refusals?.length) problems.push(`${name}: ${JSON.stringify(live)}`);
        // With every frame drawn, the HUD shown names the step the frame drew.
        if (!live.frames || live.apart.length) problems.push(`${name}: ${live.apart?.length} of ${live.frames} frames drew another step than the HUD shown named: ${JSON.stringify(live.apart?.slice(0, 8))}`);
        if (!(before === stood && ran > stood + 20 && after === ran)) problems.push(`${name} steps ${JSON.stringify(live.steps)}: the world runs only while W is held`);
        // The clock is not observed before the first frame is shown.
        if (live.opened?.observedBefore.length !== 0) problems.push(`${name}: the loop observed the clock before its first frame was shown: ${JSON.stringify(live.opened)}`);
        if (!(live.opened?.draws >= live.standing)) problems.push(`${name}: the first frame drew ${live.opened?.draws} parts and later frames of its step ${live.standing}: it was shown before its pipelines were in`);
    }
    const { back, same, step: ranTo, devices, failed: unrecovered, refusals: refusedAfter } = report.loss ?? {};
    if (!(typeof back === 'number' && same && ranTo > 10 && devices === 2) || unrecovered || refusedAfter?.length) problems.push(`a lost graphics device: ${JSON.stringify(report.loss)}`);
    // The host's lifecycle on the page's loop.
    const { looks = {}, answers, refusals, failed } = report.lifecycleLive ?? {};
    if (failed || refusals?.length) problems.push(`lifecycle: ${JSON.stringify({ failed, refusals }).slice(0, 600)}`);
    if (JSON.stringify(answers) !== JSON.stringify([{ operation: 0, accepted: 1, state: 'paused' }, { operation: 1, accepted: 1, state: 'running' }, { operation: 2, accepted: 1, state: 'shutdown' }])) problems.push(`lifecycle answers: ${JSON.stringify(answers)}`);
    // Paused: no step, and frames go on being drawn.
    if (!(looks.stillPaused?.step === looks.paused?.step && looks.stillPaused?.frames > looks.paused?.frames + 20)) problems.push(`paused: ${JSON.stringify([looks.paused, looks.stillPaused])}`);
    // The product's Clear reaches it while paused, and its HUD the page.
    if (!(looks.cleared?.pausedClears === looks.stillPaused?.pausedClears + 1 && looks.cleared?.step === looks.paused?.step)) problems.push(`a paused Clear: ${JSON.stringify([looks.stillPaused, looks.cleared])}`);
    // Resumed: the world runs on from where it stood, a step a sixtieth.
    if (!(looks.ranOn?.step > looks.resumed?.step + 15 && looks.ranOn?.step < looks.paused?.step + 60)) problems.push(`resumed: ${JSON.stringify([looks.paused, looks.resumed, looks.ranOn])}`);
    // Shut down: the loop rests.
    if (!(looks.rested?.frames === looks.shutDown?.frames && looks.rested?.step === looks.shutDown?.step)) problems.push(`shut down: ${JSON.stringify([looks.shutDown, looks.rested])}`);
    // A busy GPU's first frame is waited for.
    if (!(report.busy?.opened?.waitedMs >= 120)) problems.push(`busy: the first frame was handed over after ${report.busy?.opened?.waitedMs} ms`);
    // A busy GPU draws fewer frames, and those bring several steps at once.
    if (!(report.busy?.late > 3 && report.busy.frames < report.live?.frames / 2)) problems.push(`busy: ${report.busy?.frames} frames (${report.live?.frames} unhindered), ${report.busy?.late} of them bringing more than one step`);
    // The picture after each observation against the one before it: the
    // same while the step stood, another when it moved.
    let step = attached.step;
    expected.forEach((sample, index) => {
        const moved = (sample?.step ?? step) !== step;
        step = sample?.step ?? step;
        if (report.same?.[index] === moved) problems.push(`observation ${index}: the picture ${moved ? 'did not change' : 'changed'}`);
    });
}
if (report.afterLifecycle) problems.push(`after lifecycle: ${JSON.stringify(report.afterLifecycle)}`);
console.log(problems.length === 0 ? 'PASS' : `FAIL\n${problems.join('\n')}`);
process.exit(problems.length === 0 ? 0 : 1);
