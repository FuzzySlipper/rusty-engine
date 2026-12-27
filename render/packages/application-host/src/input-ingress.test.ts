import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  createRustyApplicationInputIngress,
  createRustyApplicationInputQueue,
  normalizeRustyApplicationKeyboardControl,
} from './input-ingress.js';

const U64_MAXIMUM = 18_446_744_073_709_551_615n;

const INITIAL = {
  runtime: { instanceId: '7', generation: '3', controlRevision: '11' },
  context: 'gameplay.default',
} as const;

void test('input ingress normalizes exactly the Engine keyboard catalog', () => {
  assert.equal(normalizeRustyApplicationKeyboardControl('KeyW'), 'key-w');
  assert.equal(normalizeRustyApplicationKeyboardControl('Digit7'), 'digit-7');
  assert.equal(normalizeRustyApplicationKeyboardControl('ShiftLeft'), 'shift-left');
  assert.equal(normalizeRustyApplicationKeyboardControl('ControlRight'), 'control-right');
  assert.equal(normalizeRustyApplicationKeyboardControl('ArrowUp'), 'arrow-up');
  assert.equal(normalizeRustyApplicationKeyboardControl('ArrowDown'), 'arrow-down');
  assert.equal(normalizeRustyApplicationKeyboardControl('ArrowLeft'), 'arrow-left');
  assert.equal(normalizeRustyApplicationKeyboardControl('ArrowRight'), 'arrow-right');
  for (const code of ['Backspace', ...Array.from({ length: 12 }, (_, index) => `F${index + 1}`)]) {
    assert.equal(normalizeRustyApplicationKeyboardControl(code), code.toLowerCase());
  }
  assert.equal(normalizeRustyApplicationKeyboardControl('F13'), null);
  assert.equal(normalizeRustyApplicationKeyboardControl('Tab'), 'tab');
  assert.equal(normalizeRustyApplicationKeyboardControl('BracketLeft'), 'bracket-left');
  assert.equal(normalizeRustyApplicationKeyboardControl('Numpad7'), 'numpad-7');
  assert.equal(normalizeRustyApplicationKeyboardControl('NumpadEnter'), 'numpad-enter');
  assert.equal(normalizeRustyApplicationKeyboardControl('PrintScreen'), null);
  assert.equal(normalizeRustyApplicationKeyboardControl('KeyAA'), null);
});

void test('unlocked gameplay reports the cursor position, never pointer deltas, even if another caller holds pointer lock', () => {
  const eventTarget = createListenerTarget();
  const documentTarget = createListenerTarget();
  const canvas = { getBoundingClientRect: () => ({ left: 0, top: 0, right: 200, bottom: 100, width: 200, height: 100 }) } as unknown as HTMLCanvasElement;
  const document = {
    ...documentTarget,
    activeElement: canvas,
    pointerLockElement: canvas,
    defaultView: createListenerTarget(),
  } as unknown as Document;
  const ingress = createRustyApplicationInputIngress({ binding: INITIAL }, {
    canvas: () => canvas,
    eventTarget: eventTarget as unknown as HTMLElement,
    document,
    allowsGameplayInput: () => true,
    interactionMode: () => 'gameplay',
    active: () => true,
    focusGameplay: () => undefined,
    gamepads: () => [],
    usesPointerLock: () => false,
  });

  documentTarget.emit('pointermove', { movementX: 48, movementY: -12, clientX: 50, clientY: 25 } as PointerEvent);
  // The same position again is no new fact.
  documentTarget.emit('pointermove', { movementX: 0, movementY: 0, clientX: 50, clientY: 25 } as PointerEvent);
  assert.deepEqual(ingress.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'pointer-position', x: 0.25, y: 0.75 },
  ]);
  ingress.dispose();
});

void test('a click carries its cursor position while the pointer is unlocked, and none while locked', () => {
  const eventTarget = createListenerTarget();
  const documentTarget = createListenerTarget();
  const canvas = { getBoundingClientRect: () => ({ left: 0, top: 0, right: 200, bottom: 100, width: 200, height: 100 }) } as unknown as HTMLCanvasElement;
  let locked: HTMLCanvasElement | null = null;
  let usesPointerLock = false;
  const document = {
    ...documentTarget,
    activeElement: canvas,
    get pointerLockElement() { return locked; },
    defaultView: createListenerTarget(),
  } as unknown as Document;
  const ingress = createRustyApplicationInputIngress({ binding: INITIAL }, {
    canvas: () => canvas,
    eventTarget: eventTarget as unknown as HTMLElement,
    document,
    allowsGameplayInput: () => true,
    interactionMode: () => 'gameplay',
    active: () => true,
    focusGameplay: () => undefined,
    gamepads: () => [],
    usesPointerLock: () => usesPointerLock,
  });
  eventTarget.emit('pointerdown', { button: 0, clientX: 150, clientY: 80 } as PointerEvent);
  documentTarget.emit('pointerup', { button: 0, clientX: 150, clientY: 80 } as PointerEvent);
  usesPointerLock = true;
  locked = canvas;
  eventTarget.emit('pointerdown', { button: 0, clientX: 10, clientY: 10 } as PointerEvent);
  assert.deepEqual(ingress.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'pointer-button', button: 'primary', edge: 'pressed', position: { x: 0.75, y: 0.2 } },
    { kind: 'pointer-button', button: 'primary', edge: 'released', position: { x: 0.75, y: 0.2 } },
    { kind: 'pointer-button', button: 'primary', edge: 'pressed' },
  ]);
  ingress.dispose();
});

void test('a button pressed or let go while another is held reaches the product, in either order', () => {
  for (const usesPointerLock of [true, false]) {
    for (const first of ['primary', 'secondary'] as const) {
      const eventTarget = createListenerTarget();
      const documentTarget = createListenerTarget();
      const canvas = { getBoundingClientRect: () => ({ left: 0, top: 0, right: 200, bottom: 100, width: 200, height: 100 }) } as unknown as HTMLCanvasElement;
      const document = {
        ...documentTarget,
        activeElement: canvas,
        pointerLockElement: usesPointerLock ? canvas : null,
        defaultView: createListenerTarget(),
      } as unknown as Document;
      const ingress = createRustyApplicationInputIngress({ binding: INITIAL }, {
        canvas: () => canvas,
        eventTarget: eventTarget as unknown as HTMLElement,
        document,
        allowsGameplayInput: () => true,
        interactionMode: () => 'gameplay',
        active: () => true,
        focusGameplay: () => undefined,
        gamepads: () => [],
        usesPointerLock: () => usesPointerLock,
      });
      // The guard goes up with the right button, the left one strikes, and
      // they are let go in one order or the other, as a browser reports it.
      const at = { clientX: 50, clientY: 25, movementX: 0, movementY: 0 };
      eventTarget.emit('pointerdown', { ...at, button: 2, buttons: 2 } as PointerEvent);
      documentTarget.emit('pointermove', { ...at, button: 0, buttons: 3 } as PointerEvent);
      documentTarget.emit('pointermove', { ...at, button: -1, buttons: 3 } as PointerEvent);
      const [one, last] = first === 'primary' ? [0, 2] : [2, 0];
      documentTarget.emit('pointermove', { ...at, button: one, buttons: first === 'primary' ? 2 : 1 } as PointerEvent);
      documentTarget.emit('pointerup', { ...at, button: last, buttons: 0 } as PointerEvent);
      const facts = ingress.drain().flatMap((entry) => 'fact' in entry && entry.fact.kind === 'pointer-button' ? [entry.fact] : []);
      assert.deepEqual(facts.map((fact) => `${fact.button} ${fact.edge}`), [
        'secondary pressed',
        'primary pressed',
        `${first} released`,
        `${first === 'primary' ? 'secondary' : 'primary'} released`,
      ]);
      ingress.dispose();
    }
  }
});

