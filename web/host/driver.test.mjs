// node --test web/host/driver.test.mjs: the frame loop's rules for when a
// product is observed and what a page is shown, and the order sound is
// carried in, on stand-ins for the modules and the GPU; and that the
// product's module exports what the driver calls.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import { containerLocation, install, linkSound, run, STANDS } from './driver.mjs';

// A loop on a clock the test steps by hand: each animation frame comes
// 10 ms after the one before. Each observation is one step and a take
// names the step it was taken at; `draws` holds what the GPU has yet to
// finish, oldest first. `shown` keeps, for each frame handed to the page,
// the steps of the takes that came with it and the step the frame drew;
// `observed` keeps what the product was told of the clock. With `covered`
// the page answers its first frame with a promise, as one that covers the
// frame until its UI is ready, and `uncover` resolves it. While `stands()`
// the product is one the host no longer observes: no step, and the host's
// answer says so. With `preparing` the opening scene's new objects wait for
// their pipelines until `prepare` resolves them; without it they are in at
// once, as if prepared in the draw's own task.
function loop({ skip = () => false, covered = false, stands = () => false, preparing = false, another } = {}) {
    const frames = [];
    globalThis.requestAnimationFrame = (frame) => frames.push(frame);
    const [shown, draws, failures, observed, canvases] = [[], [], [], [], []];
    let [step, now] = [0, 1000];
    const host = {
        observe(ms) {
            observed.push(ms);
            if (stands()) return STANDS;
            step += 1;
            return 1;
        },
        take: () => ({ step }),
    };
    let prepare;
    const scene = {
        prepared: () => (preparing
            ? new Promise((resolve) => { prepare = resolve; })
            : { then: (prepared) => (prepared(), { catch() {} }) }),
        draw() {
            const why = skip();
            return JSON.stringify(why === 'Replaced' ? { skipped: why, replaced: true } : why === 'Gone' ? { skipped: why, gone: 'Load the page again.' } : why ? { skipped: 'Reconfigured' } : { step });
        },
        drawOn: (canvas) => canvases.push(canvas),
        finished: () => new Promise((finish, fail) => draws.push({ finish, fail })),
    };
    const renderer = { report() {}, deliver() {} };
    let uncover;
    const uncovered = covered ? new Promise((resolve) => { uncover = resolve; }) : undefined;
    const running = run(host, scene, renderer, (taken, frame) => {
        shown.push([taken.map((take) => take.step), frame.step]);
        return shown.length === 1 ? uncovered : undefined;
    }, (failure) => failures.push(failure), another);
    const page = {
        running, shown, draws, failures, observed, canvases,
        async uncover() {
            uncover();
            await page.settle();
        },
        // The opening scene's pipelines are in.
        async prepare() {
            prepare();
            await page.settle();
        },
        frame: () => frames.shift()((now += 10)),
        // Time passes with no animation frame.
        wait: (ms) => { now += ms; },
        // Whether the loop has asked for no animation frame.
        resting: () => frames.length === 0,
        // Lets the promise callbacks of a finished frame run.
        settle: () => new Promise((resolve) => setImmediate(resolve)),
        // The GPU finishes the oldest frame it has.
        async finish() {
            draws.shift().finish();
            await page.settle();
        },
        // The first frame, drawn and shown.
        async open() {
            page.frame();
            await page.finish();
            shown.length = 0;
        },
    };
    return page;
}

test('the product stands until its first frame is shown, and the clock starts there', async () => {
    const page = loop();
    page.frame();
    page.frame();
    page.frame();
    assert.equal(page.draws.length, 1, 'one frame is drawn and waited for');
    assert.deepEqual([page.shown, page.observed], [[], []], 'nothing is handed over or observed while the GPU finishes it');
    await page.finish();
    assert.deepEqual(page.shown, [[[0], 0]], 'the frame is handed over with what attaching published');
    assert.deepEqual(page.observed, [], 'and no time has passed');
    page.frame();
    page.frame();
    assert.deepEqual(page.observed, [0, 10], 'the clock runs from the next frame');
});

test('the first frame waits for the opening scene\'s pipelines, with the product standing', async () => {
    const page = loop({ preparing: true });
    page.frame();
    page.frame();
    await page.settle();
    assert.deepEqual([page.draws.length, page.shown, page.observed], [0, [], []], 'nothing is drawn, handed over or observed');
    await page.prepare();
    assert.equal(page.draws.length, 1, 'the first frame is drawn once they are in');
    await page.finish();
    assert.deepEqual(page.shown, [[[0], 0]], 'and handed over with the baseline when the GPU has finished it');
    page.frame();
    assert.deepEqual(page.observed, [0], 'the clock starts after it');
});

