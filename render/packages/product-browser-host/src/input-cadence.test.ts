import assert from 'node:assert/strict';
import test from 'node:test';
import type { RuntimeInputWireEvent } from '@rusty-engine/application-host';
import { createProductBrowserInputCadence } from './input-cadence.js';

const PRESSED: RuntimeInputWireEvent = {
  runtime: { instanceId: '1', generation: '1', controlRevision: '1' },
  sequence: '1',
  context: 'gameplay.default',
  fact: { kind: 'key', code: 'key-w', edge: 'pressed' },
};
const RELEASED: RuntimeInputWireEvent = {
  ...PRESSED,
  sequence: '2',
  fact: { kind: 'key', code: 'key-w', edge: 'released' },
};

/** A cadence over one ingress queue, whose first send waits for `release`. */
function page(options: { readonly ready?: () => boolean; readonly holdFirstSend?: boolean } = {}) {
  const queued: RuntimeInputWireEvent[] = [];
  const batches: Array<readonly RuntimeInputWireEvent[]> = [];
  const failures: unknown[] = [];
  const counts = { samples: 0 };
  let release: (cause?: unknown) => void = () => undefined;
  const firstSend = new Promise<void>((resolve, reject) => {
    release = (cause) => { if (cause === undefined) resolve(); else reject(cause); };
  });
  const cadence = createProductBrowserInputCadence({
    isReady: options.ready ?? (() => true),
    enqueueOperation: (operation) => operation(),
    sampleInput: () => {
      counts.samples += 1;
      return queued.splice(0);
    },
    sendInput: async (batch) => {
      batches.push(batch);
      if (options.holdFirstSend === true && batches.length === 1) await firstSend;
    },
    onFailure: (cause) => { failures.push(cause); },
  });
  return { cadence, queued, batches, failures, counts, release };
}

test('a delivery sends what ingress holds, and an empty one sends nothing', async () => {
  const { cadence, queued, batches, failures } = page();
  cadence.deliver();
  await cadence.settle();
  assert.deepEqual(batches, []);
  queued.push(PRESSED, RELEASED);
  cadence.deliver();
  await cadence.settle();
  assert.deepEqual(batches, [[PRESSED, RELEASED]]);
  assert.deepEqual(failures, []);
});

test('deliveries during a slow send coalesce while ingress preserves ordered edges', async () => {
  const { cadence, queued, batches, counts, release } = page({ holdFirstSend: true });
  queued.push(PRESSED);
  cadence.deliver();
  cadence.deliver();
  queued.push(RELEASED);
  for (let wake = 0; wake < 40; wake += 1) cadence.deliver();
  queued.push({ ...PRESSED, sequence: '3' });
  release();
  await cadence.settle();
  assert.deepEqual(batches, [[PRESSED], [RELEASED, { ...PRESSED, sequence: '3' }]]);
  assert.equal(counts.samples, 2, 'one follow-up, however many deliveries were asked for');
});

test('a slow send keeps ingress overflow recovery bounded after more than 1024 input wakes', async () => {
  const { cadence, queued, batches, counts, failures, release } = page({ holdFirstSend: true });
  const overflowClear: RuntimeInputWireEvent = {
    ...PRESSED,
    sequence: '0',
    fact: { kind: 'clear', reason: 'ingress-overflow' },
  };
  queued.push(PRESSED);
  cadence.deliver();
  for (let wake = 0; wake < 1_025; wake += 1) cadence.deliver();
  // This is the application ingress outcome: overflow replaces stale input
  // with its one clear, and a later physical edge follows it in queue order.
  queued.push(overflowClear, PRESSED);
  release();
  await cadence.settle();
  assert.deepEqual(failures, []);
  assert.deepEqual(batches, [[PRESSED], [overflowClear, PRESSED]]);
  assert.equal(counts.samples, 2);
});

test('a failed send is reported and later input still goes out', async () => {
  const { cadence, queued, batches, failures, release } = page({ holdFirstSend: true });
  queued.push(PRESSED);
  cadence.deliver();
  cadence.deliver();
  queued.push(RELEASED);
  const refused = new Error('no answer');
  release(refused);
  await cadence.settle();
  assert.deepEqual(failures, [refused]);
  assert.deepEqual(batches, [[PRESSED], [RELEASED]]);
});

test('a page that is not ready, or is disposed, samples nothing', async () => {
  let ready = false;
  const { cadence, queued, batches, counts } = page({ ready: () => ready });
  queued.push(PRESSED);
  cadence.deliver();
  await cadence.settle();
  assert.equal(counts.samples, 0, 'its input stays in ingress');
  ready = true;
  cadence.dispose();
  cadence.deliver();
  await cadence.settle();
  assert.deepEqual([batches, counts.samples], [[], 0]);
});