void test('the press that takes pointer lock reaches the product neither pressed nor released', () => {
  const eventTarget = createListenerTarget();
  const documentTarget = createListenerTarget();
  const canvas = { getBoundingClientRect: () => ({ left: 0, top: 0, right: 200, bottom: 100, width: 200, height: 100 }) } as unknown as HTMLCanvasElement;
  let locked: HTMLCanvasElement | null = null;
  let focusRequests = 0;
  const document = {
    ...documentTarget,
    activeElement: canvas,
    get pointerLockElement() { return locked; },
    defaultView: createListenerTarget(),
  } as unknown as Document;
  const ingress = createRustyApplicationInputIngress({ binding: INITIAL }, {
    canvas: () => canvas,
    eventTarget: eventTarget as unknown as HTMLElement,
    document,
    allowsGameplayInput: () => true,
    interactionMode: () => 'gameplay',
    active: () => true,
    // Granted at once, as the desktop shell grants it.
    focusGameplay: () => { focusRequests += 1; locked = canvas; },
    gamepads: () => [],
    usesPointerLock: () => true,
  });
  for (const button of [0, 2]) {
    locked = null;
    eventTarget.emit('pointerdown', { button, clientX: 150, clientY: 80 } as PointerEvent);
    documentTarget.emit('pointerup', { button } as PointerEvent);
  }
  assert.equal(focusRequests, 2);
  assert.deepEqual(ingress.drain(), []);
  eventTarget.emit('pointerdown', { button: 0 } as PointerEvent);
  documentTarget.emit('pointerup', { button: 0 } as PointerEvent);
  assert.deepEqual(ingress.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'pointer-button', button: 'primary', edge: 'pressed' },
    { kind: 'pointer-button', button: 'primary', edge: 'released' },
  ]);
  ingress.dispose();
});

void test('locked pointer movement reaches the Engine without per-event clipping', () => {
  const eventTarget = createListenerTarget();
  const documentTarget = createListenerTarget();
  const canvas = { getBoundingClientRect: () => ({ left: 0, top: 0, right: 200, bottom: 100, width: 200, height: 100 }) } as unknown as HTMLCanvasElement;
  const document = {
    ...documentTarget,
    activeElement: canvas,
    pointerLockElement: canvas,
    defaultView: createListenerTarget(),
  } as unknown as Document;
  const ingress = createRustyApplicationInputIngress({ binding: INITIAL }, {
    canvas: () => canvas,
    eventTarget: eventTarget as unknown as HTMLElement,
    document,
    allowsGameplayInput: () => true,
    interactionMode: () => 'gameplay',
    active: () => true,
    focusGameplay: () => undefined,
    gamepads: () => [],
    usesPointerLock: () => true,
  });

  documentTarget.emit('pointermove', { movementX: 480, movementY: -300 } as PointerEvent);
  documentTarget.emit('pointermove', { movementX: Number.NaN, movementY: Infinity } as PointerEvent);
  assert.deepEqual(ingress.drain().map((entry) => ('fact' in entry ? entry.fact : undefined)), [
    { kind: 'pointer-delta', x: 480, y: -300 },
  ]);
  ingress.dispose();
});

void test('a confined drawn cursor moves by the lock deltas and its point is the position, never a delta', () => {
  const eventTarget = createListenerTarget();
  const documentTarget = createListenerTarget();
  const canvas = { getBoundingClientRect: () => ({ left: 0, top: 0, right: 200, bottom: 100, width: 200, height: 100 }) } as unknown as HTMLCanvasElement;
  const document = {
    ...documentTarget,
    activeElement: canvas,
    pointerLockElement: null as unknown,
    defaultView: createListenerTarget(),
  };
  let point = { x: 0, y: 0 };
  const software = { point: () => point, move: (dx: number, dy: number) => { point = { x: point.x + dx, y: point.y + dy }; } };
  const origins: unknown[] = [];
  const ingress = createRustyApplicationInputIngress({ binding: INITIAL }, {
    canvas: () => canvas,
    eventTarget: eventTarget as unknown as HTMLElement,
    document: document as unknown as Document,
    allowsGameplayInput: () => true,
    interactionMode: () => 'gameplay',
    active: () => true,
    focusGameplay: (origin) => {
      origins.push(origin);
      if (origin !== undefined) point = origin;
      document.pointerLockElement = canvas;
    },
    gamepads: () => [],
    usesPointerLock: () => false,
    capturesPointer: () => true,
    pointerCaptured: () => document.pointerLockElement === canvas,
    softwareCursor: () => document.pointerLockElement === canvas ? software : null,
  });
  // The confining click is consumed and starts the cursor where it was.
  eventTarget.emit('pointerdown', { button: 0, clientX: 50, clientY: 50 } as PointerEvent);
  documentTarget.emit('pointerup', { button: 0, clientX: 50, clientY: 50 } as PointerEvent);
  assert.deepEqual(origins, [{ x: 50, y: 50 }]);
  // Locked, the browser freezes clientX/Y; the drawn point moves instead.
  documentTarget.emit('pointermove', { movementX: 100, movementY: -25, clientX: 50, clientY: 50 } as PointerEvent);
  eventTarget.emit('pointerdown', { button: 0, clientX: 50, clientY: 50 } as PointerEvent);
  assert.deepEqual(ingress.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'pointer-position', x: 0.75, y: 0.75 },
    { kind: 'pointer-button', button: 'primary', edge: 'pressed', position: { x: 0.75, y: 0.75 } },
  ]);
  ingress.dispose();
});

void test('input ingress preserves physical and direct UI observation order with lossless sequences', () => {
  const queue = createRustyApplicationInputQueue(8);
  assert.equal(queue.bindRuntime(INITIAL), true);
  assert.equal(queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'pressed' }), false);
  assert.equal(queue.claim('move.forward', { kind: 'digital', active: true }), false);
  assert.deepEqual(queue.drain(), [
    {
      runtime: INITIAL.runtime,
      sequence: '0',
      context: 'gameplay.default',
      fact: { kind: 'key', code: 'key-w', edge: 'pressed' },
    },
    {
      runtime: INITIAL.runtime,
      sequence: '1',
      context: 'gameplay.default',
      intent: 'move.forward',
      value: { kind: 'digital', active: true },
    },
  ]);
});

