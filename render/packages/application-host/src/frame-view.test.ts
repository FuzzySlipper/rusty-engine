import assert from 'node:assert/strict';
import test from 'node:test';

import { advanceRustyApplicationFrameCursor, createRustyApplicationPictureWaits } from './frame-view.js';

test('a viewer shows newer frames and skips one that arrives late', () => {
  const first = advanceRustyApplicationFrameCursor({ newest: 0, nextAfter: 0 }, 0, 5);
  assert.deepEqual(first, { show: true, newest: 5, nextAfter: 5 });
  const next = advanceRustyApplicationFrameCursor(first, 5, 6);
  assert.deepEqual(next, { show: true, newest: 6, nextAfter: 6 });
  // The other outstanding request answers with frame 6 too: not shown again.
  const late = advanceRustyApplicationFrameCursor(next, 5, 6);
  assert.deepEqual(late, { show: false, newest: 6, nextAfter: 7 });
});

test('a runtime that restarted its frame numbering is followed from its frame', () => {
  // The viewer waited after frame 8096 of the replaced runtime; the new
  // runtime answers with its frame 30.
  const restarted = advanceRustyApplicationFrameCursor({ newest: 8096, nextAfter: 8096 }, 8096, 30);
  assert.deepEqual(restarted, { show: true, newest: 30, nextAfter: 30 });
});

/** Whether `wait` has resolved by now. */
async function resolved(wait: Promise<void>): Promise<boolean> {
  return Promise.race([wait.then(() => true), new Promise<boolean>((resolve) => setTimeout(() => resolve(false), 5))]);
}

test('UI waits for the picture of its update, or a later one', async () => {
  const pictures = createRustyApplicationPictureWaits();
  pictures.show(4);
  assert.equal(await resolved(pictures.shown(4)), true, 'already on screen');
  const [next, later] = [pictures.shown(5), pictures.shown(8)];
  assert.equal(await resolved(next), false);
  pictures.show(6);
  assert.equal(await resolved(next), true, 'a page may skip pictures');
  assert.equal(await resolved(later), false);
  pictures.show(Infinity);
  assert.equal(await resolved(later), true, 'no picture will follow');
});

test('a page under which the window draws asks only while its UI waits', async () => {
  const asked: number[] = [];
  let window = 0;
  const pictures = createRustyApplicationPictureWaits(async (update) => {
    asked.push(update);
    await new Promise((resolve) => setTimeout(resolve, 1));
    return window >= update;
  });
  assert.deepEqual(asked, []);
  const [late, soon] = [pictures.shown(9), pictures.shown(3)];
  window = 3;
  await soon;
  assert.equal(await resolved(late), false);
  window = 9;
  await late;
  const answered = asked.length;
  await pictures.shown(7);
  await new Promise((resolve) => setTimeout(resolve, 5));
  assert.equal(asked.length, answered, 'nobody waits, nothing is asked');
});
