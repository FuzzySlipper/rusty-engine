// node --test web/page/speaker.test.mjs: what the audio worklet asks the
// sound worker for and what it plays, on stand-ins for both ends, and a page
// whose browser refuses the worker.
import assert from 'node:assert/strict';
import test from 'node:test';

const QUANTUM = 128;
let Speaker;
globalThis.AudioWorkletProcessor = class {
    port = {};
};
globalThis.registerProcessor = (_name, processor) => (Speaker = processor);
await import('./speaker.worklet.mjs');

// A worklet with a sound worker that answers when the test says. The mix
// counts frames up from 1, the right channel negative.
function speaker() {
    const node = new Speaker();
    const asked = [];
    const worker = { postMessage: (message) => asked.push(message) };
    node.port.onmessage({ data: worker });
    let mixed = 0;
    return {
        asked,
        answer() {
            const { blocks } = asked.shift();
            const samples = new Float32Array(blocks * 480 * 2);
            for (let frame = 0; frame < samples.length / 2; frame += 1) {
                mixed += 1;
                samples[frame * 2] = mixed;
                samples[frame * 2 + 1] = -mixed;
            }
            worker.onmessage({ data: samples });
        },
        play() {
            const output = [new Float32Array(QUANTUM), new Float32Array(QUANTUM)];
            assert.equal(node.process([], [output]), true);
            return output;
        },
    };
}

test('the mix plays in order on both channels, with six blocks here or asked for', () => {
    const page = speaker();
    page.play();
    assert.deepEqual(page.asked, [{ blocks: 6, gaps: 0, gapFrames: 0 }], 'all of it at once, and before any sound there is no gap');
    page.play();
    assert.equal(page.asked.length, 1, 'nothing twice');
    page.answer();
    let next = 1;
    for (let quantum = 0; quantum < 100; quantum += 1) {
        const [left, right] = page.play();
        for (let frame = 0; frame < QUANTUM; frame += 1, next += 1) {
            assert.deepEqual([left[frame], right[frame]], [next, -next]);
        }
        while (page.asked.length) {
            assert.deepEqual(page.asked[0], { blocks: 1, gaps: 0, gapFrames: 0 });
            page.answer();
        }
    }
});

test('a late worker leaves one counted gap, the mix goes on where it was and stays a block further ahead', () => {
    const page = speaker();
    page.play();
    page.answer();
    const mixed = 6 * 480;
    const played = [];
    while (played.length < mixed + 2 * QUANTUM) played.push(...page.play()[0]);
    assert.deepEqual(played.slice(mixed - 1, mixed + 1), [mixed, 0]);
    while (page.asked.length) page.answer();
    assert.equal(page.play()[0][0], mixed + 1);
    while (!page.asked.length) page.play();
    const { gaps, gapFrames } = page.asked[0];
    assert.deepEqual([gaps, gapFrames], [1, played.length - mixed]);
});

test('a browser that refuses the sound worker leaves the game a port and one warning', async (t) => {
    const gestures = [];
    globalThis.document = { addEventListener: (_gesture, play) => gestures.push(play) };
    globalThis.Worker = class {
        constructor() {
            throw new DOMException('not here', 'SecurityError');
        }
    };
    globalThis.AudioContext = class {
        constructor() {
            assert.fail('there is nothing to play');
        }
    };
    const warn = t.mock.method(console, 'warn', () => {});
    const { startSound } = await import('./speaker.mjs');
    const port = startSound();
    port.postMessage('what to play');
    for (const play of gestures) play();
    assert.deepEqual(warn.mock.calls.map(({ arguments: [said] }) => said), ['This page plays no sound: not here']);
});