void test('Engine-published runtime cursor starts physical and direct UI input after lifecycle clear', () => {
  const queue = createRustyApplicationInputQueue(8);
  assert.equal(queue.bindRuntime({ ...INITIAL, nextSequence: '1' }), true);
  assert.equal(queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'pressed' }), false);
  assert.equal(queue.claim('move.forward', { kind: 'digital', active: true }), false);
  assert.deepEqual(queue.drain().map((entry) => entry.sequence), ['1', '2']);
});

void test('same-binding Engine cursor synchronization drops stale input and preserves concurrent entries', () => {
  const queue = createRustyApplicationInputQueue(8);
  queue.bindRuntime(INITIAL);
  queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'pressed' });
  assert.equal(queue.bindRuntime({ ...INITIAL, nextSequence: '2' }), false);
  assert.equal(queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'released' }), false);
  assert.deepEqual(queue.drain().map((entry) => entry.sequence), ['2']);

  const concurrent = createRustyApplicationInputQueue(8);
  concurrent.bindRuntime(INITIAL);
  concurrent.enqueueFact({ kind: 'key', code: 'key-a', edge: 'pressed' });
  concurrent.enqueueFact({ kind: 'key', code: 'key-a', edge: 'released' });
  concurrent.enqueueFact({ kind: 'wheel', x: 0, y: 1 });
  assert.equal(concurrent.bindRuntime({ ...INITIAL, nextSequence: '2' }), false);
  assert.deepEqual(concurrent.drain().map((entry) => entry.sequence), ['2']);
  assert.equal(concurrent.bindRuntime({ ...INITIAL, nextSequence: '1' }), false);
  assert.equal(concurrent.enqueueFact({ kind: 'key', code: 'key-d', edge: 'pressed' }), false);
  assert.equal(concurrent.drain()[0]?.sequence, '3');
});

void test('a claimed product payload is a copy the product cannot change afterwards', () => {
  const queue = createRustyApplicationInputQueue(8);
  queue.bindRuntime(INITIAL);
  const data = { sourceSlot: 3, targetSlot: 5, selected: true };
  queue.claim('inventory.drop', {
    kind: 'product-payload',
    contract: 'example.inventory.drop.v1',
    data,
  });
  data.targetSlot = 9;
  const [entry] = queue.drain();
  assert.ok(entry !== undefined && 'value' in entry);
  assert.deepEqual(entry.value, {
    kind: 'product-payload',
    contract: 'example.inventory.drop.v1',
    data: { sourceSlot: 3, targetSlot: 5, selected: true },
  });
});

void test('input ingress rebinding and context changes clear with the exact epoch ordering', () => {
  const queue = createRustyApplicationInputQueue(8);
  queue.bindRuntime(INITIAL);
  queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'pressed' });
  assert.equal(queue.bindRuntime({
    runtime: { instanceId: '7', generation: '4', controlRevision: '12' },
    context: 'gameplay.default',
  }), true);
  assert.deepEqual(queue.drain(), [{
    runtime: { instanceId: '7', generation: '4', controlRevision: '12' },
    sequence: '0',
    context: 'gameplay.default',
    fact: { kind: 'clear', reason: 'restart' },
  }]);
  assert.equal(queue.bindRuntime({
    runtime: { instanceId: '7', generation: '4', controlRevision: '13' },
    context: 'gameplay.default',
  }), true);
  assert.deepEqual(queue.drain(), [{
    runtime: { instanceId: '7', generation: '4', controlRevision: '13' },
    sequence: '0',
    context: 'gameplay.default',
    fact: { kind: 'clear', reason: 'control-revision-change' },
  }]);
  assert.equal(queue.bindRuntime({
    runtime: { instanceId: '7', generation: '4', controlRevision: '13' },
    context: 'gameplay.default',
  }), false);
  assert.equal(queue.setContext('interface.menu'), true);
  assert.deepEqual(queue.drain(), [{
    runtime: { instanceId: '7', generation: '4', controlRevision: '13' },
    sequence: '1',
    context: 'interface.menu',
    fact: { kind: 'clear', reason: 'interaction-mode-loss' },
  }]);
  queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'released' });
  assert.deepEqual(queue.drain(), [{
    runtime: { instanceId: '7', generation: '4', controlRevision: '13' },
    sequence: '2',
    context: 'interface.menu',
    fact: { kind: 'key', code: 'key-w', edge: 'released' },
  }]);
});

void test('a control change keeps queued UI claims after its clear and a restart drops them', () => {
  const queue = createRustyApplicationInputQueue(8);
  queue.bindRuntime(INITIAL);
  queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'pressed' });
  queue.claim('menu.pause', { kind: 'digital', active: true });
  const replaced = { instanceId: '7', generation: '3', controlRevision: '12' };
  assert.equal(queue.bindRuntime({ runtime: replaced, context: 'gameplay.default', nextSequence: '1' }), true);
  assert.deepEqual(queue.drain(), [{
    runtime: replaced,
    sequence: '1',
    context: 'gameplay.default',
    fact: { kind: 'clear', reason: 'control-revision-change' },
  }, {
    runtime: replaced,
    sequence: '2',
    context: 'gameplay.default',
    intent: 'menu.pause',
    value: { kind: 'digital', active: true },
  }]);
  queue.claim('menu.pause', { kind: 'digital', active: true });
  const restarted = { instanceId: '7', generation: '4', controlRevision: '13' };
  assert.equal(queue.bindRuntime({ runtime: restarted, context: 'gameplay.default' }), true);
  assert.deepEqual(queue.drain(), [{
    runtime: restarted,
    sequence: '0',
    context: 'gameplay.default',
    fact: { kind: 'clear', reason: 'restart' },
  }]);
});

void test('a claim queued while the window moves the cursor survives that receipt and the release binding', () => {
  const queue = createRustyApplicationInputQueue(8);
  const routed = { instanceId: '7', generation: '3', controlRevision: '12' };
  queue.bindRuntime({ runtime: routed, context: 'gameplay.default', nextSequence: '10' });
  queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'pressed' });
  queue.claim('menu.pause', { kind: 'digital', active: true });
  // A window receipt reports its own facts through sequence 11.
  assert.equal(queue.bindRuntime({ runtime: routed, context: 'gameplay.default', nextSequence: '12' }), false);
  const returned = { instanceId: '7', generation: '3', controlRevision: '13' };
  assert.equal(queue.bindRuntime({ runtime: returned, context: 'gameplay.default', nextSequence: '1' }), true);
  assert.deepEqual(queue.drain(), [{
    runtime: returned,
    sequence: '1',
    context: 'gameplay.default',
    fact: { kind: 'clear', reason: 'control-revision-change' },
  }, {
    runtime: returned,
    sequence: '2',
    context: 'gameplay.default',
    intent: 'menu.pause',
    value: { kind: 'digital', active: true },
  }]);
});