test('the product stands while the page still covers its first frame', async () => {
    const page = loop({ covered: true });
    page.frame();
    await page.finish();
    assert.deepEqual(page.shown, [[[0], 0]], 'the page has the frame and its baseline');
    page.frame();
    page.frame();
    assert.deepEqual([page.observed, page.draws.length, page.shown.length], [[], 0, 1], 'nothing is observed, drawn or handed over under the cover');
    await page.uncover();
    page.frame();
    page.frame();
    assert.deepEqual(page.observed, [0, 10], 'the clock starts with the first frame after the page uncovered it');
    assert.deepEqual(page.shown[1], [[1], 1], 'and that frame is handed over as any other');
});

test('a first draw that is skipped is tried again, with the product still standing', async () => {
    let skipping = true;
    const page = loop({ skip: () => skipping });
    page.frame();
    page.frame();
    assert.deepEqual([page.shown, page.draws.length, page.observed], [[], 0, []]);
    skipping = false;
    page.frame();
    await page.finish();
    assert.deepEqual(page.shown, [[[0, 0, 0], 0]]);
    assert.deepEqual(page.observed, []);
});

test('once open, a frame is handed to the page with its take in the task that drew it', async () => {
    const page = loop();
    await page.open();
    page.frame();
    assert.deepEqual(page.shown, [[[1], 1]], 'before the GPU has finished it');
});

test('while the GPU is busy nothing is handed over, and the next frame drawn brings every step since', async () => {
    const page = loop();
    await page.open();
    page.frame();
    page.frame();
    page.frame();
    assert.equal(page.draws.length, 1, 'no frame is submitted behind an unfinished one');
    assert.deepEqual(page.shown, [[[1], 1]], 'the page keeps frame 1 and its outputs');
    assert.equal(page.observed.length, 3, 'the product goes on being observed');
    await page.finish();
    assert.deepEqual(page.shown, [[[1], 1]], 'a finished frame alone hands nothing over');
    page.frame();
    assert.deepEqual(page.shown, [[[1], 1], [[2, 3, 4], 4]], 'in order, the newest of them the step the frame drew');
});

test('a skipped draw hands nothing over and does not hold the next frame back', async () => {
    let skipping = false;
    const page = loop({ skip: () => skipping });
    await page.open();
    skipping = true;
    page.frame();
    assert.deepEqual([page.shown, page.draws.length], [[], 0]);
    skipping = false;
    page.frame();
    assert.deepEqual(page.shown, [[[1, 2], 2]]);
});

test('a take from outside the loop goes with the next frame, in its place', async () => {
    const page = loop();
    await page.open();
    page.frame();
    assert.equal(page.running.take().step, 1, 'the caller has its answer at once');
    assert.deepEqual(page.shown, [[[1], 1]]);
    await page.finish();
    page.frame();
    assert.deepEqual(page.shown, [[[1], 1], [[1, 2], 2]]);
});

test('a product that stands is shown once more, and then the loop rests until it is called', async () => {
    let standing = false;
    const page = loop({ stands: () => standing });
    await page.open();
    page.frame();
    await page.finish();
    standing = true;
    page.frame();
    assert.deepEqual(page.shown, [[[1], 1], [[1], 1]], 'the page is handed the frame the product stopped on');
    assert.ok(page.resting(), 'and no animation frame is asked for');
    await page.finish();
    assert.ok(page.resting(), 'nor when the GPU has finished it');

    // A call from outside (a lifecycle operation's take): one more frame.
    page.running.take();
    assert.ok(!page.resting());
    page.frame();
    assert.deepEqual(page.shown[2], [[1, 1], 1], 'its outputs reach the page with a frame');
    assert.ok(page.resting());
    await page.finish();
    page.running.wake();
    page.running.wake();
    page.frame();
    assert.ok(page.resting(), 'a wake is one frame, however often it is asked');
    await page.finish();

    // Observed again (resumed) half a minute on: the loop goes on from the
    // frame that woke it.
    page.wait(30_000);
    standing = false;
    page.running.take();
    page.frame();
    await page.finish();
    page.frame();
    assert.deepEqual(page.shown.slice(4), [[[1, 2], 2], [[3], 3]]);
    assert.ok(!page.resting());
    assert.deepEqual(page.observed.slice(-2), [30_040, 30_050], 'on the page\'s clock, which ran through the rest');
});

test('a product that stands while the GPU is busy is handed over before the loop rests', async () => {
    let standing = false;
    const page = loop({ stands: () => standing });
    await page.open();
    page.frame();
    standing = true;
    page.frame();
    page.frame();
    assert.ok(!page.resting(), 'what was taken since frame 1 has not reached the page');
    await page.finish();
    page.frame();
    assert.deepEqual(page.shown, [[[1], 1], [[1, 1, 1], 1]]);
    assert.ok(page.resting());
});

test('a draw that throws stops the loop and says why', async (context) => {
    context.mock.method(console, 'error', () => {});
    const page = loop({ skip: () => { throw new Error('the GPU device was lost (Destroyed: )'); } });
    page.frame();
    assert.deepEqual(page.failures, ['the frame loop stopped: the GPU device was lost (Destroyed: )']);
    assert.equal(page.draws.length, 0);
});

