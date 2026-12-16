// node --test web/host: the frame loop's rule for what a page is shown, on
// stand-ins for the two modules and the GPU.
import assert from 'node:assert/strict';
import test from 'node:test';

import { run } from './driver.mjs';

// A loop on a clock the test steps by hand. Each frame's take is its
// number; `draws` holds what the GPU has yet to finish, oldest first.
function loop({ skip = () => false } = {}) {
    const frames = [];
    globalThis.requestAnimationFrame = (frame) => frames.push(frame);
    const [shown, draws, failures] = [[], [], []];
    let [taken, step] = [0, 0];
    const host = { observe: () => { step += 1; }, take: () => ({ take: (taken += 1) }) };
    const scene = { draw: () => JSON.stringify(skip() ? { skipped: 'Reconfigured' } : { step }) };
    const renderer = { report() {}, deliver() {} };
    const device = { queue: { onSubmittedWorkDone: () => new Promise((finish, fail) => draws.push({ finish, fail })) } };
    const running = run(host, scene, renderer, device, (take, frame) => shown.push([take.take, frame.step]), (failure) => failures.push(failure));
    return {
        running, shown, draws, failures,
        frame: () => frames.shift()(frames.length),
        // Lets the promise callbacks of a finished frame run.
        settle: () => new Promise((resolve) => setImmediate(resolve)),
    };
}

test('a take is shown when the GPU has finished the frame that drew it', async () => {
    const page = loop();
    page.frame();
    assert.deepEqual(page.shown, [], 'a submitted frame is not yet a shown one');
    page.draws.shift().finish();
    await page.settle();
    assert.deepEqual(page.shown, [[1, 1]]);
});

test('while the GPU is busy the product goes on and its outputs wait for the next frame drawn', async () => {
    const page = loop();
    page.frame();
    page.frame();
    page.frame();
    assert.equal(page.draws.length, 1, 'no frame is submitted behind an unfinished one');
    page.draws.shift().finish();
    await page.settle();
    assert.deepEqual(page.shown, [[1, 1]], 'the takes of the two frames not drawn are held back');
    page.frame();
    page.draws.shift().finish();
    await page.settle();
    assert.deepEqual(page.shown, [[1, 1], [2, 4], [3, 4], [4, 4]], 'in order, with the frame that shows them');
});

test('a skipped draw shows nothing and does not hold the next frame back', async () => {
    let skipping = true;
    const page = loop({ skip: () => skipping });
    page.frame();
    await page.settle();
    assert.deepEqual([page.shown, page.draws.length], [[], 0]);
    skipping = false;
    page.frame();
    page.draws.shift().finish();
    await page.settle();
    assert.deepEqual(page.shown, [[1, 2], [2, 2]]);
});

test('a take from outside the loop waits its turn', async () => {
    const page = loop();
    page.frame();
    assert.equal(page.running.take().take, 2, 'the caller has its answer at once');
    page.draws.shift().finish();
    await page.settle();
    assert.deepEqual(page.shown, [[1, 1]]);
    page.frame();
    page.draws.shift().finish();
    await page.settle();
    assert.deepEqual(page.shown, [[1, 1], [2, 2], [3, 2]]);
});

test('a frame the device fails stops the loop and says why', async (context) => {
    context.mock.method(console, 'error', () => {});
    const page = loop();
    page.frame();
    page.draws.shift().fail(new Error('device lost'));
    await page.settle();
    assert.deepEqual(page.failures, ['the frame loop stopped: device lost']);
    assert.deepEqual(page.shown, []);
    page.frame();
    assert.equal(page.draws.length, 0, 'no frame follows');
});