void test('cursor reconciliation renumbers a kept claim from the cursor and drops passed facts', () => {
  const queue = createRustyApplicationInputQueue(8);
  const routed = { instanceId: '7', generation: '3', controlRevision: '12' };
  queue.bindRuntime({ runtime: routed, context: 'gameplay.default', nextSequence: '10' });
  queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'pressed' });
  queue.claim('menu.pause', { kind: 'digital', active: true });
  queue.bindRuntime({ runtime: routed, context: 'gameplay.default', nextSequence: '12' });
  queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'released' });
  assert.deepEqual(queue.drain().map((entry) => [entry.sequence, 'intent' in entry]), [
    ['12', true],
    ['13', false],
  ]);
});

void test('managed interface events preserve a claimed product payload while releasing physical input', () => {
  const eventTarget = createListenerTarget();
  const documentTarget = createListenerTarget();
  const canvas = { getBoundingClientRect: () => ({ left: 0, top: 0, right: 200, bottom: 100, width: 200, height: 100 }) } as unknown as HTMLCanvasElement;
  const document = {
    ...documentTarget,
    activeElement: canvas,
    pointerLockElement: null,
    defaultView: createListenerTarget(),
  } as unknown as Document;
  let acceptsGameplayInput = true;
  const ingress = createRustyApplicationInputIngress({ binding: INITIAL }, {
    canvas: () => canvas,
    eventTarget: eventTarget as unknown as HTMLElement,
    document,
    allowsGameplayInput: () => acceptsGameplayInput,
    interactionMode: () => acceptsGameplayInput ? 'gameplay' : 'interface',
    active: () => true,
    focusGameplay: () => undefined,
    gamepads: () => [],
  });

  documentTarget.emit('keydown', { code: 'KeyW' } as KeyboardEvent);
  ingress.claim('inventory.drop', {
    kind: 'product-payload',
    contract: 'example.inventory.drop.v1',
    data: { sourceSlot: 3, targetSlot: 5 },
  });
  acceptsGameplayInput = false;
  documentTarget.emit('pointermove', {} as PointerEvent);
  documentTarget.emit('pointermove', {} as PointerEvent);
  eventTarget.emit('pointerdown', { button: 0 } as PointerEvent);

  assert.deepEqual(ingress.drain(), [
    {
      runtime: INITIAL.runtime,
      sequence: '0',
      context: INITIAL.context,
      fact: { kind: 'key', code: 'key-w', edge: 'pressed' },
    },
    {
      runtime: INITIAL.runtime,
      sequence: '1',
      context: INITIAL.context,
      intent: 'inventory.drop',
      value: {
        kind: 'product-payload',
        contract: 'example.inventory.drop.v1',
        data: { sourceSlot: 3, targetSlot: 5 },
      },
    },
    {
      runtime: INITIAL.runtime,
      sequence: '2',
      context: INITIAL.context,
      fact: { kind: 'clear', reason: 'interaction-mode-loss' },
    },
  ]);
  ingress.dispose();
});

void test('focus and pointer-lock loss keep a queued direct product payload; context and restart invalidation discard it', () => {
  const queue = createRustyApplicationInputQueue(8);
  queue.bindRuntime(INITIAL);
  const claim = (): void => {
    queue.claim('inventory.drop', {
      kind: 'product-payload',
      contract: 'example.inventory.drop.v1',
      data: { sourceSlot: 3, targetSlot: 5 },
    });
  };

  claim();
  queue.clear('pointer-lock-loss');
  queue.clear('focus-loss');
  assert.deepEqual(queue.drain().map((entry) => 'fact' in entry ? entry.fact.kind : entry.intent), [
    'inventory.drop',
    'clear',
    'clear',
  ]);

  claim();
  queue.setContext('interface.menu');
  assert.deepEqual(queue.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'clear', reason: 'interaction-mode-loss' },
  ]);

  claim();
  queue.bindRuntime({
    runtime: { instanceId: '7', generation: '4', controlRevision: '12' },
    context: 'interface.menu',
  });
  assert.deepEqual(queue.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'clear', reason: 'restart' },
  ]);
});

void test('input ingress rebaselines held keyboard and pointer state without replaying an uncertain batch', () => {
  const eventTarget = createListenerTarget();
  const documentTarget = createListenerTarget();
  const windowTarget = createListenerTarget();
  const canvas = { getBoundingClientRect: () => ({ left: 0, top: 0, right: 200, bottom: 100, width: 200, height: 100 }) } as unknown as HTMLCanvasElement;
  const document = {
    ...documentTarget,
    activeElement: canvas,
    pointerLockElement: canvas,
    defaultView: windowTarget,
  } as unknown as Document;
  const ingress = createRustyApplicationInputIngress({ binding: INITIAL }, {
    canvas: () => canvas,
    eventTarget: eventTarget as unknown as HTMLElement,
    document,
    allowsGameplayInput: () => true,
    interactionMode: () => 'gameplay',
    active: () => true,
    focusGameplay: () => undefined,
    gamepads: () => [],
  });
  documentTarget.emit('keydown', { code: 'KeyW' } as KeyboardEvent);
  eventTarget.emit('pointerdown', { button: 0 } as PointerEvent);
  // This is the batch whose result became ambiguous. It is intentionally not
  // kept for a second send.
  ingress.drain();
  ingress.rebaselineRuntime({
    runtime: { instanceId: '7', generation: '3', controlRevision: '12' },
    context: INITIAL.context,
    nextSequence: '1',
  });
  assert.deepEqual(ingress.drain(), [
    {
      runtime: { instanceId: '7', generation: '3', controlRevision: '12' },
      sequence: '1',
      context: INITIAL.context,
      fact: { kind: 'key', code: 'key-w', edge: 'pressed' },
    },
    {
      runtime: { instanceId: '7', generation: '3', controlRevision: '12' },
      sequence: '2',
      context: INITIAL.context,
      fact: { kind: 'pointer-button', button: 'primary', edge: 'pressed' },
    },
  ]);
  ingress.dispose();
});