test('a frame the renderer fails stops the loop and says why', async (context) => {
    context.mock.method(console, 'error', () => {});
    const page = loop();
    await page.open();
    page.frame();
    page.draws.shift().fail(new Error('no answer'));
    await page.settle();
    assert.deepEqual(page.failures, ['the frame loop stopped: no answer']);
    page.frame();
    assert.deepEqual([page.shown.length, page.draws.length], [1, 0], 'no frame follows');
});

test('sounds leave ahead of the frame they belong to, and what was played is reported first', () => {
    const order = [];
    const port = { postMessage: (sounds) => order.push(['sounds', ...sounds]) };
    const waiting = [Uint8Array.of(1), undefined];
    const host = { sounds: () => waiting.shift(), soundReport: (bytes) => order.push(['played', ...bytes]) };
    const renderer = { totals: {}, report: () => order.push(['report']), deliver: () => order.push(['deliver']) };
    const linked = linkSound(host, port, renderer);
    assert.deepEqual(order.splice(0), [['played']], 'attached before the product starts');
    linked.deliver();
    port.onmessage({ data: Uint8Array.of(7) });
    linked.report();
    linked.report();
    linked.deliver();
    assert.deepEqual(order, [['sounds', 1], ['deliver'], ['played', 7], ['report'], ['report'], ['deliver']]);
});

// The module's file system as `install` uses it: whole files by path, and a
// rename that replaces the file at its target.
function memoryFiles() {
    const files = new Map();
    return {
        files,
        mkdirTree() {},
        writeFile(path, bytes) { files.set(path, bytes); },
        rename(from, to) {
            files.set(to, files.get(from));
            files.delete(from);
        },
    };
}

test('a container is put in place whole, and a newer one replaces it', () => {
    const fs = memoryFiles();
    install(fs, '/installed', 'module.rpak', new Uint8Array([1, 2]));
    assert.deepEqual([...fs.files.keys()], ['/installed/module.rpak']);
    // What a product opened is the file the rename left, not one rewritten.
    const first = fs.files.get('/installed/module.rpak');
    install(fs, '/installed', 'module.rpak', new Uint8Array([3, 4, 5]));
    assert.deepEqual([...fs.files.keys()], ['/installed/module.rpak']);
    assert.deepEqual([...first], [1, 2]);
    assert.deepEqual([...fs.files.get('/installed/module.rpak')], [3, 4, 5]);
});

test('a container is installed only under a plain file name', () => {
    const fs = memoryFiles();
    for (const name of ['', '../saves/x.rpak', 'a/b.rpak', '.hidden.rpak']) {
        assert.throws(() => install(fs, '/installed', name, new Uint8Array(1)));
    }
    assert.equal(fs.files.size, 0);
});

test('a container comes only from the page\'s own site', () => {
    const page = 'https://game.example/play/index.html?container=x.rpak';
    assert.equal(containerLocation('x.rpak', page).href, 'https://game.example/play/x.rpak');
    assert.equal(containerLocation('/content/x.rpak', page).href, 'https://game.example/content/x.rpak');
    for (const url of ['https://elsewhere.example/x.rpak', '//elsewhere.example/x.rpak', 'http://game.example/x.rpak', 'https://game.example:8443/x.rpak', 'data:application/octet-stream,x']) {
        assert.throws(() => containerLocation(url, page), /not on the page's site/);
    }
});

test('after a lost device the next frame waits for the scene\'s pipelines, and the product goes on', async () => {
    let device;
    const page = loop({ preparing: true, skip: () => device, another: async () => 'another canvas' });
    page.frame();
    await page.prepare();
    await page.finish();
    page.shown.length = 0;
    // No other device yet, then one that has the scene.
    device = 'Lost';
    page.frame();
    page.frame();
    device = 'Replaced';
    page.frame();
    device = undefined;
    page.frame();
    await page.settle();
    assert.deepEqual([page.draws.length, page.shown], [0, []], 'nothing is drawn while its pipelines are made');
    assert.deepEqual(page.observed, [0, 10, 20, 30], 'the clock runs on');
    await page.prepare();
    page.frame();
    assert.deepEqual(page.shown, [[[1, 2, 3, 4, 5], 5]], 'one frame brings every step since');
    assert.deepEqual([page.canvases, page.failures], [['another canvas'], []]);
    // None comes any more: the page is told in the renderer's words.
    device = 'Gone';
    await page.finish();
    page.frame();
    assert.deepEqual([page.failures, page.resting()], [['Load the page again.'], true]);
});

test('the browser project exports the driver calls and no others', () => {
    const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');
    const names = (text) => new Set(text.match(/_rusty_web_\w+/g));
    const exported = names(read('../pack/RustyEngine.Web.csproj').match(/<EmccExportedFunction .*/g).join());
    const called = names(read('driver.mjs'));
    assert.deepEqual([...exported].sort(), [...called].sort());
});
