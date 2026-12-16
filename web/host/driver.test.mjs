// node --test web/host/driver.test.mjs: the frame loop's rule for what a
// page is shown, on stand-ins for the two modules and the GPU.
import assert from 'node:assert/strict';
import test from 'node:test';

import { run } from './driver.mjs';

// A loop on a clock the test steps by hand. Each animation frame is one
// step and its take names that step; `draws` holds what the GPU has yet to
// finish, oldest first. `shown` keeps, for each frame handed to the page,
// the steps of the takes that came with it and the step the frame drew.
function loop({ skip = () => false } = {}) {
    const frames = [];
    globalThis.requestAnimationFrame = (frame) => frames.push(frame);
    const [shown, draws, failures] = [[], [], []];
    let step = 0;
    const host = { observe: () => { step += 1; }, take: () => ({ step }) };
    const scene = { draw: () => JSON.stringify(skip() ? { skipped: 'Reconfigured' } : { step }) };
    const renderer = { report() {}, deliver() {} };
    const device = { queue: { onSubmittedWorkDone: () => new Promise((finish, fail) => draws.push({ finish, fail })) } };
    const running = run(host, scene, renderer, device, (taken, frame) => shown.push([taken.map((take) => take.step), frame.step]), (failure) => failures.push(failure));
    return {
        running, shown, draws, failures,
        frame: () => frames.shift()(frames.length),
        // Lets the promise callbacks of a finished frame run.
        settle: () => new Promise((resolve) => setImmediate(resolve)),
    };
}

test('a frame is handed to the page with its take in the task that drew it', () => {
    const page = loop();
    page.frame();
    assert.deepEqual(page.shown, [[[1], 1]], 'before the GPU has finished it');
});

test('while the GPU is busy nothing is handed over, and the next frame drawn brings every step since', async () => {
    const page = loop();
    page.frame();
    page.frame();
    page.frame();
    assert.equal(page.draws.length, 1, 'no frame is submitted behind an unfinished one');
    assert.deepEqual(page.shown, [[[1], 1]], 'the page keeps frame 1 and its outputs');
    page.draws.shift().finish();
    await page.settle();
    assert.deepEqual(page.shown, [[[1], 1]], 'a finished frame alone hands nothing over');
    page.frame();
    assert.deepEqual(page.shown, [[[1], 1], [[2, 3, 4], 4]], 'in order, the newest of them the step the frame drew');
});

test('a skipped draw hands nothing over and does not hold the next frame back', () => {
    let skipping = true;
    const page = loop({ skip: () => skipping });
    page.frame();
    assert.deepEqual([page.shown, page.draws.length], [[], 0]);
    skipping = false;
    page.frame();
    assert.deepEqual(page.shown, [[[1, 2], 2]]);
});

test('a take from outside the loop goes with the next frame, in its place', async () => {
    const page = loop();
    page.frame();
    assert.equal(page.running.take().step, 1, 'the caller has its answer at once');
    assert.deepEqual(page.shown, [[[1], 1]]);
    page.draws.shift().finish();
    await page.settle();
    page.frame();
    assert.deepEqual(page.shown, [[[1], 1], [[1, 2], 2]]);
});

test('a frame the device fails stops the loop and says why', async (context) => {
    context.mock.method(console, 'error', () => {});
    const page = loop();
    page.frame();
    page.draws.shift().fail(new Error('device lost'));
    await page.settle();
    assert.deepEqual(page.failures, ['the frame loop stopped: device lost']);
    page.frame();
    assert.deepEqual([page.shown.length, page.draws.length], [1, 0], 'no frame follows');
});