void test('a key the interface handled, whose handler returns to gameplay at once, never reaches gameplay', () => {
  const eventTarget = createListenerTarget();
  const documentTarget = createListenerTarget();
  const canvas = { getBoundingClientRect: () => ({ left: 0, top: 0, right: 200, bottom: 100, width: 200, height: 100 }) } as unknown as HTMLCanvasElement;
  const document = {
    ...documentTarget,
    activeElement: canvas,
    pointerLockElement: canvas,
    defaultView: createListenerTarget(),
  } as unknown as Document;
  // As the application host decides: a handled event, or one outside gameplay, is not gameplay's.
  let mode: 'gameplay' | 'interface' = 'interface';
  const ingress = createRustyApplicationInputIngress({ binding: INITIAL }, {
    canvas: () => canvas,
    eventTarget: eventTarget as unknown as HTMLElement,
    document,
    allowsGameplayInput: (event) => !event.defaultPrevented && mode === 'gameplay',
    interactionMode: () => mode,
    active: () => true,
    focusGameplay: () => undefined,
    gamepads: () => [],
  });
  const facts = (): unknown[] => ingress.drain().flatMap((entry) => 'fact' in entry && entry.fact.kind !== 'clear' ? [entry.fact] : []);
  // The page's capture-phase handler closes its menu on Escape, prevents the
  // default and returns to gameplay before the ingress hears the keydown, as
  // under Servo, which grants the pointer lock within the same event.
  mode = 'gameplay';
  documentTarget.emit('keydown', { code: 'Escape', defaultPrevented: true } as KeyboardEvent);
  documentTarget.emit('keyup', { code: 'Escape', defaultPrevented: false } as KeyboardEvent);
  assert.deepEqual(facts(), []);
  // A later rebaseline has no Escape held to replay.
  ingress.rebaselineRuntime({ runtime: { instanceId: '7', generation: '3', controlRevision: '12' }, context: INITIAL.context, nextSequence: '1' });
  assert.deepEqual(facts(), []);
  // A fresh press in gameplay is gameplay's.
  documentTarget.emit('keydown', { code: 'Escape', defaultPrevented: false } as KeyboardEvent);
  documentTarget.emit('keyup', { code: 'Escape', defaultPrevented: false } as KeyboardEvent);
  assert.deepEqual(facts(), [
    { kind: 'key', code: 'escape', edge: 'pressed' },
    { kind: 'key', code: 'escape', edge: 'released' },
  ]);
  ingress.dispose();
});

void test('controller pressure survives subthreshold changes, neutral, rebaseline and disconnect', () => {
  const canvas = { getBoundingClientRect: () => ({ left: 0, top: 0, right: 200, bottom: 100, width: 200, height: 100 }) } as unknown as HTMLCanvasElement;
  const document = {
    ...createListenerTarget(), activeElement: canvas, pointerLockElement: null,
    defaultView: createListenerTarget(),
  } as unknown as Document;
  let pressure = 0.25;
  let connected = true;
  const ingress = createRustyApplicationInputIngress({ binding: INITIAL, selectedController: { index: 0 } }, {
    canvas: () => canvas, eventTarget: createListenerTarget() as unknown as HTMLElement, document,
    allowsGameplayInput: () => true, interactionMode: () => 'gameplay', active: () => true,
    focusGameplay: () => undefined,
    gamepads: () => [{ connected, axes: [0, 0, 0, 0],
      buttons: Array.from({ length: 16 }, (_, index) => ({
        value: index === 7 ? pressure : 0, pressed: index === 7 && pressure > 0.5,
      })),
    } as unknown as Gamepad],
  });
  ingress.drain();
  for (const value of [0.25, 0.4]) {
    pressure = value;
    ingress.sampleController();
    assert.deepEqual(ingress.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
      { kind: 'controller-button-value', button: 'button-7', value },
    ]);
  }
  pressure = 0.75;
  ingress.sampleController();
  assert.deepEqual(ingress.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'controller-button-value', button: 'button-7', value: 0.75 },
    { kind: 'controller-button', button: 'button-7', edge: 'pressed' },
  ]);
  ingress.sampleController();
  assert.deepEqual(ingress.drain(), []);
  pressure = 0;
  ingress.sampleController();
  assert.deepEqual(ingress.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'controller-button-value', button: 'button-7', value: 0 },
    { kind: 'controller-button', button: 'button-7', edge: 'released' },
  ]);
  pressure = 0.25;
  ingress.rebaselineRuntime({ ...INITIAL,
    runtime: { ...INITIAL.runtime, controlRevision: '12' }, nextSequence: '1',
  });
  assert.deepEqual(ingress.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'controller-button-value', button: 'button-7', value: 0.25 },
  ]);
  connected = false;
  ingress.sampleController();
  assert.deepEqual(ingress.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'clear', reason: 'interaction-mode-loss' },
  ]);
  ingress.dispose();
});

void test('selected controller disconnect neutralizes held stick, trigger pressure, and button edges', () => {
  const eventTarget = createListenerTarget();
  const windowTarget = createListenerTarget();
  const canvas = { getBoundingClientRect: () => ({ left: 0, top: 0, right: 200, bottom: 100, width: 200, height: 100 }) } as unknown as HTMLCanvasElement;
  let connected = true;
  const axes = [0.6, -0.25, 0, 0];
  const buttons = Array.from({ length: 16 }, (_, index) => ({
    value: index === 0 ? 1 : index === 7 ? 0.8 : 0,
    pressed: index === 0 || index === 7,
  }));
  const gamepad = {
    index: 0,
    get connected() { return connected; },
    axes,
    buttons,
  } as unknown as Gamepad;
  const document = {
    ...createListenerTarget(),
    activeElement: canvas,
    pointerLockElement: null,
    defaultView: windowTarget,
  } as unknown as Document;
  const ingress = createRustyApplicationInputIngress({
    binding: INITIAL,
    selectedController: { index: 0 },
  }, {
    canvas: () => canvas,
    eventTarget: eventTarget as unknown as HTMLElement,
    document,
    allowsGameplayInput: () => true,
    interactionMode: () => 'gameplay',
    active: () => true,
    focusGameplay: () => undefined,
    gamepads: () => [gamepad],
  });

  assert.equal(ingress.sampleController(), 6);
  assert.deepEqual(ingress.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'controller-axis', axis: 'axis-0', value: 0.6 },
    { kind: 'controller-axis', axis: 'axis-1', value: -0.25 },
    { kind: 'controller-button-value', button: 'button-0', value: 1 },
    { kind: 'controller-button', button: 'button-0', edge: 'pressed' },
    { kind: 'controller-button-value', button: 'button-7', value: 0.8 },
    { kind: 'controller-button', button: 'button-7', edge: 'pressed' },
  ]);

  connected = false;
  windowTarget.emit('gamepaddisconnected', { gamepad } as unknown as GamepadEvent);
  assert.deepEqual(ingress.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'clear', reason: 'interaction-mode-loss' },
  ]);
  assert.equal(ingress.sampleController(), 0);
  assert.deepEqual(ingress.drain(), []);

  connected = true;
  axes[0] = 0;
  axes[1] = 0;
  buttons[0]!.value = 0;
  buttons[0]!.pressed = false;
  buttons[7]!.value = 0;
  buttons[7]!.pressed = false;
  assert.equal(ingress.sampleController(), 0);
  assert.deepEqual(ingress.drain(), []);

  axes[0] = 0.6;
  axes[1] = -0.25;
  buttons[0]!.value = 1;
  buttons[0]!.pressed = true;
  buttons[7]!.value = 0.8;
  buttons[7]!.pressed = true;
  assert.equal(ingress.sampleController(), 6);
  assert.deepEqual(ingress.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'controller-axis', axis: 'axis-0', value: 0.6 },
    { kind: 'controller-axis', axis: 'axis-1', value: -0.25 },
    { kind: 'controller-button-value', button: 'button-0', value: 1 },
    { kind: 'controller-button', button: 'button-0', edge: 'pressed' },
    { kind: 'controller-button-value', button: 'button-7', value: 0.8 },
    { kind: 'controller-button', button: 'button-7', edge: 'pressed' },
  ]);
  ingress.dispose();
});

