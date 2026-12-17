// node --test web/host/driver.test.mjs: the frame loop's rules for when a
// product is observed and what a page is shown, and the order sound is
// carried in, on stand-ins for the modules and the GPU.
import assert from 'node:assert/strict';
import test from 'node:test';

import { linkSound, run } from './driver.mjs';

// A loop on a clock the test steps by hand: each animation frame comes
// 10 ms after the one before. Each observation is one step and a take
// names the step it was taken at; `draws` holds what the GPU has yet to
// finish, oldest first. `shown` keeps, for each frame handed to the page,
// the steps of the takes that came with it and the step the frame drew;
// `observed` keeps what the product was told of the clock. With `covered`
// the page answers its first frame with a promise, as one that covers the
// frame until its UI is ready, and `uncover` resolves it.
function loop({ skip = () => false, covered = false } = {}) {
    const frames = [];
    globalThis.requestAnimationFrame = (frame) => frames.push(frame);
    const [shown, draws, failures, observed] = [[], [], [], []];
    let [step, now] = [0, 1000];
    const host = { observe: (ms) => { observed.push(ms); step += 1; }, take: () => ({ step }) };
    const scene = {
        draw: () => JSON.stringify(skip() ? { skipped: 'Reconfigured' } : { step }),
        finished: () => new Promise((finish, fail) => draws.push({ finish, fail })),
    };
    const renderer = { report() {}, deliver() {} };
    let uncover;
    const uncovered = covered ? new Promise((resolve) => { uncover = resolve; }) : undefined;
    const running = run(host, scene, renderer, (taken, frame) => {
        shown.push([taken.map((take) => take.step), frame.step]);
        return shown.length === 1 ? uncovered : undefined;
    }, (failure) => failures.push(failure));
    const page = {
        running, shown, draws, failures, observed,
        async uncover() {
            uncover();
            await page.settle();
        },
        frame: () => frames.shift()((now += 10)),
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
