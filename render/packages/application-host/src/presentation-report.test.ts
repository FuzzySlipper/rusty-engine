import assert from 'node:assert/strict';
import test from 'node:test';

import { anchorRect, createRustyApplicationPresentationReporter } from './presentation-report.js';

test('an anchored element is normalized to the surface, bottom-left based', () => {
  const surface = { left: 10, top: 20, width: 800, height: 400 };
  // The right half's upper quarter: 100 px down from the surface's top.
  const element = { left: 410, top: 20, width: 400, height: 100 };
  assert.deepEqual(anchorRect(surface, element), { x: 0.5, y: 0.75, width: 0.5, height: 0.25 });
});

test('a report reads its empty response, so the request finishes rather than aborts', async () => {
  let read = false;
  let posts = 0;
  const original = globalThis.fetch;
  globalThis.fetch = (async () => {
    posts += 1;
    return {
      ok: true,
      status: 204,
      arrayBuffer: async () => {
        read = true;
        return new ArrayBuffer(0);
      },
    };
  }) as unknown as typeof fetch;
  const window = new EventTarget();
  const document = Object.assign(new EventTarget(), { defaultView: window, visibilityState: 'visible' });
  try {
    const surface = {
      getBoundingClientRect: () => ({ left: 0, top: 0, width: 640, height: 360 }),
      ownerDocument: document,
    } as unknown as HTMLElement;
    const reporter = createRustyApplicationPresentationReporter(surface, () => 1);
    reporter.tick();
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.equal(read, true);
    reporter.tick();
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.equal(posts, 1, 'an unchanged report is not sent again');
    // A page that regains focus takes the presentation back from another.
    window.dispatchEvent(new Event('focus'));
    reporter.tick();
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.equal(posts, 2);
    reporter.dispose();
  } finally {
    globalThis.fetch = original;
  }
});

test('a host that gives its own post receives the report, and a report it did not take is sent again', async () => {
  const taken: unknown[] = [];
  let take = false;
  const document = Object.assign(new EventTarget(), { defaultView: new EventTarget(), visibilityState: 'visible' });
  const surface = {
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 640, height: 360 }),
    ownerDocument: document,
  } as unknown as HTMLElement;
  const reporter = createRustyApplicationPresentationReporter(surface, () => 1.5, async (report) => {
    taken.push(report);
    return take;
  });
  reporter.tick();
  await new Promise((resolve) => setTimeout(resolve, 0));
  take = true;
  reporter.tick();
  await new Promise((resolve) => setTimeout(resolve, 0));
  reporter.tick();
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(taken.length, 2, 'sent again until it is taken, then only on change');
  assert.deepEqual(taken[1], { cssWidth: 640, cssHeight: 360, devicePixelRatio: 1, uiScale: 1.5, anchors: [] });
  reporter.dispose();
});