void test('controller sampling clears on focus loss, skips gamepad reads while unfocused, and rebaselines on refocus', () => {
  const eventTarget = createListenerTarget();
  const windowTarget = createListenerTarget();
  const canvas = { getBoundingClientRect: () => ({ left: 0, top: 0, right: 200, bottom: 100, width: 200, height: 100 }) } as unknown as HTMLCanvasElement;
  let focused = true;
  let gamepadReads = 0;
  let wakeups = 0;
  const axes = [0.4, 0, 0, 0];
  const buttons = Array.from({ length: 16 }, (_, index) => ({
    value: index === 7 ? 0.6 : 0,
    pressed: index === 7,
  }));
  const gamepad = {
    index: 0,
    connected: true,
    axes,
    buttons,
  } as unknown as Gamepad;
  const document = {
    ...createListenerTarget(),
    get activeElement() { return focused ? canvas : null; },
    pointerLockElement: null,
    defaultView: windowTarget,
    hasFocus: () => focused,
  } as unknown as Document;
  const ingress = createRustyApplicationInputIngress({
    binding: INITIAL,
    selectedController: { index: 0 },
    onAvailable: () => { wakeups += 1; },
  }, {
    canvas: () => canvas,
    eventTarget: eventTarget as unknown as HTMLElement,
    document,
    allowsGameplayInput: () => true,
    interactionMode: () => 'gameplay',
    active: () => true,
    focusGameplay: () => undefined,
    gamepads: () => {
      gamepadReads += 1;
      return [gamepad];
    },
  });

  assert.equal(ingress.sampleController(), 3);
  assert.deepEqual(ingress.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'controller-axis', axis: 'axis-0', value: 0.4 },
    { kind: 'controller-button-value', button: 'button-7', value: 0.6 },
    { kind: 'controller-button', button: 'button-7', edge: 'pressed' },
  ]);

  focused = false;
  windowTarget.emit('blur', {} as Event);
  assert.deepEqual(ingress.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'clear', reason: 'focus-loss' },
  ]);
  assert.equal(gamepadReads, 1);

  axes[0] = 0.8;
  buttons[7]!.value = 0.9;
  assert.equal(ingress.sampleController(), 0);
  assert.equal(gamepadReads, 1);
  assert.ok(ingress.drain().every((entry) => 'fact' in entry && entry.fact.kind === 'clear'));
  const blockedWakeups = wakeups;
  // The host's input pump samples again after it sends a clear. Repeated
  // blocked samples must not schedule another request or read the device.
  for (let index = 0; index < 10; index += 1) {
    assert.equal(ingress.sampleController(), 0);
    assert.deepEqual(ingress.drain(), []);
  }
  assert.equal(wakeups, blockedWakeups);
  assert.equal(gamepadReads, 1);

  focused = true;
  assert.equal(ingress.sampleController(), 3);
  assert.deepEqual(ingress.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'controller-axis', axis: 'axis-0', value: 0.8 },
    { kind: 'controller-button-value', button: 'button-7', value: 0.9 },
    { kind: 'controller-button', button: 'button-7', edge: 'pressed' },
  ]);
  // A subsequent focus loss still clears held input, even without a DOM blur.
  focused = false;
  assert.equal(ingress.sampleController(), 0);
  assert.deepEqual(ingress.drain().map((entry) => 'fact' in entry ? entry.fact : entry), [
    { kind: 'clear', reason: 'interaction-mode-loss' },
  ]);
  assert.equal(ingress.sampleController(), 0);
  assert.deepEqual(ingress.drain(), []);
  ingress.dispose();
});

void test('input ingress fails closed on bounded-queue overflow', () => {
  const queue = createRustyApplicationInputQueue(2);
  queue.bindRuntime(INITIAL);
  assert.equal(queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'pressed' }), false);
  assert.equal(queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'released' }), false);
  assert.equal(queue.enqueueFact({ kind: 'wheel', x: 0, y: 1 }), true);
  assert.deepEqual(queue.drain(), [{
    runtime: INITIAL.runtime,
    sequence: '0',
    context: INITIAL.context,
    fact: { kind: 'clear', reason: 'ingress-overflow' },
  }]);
});

void test('same-epoch losses clear after undispatched input; a restart replaces it at its first sequence without gaps', () => {
  const queue = createRustyApplicationInputQueue(8);
  queue.bindRuntime(INITIAL);
  queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'pressed' });
  queue.claim('menu', { kind: 'product-payload', contract: 'example.menu.v1', data: { open: true } });
  queue.clear('focus-loss');
  queue.clear('focus-loss');
  queue.clear('pointer-lock-loss');
  assert.deepEqual(queue.drain().map((entry) => [entry.sequence, 'fact' in entry ? entry.fact : entry.intent]), [
    ['0', { kind: 'key', code: 'key-w', edge: 'pressed' }],
    ['1', 'menu'],
    ['2', { kind: 'clear', reason: 'focus-loss' }],
    ['3', { kind: 'clear', reason: 'pointer-lock-loss' }],
  ]);
  queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'pressed' });
  queue.claim('menu', { kind: 'product-payload', contract: 'example.menu.v1', data: { open: false } });
  queue.clear('restart');
  assert.deepEqual(queue.drain(), [{
    runtime: INITIAL.runtime,
    sequence: '4',
    context: INITIAL.context,
    fact: { kind: 'clear', reason: 'restart' },
  }]);
  queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'released' });
  assert.deepEqual(queue.drain().map((entry) => entry.sequence), ['5']);
});

void test('opening a menu from pointer-locked gameplay delivers its claim once and releases held input', () => {
  const eventTarget = createListenerTarget();
  const documentTarget = createListenerTarget();
  const windowTarget = createListenerTarget();
  const canvas = { getBoundingClientRect: () => ({ left: 0, top: 0, right: 200, bottom: 100, width: 200, height: 100 }) } as unknown as HTMLCanvasElement;
  const state = { ...documentTarget, activeElement: canvas as unknown, pointerLockElement: canvas as unknown, defaultView: windowTarget };
  const document = state as unknown as Document;
  let mode: 'gameplay' | 'interface' = 'gameplay';
  let wakeups = 0;
  const ingress = createRustyApplicationInputIngress({ binding: INITIAL, onAvailable: () => { wakeups += 1; } }, {
    canvas: () => canvas,
    eventTarget: eventTarget as unknown as HTMLElement,
    document,
    allowsGameplayInput: () => mode === 'gameplay',
    interactionMode: () => mode,
    active: () => true,
    focusGameplay: () => undefined,
    gamepads: () => [],
  });

  documentTarget.emit('keydown', { code: 'KeyW' } as KeyboardEvent);
  // The product's Escape handler: claim, then ask for the interface. Pointer
  // lock and focus go later, as the browser reports them.
  ingress.claim('menu', { kind: 'product-payload', contract: 'example.menu.v1', data: { open: true } });
  mode = 'interface';
  ingress.interactionModeChanged();
  state.pointerLockElement = null;
  documentTarget.emit('pointerlockchange', {} as Event);
  state.activeElement = null;
  windowTarget.emit('blur', {} as Event);
  // Releasing the key in the interface is no gameplay fact, only another clear.
  documentTarget.emit('keyup', { code: 'KeyW' } as KeyboardEvent);

  const drained = ingress.drain();
  assert.deepEqual(drained.map((entry) => [entry.sequence, 'fact' in entry ? entry.fact : entry.intent]), [
    ['0', { kind: 'key', code: 'key-w', edge: 'pressed' }],
    ['1', 'menu'],
    ['2', { kind: 'clear', reason: 'interaction-mode-loss' }],
    ['3', { kind: 'clear', reason: 'pointer-lock-loss' }],
    ['4', { kind: 'clear', reason: 'focus-loss' }],
    ['5', { kind: 'clear', reason: 'interaction-mode-loss' }],
  ]);
  assert.ok(wakeups > 0);
  assert.deepEqual(ingress.drain(), []);

  // A claim queued before a restart does not cross into the new generation.
  ingress.claim('menu', { kind: 'product-payload', contract: 'example.menu.v1', data: { open: false } });
  const restarted = { instanceId: '7', generation: '4', controlRevision: '12' };
  ingress.bindRuntime({ runtime: restarted, context: INITIAL.context });
  assert.deepEqual(ingress.drain(), [{
    runtime: restarted,
    sequence: '0',
    context: INITIAL.context,
    fact: { kind: 'clear', reason: 'restart' },
  }]);
  ingress.dispose();
});

void test('input ingress reserves u64 maximum for one terminal fail-closed clear until rebind', () => {
  const queue = createRustyApplicationInputQueue(4, U64_MAXIMUM);
  queue.bindRuntime(INITIAL);
  assert.equal(queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'pressed' }), true);
  assert.deepEqual(queue.drain(), [{
    runtime: INITIAL.runtime,
    sequence: '18446744073709551615',
    context: INITIAL.context,
    fact: { kind: 'clear', reason: 'ingress-overflow' },
  }]);
  assert.equal(queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'released' }), true);
  assert.deepEqual(queue.drain(), []);
  assert.equal(queue.setContext('interface.menu'), false);
  assert.equal(queue.bindRuntime({
    runtime: INITIAL.runtime,
    context: 'interface.menu',
  }), false);
  assert.deepEqual(queue.drain(), []);
  queue.bindRuntime({
    runtime: { instanceId: '8', generation: '0', controlRevision: '0' },
    context: INITIAL.context,
  });
  assert.deepEqual(queue.drain(), [{
    runtime: { instanceId: '8', generation: '0', controlRevision: '0' },
    sequence: '0',
    context: INITIAL.context,
    fact: { kind: 'clear', reason: 'restart' },
  }]);
});

void test('terminal exhaustion rewinds undispatched max-minus-one input into one gap-free clear', () => {
  const queue = createRustyApplicationInputQueue(4, U64_MAXIMUM - 1n);
  queue.bindRuntime(INITIAL);
  assert.equal(queue.enqueueFact({ kind: 'key', code: 'key-w', edge: 'pressed' }), false);
  assert.equal(queue.enqueueFact({ kind: 'wheel', x: 0, y: 1 }), true);
  assert.deepEqual(queue.drain(), [{
    runtime: INITIAL.runtime,
    sequence: '18446744073709551614',
    context: INITIAL.context,
    fact: { kind: 'clear', reason: 'ingress-overflow' },
  }]);
});

void test('input ingress rejects a runtime binding that moves backward, and an unbounded queue', () => {
  const queue = createRustyApplicationInputQueue(4);
  queue.bindRuntime(INITIAL);
  assert.throws(() => queue.bindRuntime({
    runtime: { instanceId: '7', generation: '2', controlRevision: '99' },
    context: INITIAL.context,
  }), /generation cannot move backward/u);
  assert.throws(() => queue.bindRuntime({
    runtime: { instanceId: '7', generation: '3', controlRevision: '10' },
    context: INITIAL.context,
  }), /control revision cannot move backward/u);
  assert.throws(() => queue.bindRuntime({
    runtime: { instanceId: '7', generation: '4', controlRevision: '11' },
    context: INITIAL.context,
  }), /control revision must advance with generation/u);
  assert.throws(() => createRustyApplicationInputIngress(
    { maximumQueue: 1_025 },
    {
      canvas: () => ({}) as HTMLCanvasElement,
      eventTarget: {} as HTMLElement,
      document: {} as Document,
      allowsGameplayInput: () => true,
      interactionMode: () => 'gameplay',
      active: () => true,
      focusGameplay: () => undefined,
      gamepads: () => [],
    },
  ), /maximumQueue must be a safe integer within \[1, 1024\]/u);
});

function createListenerTarget(): {
  readonly addEventListener: (type: string, listener: (event: Event) => void) => void;
  readonly removeEventListener: (type: string, listener: (event: Event) => void) => void;
  readonly emit: (type: string, event: Event) => void;
} {
  const listeners = new Map<string, (event: Event) => void>();
  return {
    addEventListener: (type, listener) => { listeners.set(type, listener); },
    removeEventListener: (type, listener) => {
      if (listeners.get(type) === listener) listeners.delete(type);
    },
    emit: (type, event) => { listeners.get(type)?.(event); },
  };
}

void test('a held controller button stays one press when a form control in the interface takes focus', () => {
  const eventTarget = createListenerTarget();
  const windowTarget = createListenerTarget();
  const canvas = { getBoundingClientRect: () => ({ left: 0, top: 0, right: 200, bottom: 100, width: 200, height: 100 }) } as unknown as HTMLCanvasElement;
  const buttons = Array.from({ length: 16 }, () => ({ value: 0, pressed: false }));
  const gamepad = { index: 0, connected: true, axes: [0.5, 0, 0, 0], buttons } as unknown as Gamepad;
  const document = {
    ...createListenerTarget(),
    activeElement: null,
    pointerLockElement: null,
    defaultView: windowTarget,
    hasFocus: () => true,
  } as unknown as Document;
  const observed: unknown[] = [];
  const ingress = createRustyApplicationInputIngress({ binding: INITIAL, selectedController: { index: 0 } }, {
    canvas: () => canvas,
    eventTarget: eventTarget as unknown as HTMLElement,
    document,
    allowsGameplayInput: () => false,
    interactionMode: () => 'interface',
    active: () => true,
    focusGameplay: () => undefined,
    gamepads: () => [gamepad],
    observeInterfaceInput: (observation) => { observed.push(observation.fact); },
  });
  const presses = (): number => observed.filter((fact) =>
    (fact as { kind: string; edge?: string }).kind === 'controller-button'
    && (fact as { edge?: string }).edge === 'pressed').length;

  buttons[13] = { value: 1, pressed: true };
  ingress.sampleController();
  assert.equal(presses(), 1);
  // The UI moved focus onto a <select>: its focusin clears for focus loss.
  ingress.clear('focus-loss');
  observed.length = 0;
  ingress.sampleController();
  ingress.sampleController();
  assert.deepEqual(observed, [], 'the still-held button and stick are no new facts');
  buttons[13] = { value: 0, pressed: false };
  ingress.sampleController();
  buttons[13] = { value: 1, pressed: true };
  ingress.sampleController();
  assert.equal(presses(), 1, JSON.stringify(observed));
  assert.deepEqual(observed.filter((fact) => (fact as { kind: string }).kind === 'controller-button'), [
    { kind: 'controller-button', button: 'button-13', edge: 'released' },
    { kind: 'controller-button', button: 'button-13', edge: 'pressed' },
  ]);
  ingress.dispose();
});

void test('a held controller button stays one press when the binding changes as a panel opens', () => {
  const windowTarget = createListenerTarget();
  const canvas = { getBoundingClientRect: () => ({ left: 0, top: 0, right: 200, bottom: 100, width: 200, height: 100 }) } as unknown as HTMLCanvasElement;
  const buttons = Array.from({ length: 16 }, () => ({ value: 0, pressed: false }));
  const gamepad = { index: 0, connected: true, axes: [0.5, 0, 0, 0], buttons } as unknown as Gamepad;
  const document = {
    ...createListenerTarget(),
    activeElement: null,
    pointerLockElement: null,
    defaultView: windowTarget,
    hasFocus: () => true,
  } as unknown as Document;
  const observed: unknown[] = [];
  const ingress = createRustyApplicationInputIngress({ binding: INITIAL, selectedController: { index: 0 } }, {
    canvas: () => canvas,
    eventTarget: createListenerTarget() as unknown as HTMLElement,
    document,
    allowsGameplayInput: () => false,
    interactionMode: () => 'interface',
    active: () => true,
    focusGameplay: () => undefined,
    gamepads: () => [gamepad],
    observeInterfaceInput: (observation) => { observed.push(observation.fact); },
  });

  // The press that opened the panel was gameplay's; the interface takes the
  // pad with it still held, then the window's pointer lock ends and the
  // runtime publishes a new binding.
  buttons[1] = { value: 1, pressed: true };
  ingress.interactionModeChanged();
  ingress.bindRuntime({ ...INITIAL, runtime: { ...INITIAL.runtime, controlRevision: '12' } });
  ingress.setContext('interface.default');
  ingress.sampleController();
  ingress.sampleController();
  assert.deepEqual(observed, [], 'the still-held button and stick are no new facts');
  buttons[1] = { value: 0, pressed: false };
  ingress.sampleController();
  buttons[1] = { value: 1, pressed: true };
  ingress.sampleController();
  assert.deepEqual(observed.filter((fact) => (fact as { kind: string }).kind === 'controller-button'), [
    { kind: 'controller-button', button: 'button-1', edge: 'released' },
    { kind: 'controller-button', button: 'button-1', edge: 'pressed' },
  ]);
  ingress.dispose();
});

test('the Menu button in play is told to the UI and still reaches the product', () => {
  const windowTarget = createListenerTarget() as unknown as Window;
  const buttons = Array.from({ length: 16 }, () => ({ value: 0, pressed: false }));
  const gamepad = { index: 0, connected: true, axes: [0, 0, 0, 0], buttons } as unknown as Gamepad;
  const document = {
    ...createListenerTarget(),
    activeElement: null,
    pointerLockElement: null,
    defaultView: windowTarget,
    hasFocus: () => true,
  } as unknown as Document;
  let mode: 'gameplay' | 'interface' = 'gameplay';
  let menu = 0;
  const ingress = createRustyApplicationInputIngress({ binding: INITIAL, selectedController: { index: 0 } }, {
    canvas: () => null as unknown as HTMLCanvasElement,
    eventTarget: createListenerTarget() as unknown as HTMLElement,
    document,
    allowsGameplayInput: () => mode === 'gameplay',
    interactionMode: () => mode,
    active: () => true,
    focusGameplay: () => undefined,
    gamepads: () => [gamepad],
    observeMenuButton: () => {
      menu += 1;
      mode = 'interface';
      ingress.interactionModeChanged();
    },
  });
  buttons[9] = { value: 1, pressed: true };
  buttons[10] = { value: 1, pressed: true };
  ingress.sampleController();
  assert.equal(menu, 1);
  // Held on, it does not open the menu again, nor in the menu.
  ingress.sampleController();
  mode = 'gameplay';
  ingress.interactionModeChanged();
  ingress.sampleController();
  assert.equal(menu, 1);
  ingress.dispose();
});

test('the Menu button is told to the UI while an element of the page has the focus in play', () => {
  const buttons = Array.from({ length: 16 }, () => ({ value: 0, pressed: false }));
  const gamepad = { index: 0, connected: true, axes: [0, 0, 0, 0], buttons } as unknown as Gamepad;
  const canvas = {} as HTMLCanvasElement;
  let focused = true;
  const document = {
    ...createListenerTarget(),
    activeElement: {},
    pointerLockElement: null,
    defaultView: createListenerTarget() as unknown as Window,
    hasFocus: () => focused,
  } as unknown as Document & { activeElement: unknown };
  let menu = 0;
  const ingress = createRustyApplicationInputIngress({ binding: INITIAL, selectedController: { index: 0 } }, {
    canvas: () => canvas,
    eventTarget: createListenerTarget() as unknown as HTMLElement,
    document,
    allowsGameplayInput: () => true,
    interactionMode: () => 'gameplay',
    active: () => true,
    focusGameplay: () => undefined,
    gamepads: () => [gamepad],
    observeMenuButton: () => { menu += 1; },
  });
  const press = (pressed: boolean): void => {
    buttons[9] = { value: pressed ? 1 : 0, pressed };
    ingress.sampleController();
    ingress.sampleController();
  };
  press(true);
  assert.equal(menu, 1);
  press(false);
  press(true);
  assert.equal(menu, 2);
  press(false);
  focused = false;
  press(true);
  assert.equal(menu, 2, 'the window is not in front');
  ingress.dispose();
});
