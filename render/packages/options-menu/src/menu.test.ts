// The mounted menu in a real browser against an Engine that is played by the
// page: it answers a change with the catalogue that change makes.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';

import { chromium, type Browser, type Page } from '@playwright/test';

const dist = fileURLToPath(new URL('.', import.meta.url));
const navigation = fileURLToPath(new URL('../../screen-navigation/dist/', import.meta.url));

const PAGE = `<!doctype html><html><head>
<script type="importmap">{"imports":{"@rusty-engine/screen-navigation":"/navigation/index.js"}}</script>
<style>body { margin: 0 } #game { position: absolute; inset: 0 }</style></head><body><div id="game"></div>
<script type="module">
import { addOptionsMenu, mountOptionsMenu } from '/index.js';
const about = (id, label, tab, group, value) => ({ id, label, description: 'About ' + label + '.', tab, group, value, gameDefault: value, chosen: false });
const range = (id, label, tab, group, value, min, max, step, unit) => ({ ...about(id, label, tab, group, value), kind: 'range', min, max, step, unit });
const picture = { requested: 'sharp', refused: null, pending: null, cost: 'It costs a little.' };
const key = (control, label) => ({ control, label });
const action = (id, label, group, keys, button, more = {}) => {
  const slots = { keys: [keys[0] ?? null, keys[1] ?? null], button };
  return { id, label, group, sets: [], now: slots, gameDefault: slots, chosen: false, missing: false, fixed: null, switched: null, ...more };
};
window.engine = {
  stored: true,
  presets: [{ id: 'low', label: 'Low' }, { id: 'high', label: 'High' }],
  options: [
    { ...about('shadows', 'Shadows', 'video', 'Quality', 'sharp'), ...picture, kind: 'choice',
      choices: [['off', 'Off'], ['sharp', 'Sharp'], ['soft', 'Soft']].map(([value, label]) => ({ value, label })) },
    { ...about('rays', 'Traced light', 'video', 'Lighting', false), ...picture, requested: true, kind: 'toggle', refused: 'This device traces no rays.' },
    range('interfaceSize', 'Interface size', 'video', 'Interface', 100, 70, 160, 5, '%'),
    range('textSize', 'Text size', 'video', 'Interface', 100, 100, 200, 10, '%'),
    { ...about('strongerContrast', 'Stronger contrast', 'video', 'Interface', false), kind: 'toggle' },
    range('musicVolume', 'Music', 'sound', '', 100, 0, 100, 5, '%'),
    { ...about('subtitles', 'Subtitles', 'game', '', true), kind: 'toggle' },
    range('viewDistance', 'View distance', 'video', 'World', 1536, 768, 2000, 128, 'm'),
  ],
  actions: [
    action('forward', 'Walk forward', 'Walking', [key('key-w', 'W'), key('arrow-up', 'Up')], null),
    action('use', 'Use', 'Walking', [key('key-e', 'E')], key('button-2', 'X')),
    action('kick', 'Kick', 'Fighting', [key('key-g', 'G')], key('button-3', 'Y'), { switched: false }),
    action('look', 'Look round', 'Walking', [key('mouse-primary', 'Left mouse')], null, { fixed: 'The mouse looks.' }),
  ],
};
window.sent = [];
const answer = (change) => {
  let clash = null;
  if (change?.choose) for (const option of engine.options) if (option.id === change.choose.id) Object.assign(option, { value: change.choose.value, chosen: true }, option.requested === undefined ? {} : { requested: change.choose.value });
  if (change && 'forget' in change) for (const option of engine.options) if (change.forget === null || [change.forget].flat().includes(option.id)) Object.assign(option, { value: option.gameDefault, chosen: false });
  if (change?.bind) {
    const { action: id, slot, control, clash: how } = change.bind;
    const holder = engine.actions.find((other) => other.id !== id && [...other.now.keys, other.now.button].some((held) => held?.control === control));
    const label = control.replace('key-', '').toUpperCase();
    if (holder && !how) clash = { action: id, slot, control, label, holders: [{ id: holder.id, label: holder.label }], swap: window.noSwap ? null : engine.actions.find((other) => other.id === id).now.keys[slot]?.label ?? null };
    else {
      const own = engine.actions.find((other) => other.id === id);
      if (holder) { holder.now = { ...holder.now, keys: holder.now.keys.map((held) => held?.control === control ? null : held) }; holder.missing = true; }
      own.now = control.startsWith('button-') ? { ...own.now, button: key(control, label) } : { ...own.now, keys: own.now.keys.map((held, at) => at === slot ? key(control, label) : held) };
      own.chosen = true;
    }
  }
  if (change?.unbind) for (const own of engine.actions) if (own.id === change.unbind.action) own.now = { button: own.now.button?.control === change.unbind.control ? null : own.now.button, keys: own.now.keys.map((held) => held?.control === change.unbind.control ? null : held) };
  if (change?.forgetKeys) {
    const back = [change.forgetKeys].flat();
    if (window.together && back.length < window.together.length) clash = { reset: window.together, label: 'G', holders: engine.actions.filter(({ id }) => window.together.includes(id) && !back.includes(id)) };
    else for (const own of engine.actions) if (back.includes(own.id)) Object.assign(own, { now: own.gameDefault, chosen: false, missing: false });
  }
  return { ...structuredClone(engine), clash };
};
const transport = async (change) => {
  if (change) sent.push(change);
  await window.slowly?.();
  if (change?.choose?.value === 'soft') throw new Error('Not on this device.');
  return answer(change);
};
const observers = new Set();
const menuButton = new Set();
let mode = 'gameplay', scale = 1;
window.state = window.stands ? 'paused' : 'running';
let forMenu = window.stands === 'menu';
let attached = !window.stands;
const states = new Set();
window.attach = () => { attached = true; for (const listener of states) listener(state); };
const context = {
  ui: { active: () => true, interactionMode: () => mode, setInteractionMode: (next) => { mode = next; }, focusGameplay() {}, cursorMode: () => 'pointer-lock',
    scale: () => scale, setScale: (next) => { scale = next; document.documentElement.style.fontSize = 16 * next + 'px'; } },
  lifecycle: { state: () => attached ? state : null, subscribe: (listener) => { states.add(listener); return () => states.delete(listener); }, pausedForMenu: () => state === 'paused' && forMenu, pauseForMenu: async () => { await window.answered; state = 'paused'; forMenu = true; return {}; }, resume: async () => { await window.answered; state = 'running'; return {}; } },
  input: { subscribe: (observer) => { observers.add(observer); return () => observers.delete(observer); }, onMenuButton: (listener) => { menuButton.add(listener); return () => menuButton.delete(listener); } },
};
window.toolPauses = () => { state = 'paused'; forMenu = false; };
window.press = (button) => {
  if (mode === 'gameplay') { if (button === 'button-9') for (const listener of [...menuButton]) listener(); return; }
  for (const edge of ['pressed', 'released']) for (const observer of [...observers]) observer({ context: 'interface', fact: { kind: 'controller-button', button, edge } });
};
window.mode = () => mode;
window.scale = () => scale;
window.menu = addOptionsMenu(document.getElementById('game'), { context, transport, ...(window.more?.() ?? {}) });
window.own = (more) => mountOptionsMenu(document.getElementById('game'), { context, transport, ...more });
window.ready = true;
</script></body></html>`;

let server: Server;
let origin: string;
let browser: Browser;

before(async () => {
  server = createServer(async (request, response) => {
    if (request.url === '/') return void response.setHeader('content-type', 'text/html').end(PAGE);
    response.setHeader('content-type', 'text/javascript');
    const from = request.url!.startsWith('/navigation/') ? navigation : dist;
    response.end(await readFile(`${from}${request.url!.replace(/^\/(navigation\/)?/u, '')}`));
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}/`;
  browser = await chromium.launch();
});
after(async () => {
  await browser.close();
  server.close();
});

async function onPage(run: (page: Page) => Promise<void>, size = { width: 1280, height: 720 }): Promise<void> {
  const page = await browser.newPage({ viewport: size });
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  try {
    await page.goto(origin);
    await page.waitForFunction('window.ready');
    await run(page);
    assert.deepEqual(errors, []);
  } finally {
    await page.close();
  }
}
const sent = (page: Page): Promise<unknown> => page.evaluate('sent.splice(0)');
const at = (page: Page): Promise<unknown> => page.evaluate('document.activeElement?.dataset.rustyKey');
const row = (id: string): string => `.rusty-options__row:has([data-rusty-key^="option-${id}"])`;
async function open(page: Page, tab: string): Promise<void> {
  await page.evaluate(`menu.open()`);
  await page.waitForSelector('[role=tab]');
  await page.evaluate(`menu.open('${tab}')`);
}

test('it opens and closes with the menu key and button, and the game stands meanwhile', () => onPage(async (page) => {
  await page.keyboard.press('Escape');
  await page.waitForSelector('[role=tab]');
  assert.deepEqual(await page.evaluate('[state, mode(), menu.isOpen()]'), ['paused', 'interface', true]);
  assert.deepEqual(await page.locator('[role=tab]').allTextContents(), ['Game', 'Video', 'Sound', 'Controls']);
  assert.equal(await at(page), 'option-subtitles');
  await page.keyboard.press('Escape');
  assert.deepEqual(await page.evaluate('[state, mode(), menu.isOpen()]'), ['running', 'gameplay', false]);
  await page.evaluate(`press('button-9')`);
  assert.equal(await page.evaluate('menu.isOpen()'), true);
  await page.evaluate(`press('button-9')`);
  assert.equal(await page.evaluate('menu.isOpen()'), false);
  assert.deepEqual(await sent(page), []);
}));

test('a menu opened again before the game went on still has the game stand', () => onPage(async (page) => {
  await page.evaluate('menu.open()');
  await page.waitForFunction(`state === 'paused'`);
  await page.evaluate('window.answered = new Promise((resolve) => { window.answerNow = resolve; }), menu.close(), menu.open(), answerNow()');
  await page.waitForTimeout(100);
  assert.deepEqual(await page.evaluate('[state, menu.isOpen()]'), ['paused', true]);
}));

test('the menu leaves a pause that a tool made alone, also in a page that starts over it', () => onPage(async (page) => {
  await page.addInitScript('window.stands = true');
  await page.reload();
  await page.waitForFunction('window.ready');
  await page.evaluate('attach()');
  const closed = async (): Promise<void> => {
    await page.waitForSelector('[role=tab]');
    await page.keyboard.press('Escape');
    await page.waitForTimeout(100);
    assert.deepEqual(await page.evaluate('[state, menu.isOpen()]'), ['paused', false]);
  };
  await page.keyboard.press('Escape');
  await closed();
  // The tool lets the game go on under the open menu, and has it stand again.
  await page.evaluate(`window.state = 'running', menu.open()`);
  await page.waitForFunction(`state === 'paused'`);
  await page.evaluate('toolPauses()');
  await closed();
}));

test('a page that finds the game paused for its menu opens the menu, and only then', () => onPage(async (page) => {
  const again = async (stands: string): Promise<void> => {
    await page.addInitScript(`window.stands = ${stands}`);
    await page.reload();
    await page.waitForFunction('window.ready');
  };
  // Nothing is left in this page of the one that had the menu open.
  await again(`'menu'`);
  assert.equal(await page.evaluate('menu.isOpen()'), false, 'the page does not know yet whether the game stands');
  await page.evaluate('attach()');
  await page.waitForSelector('[role=tab]');
  await page.keyboard.press('Escape');
  await page.waitForFunction(`state === 'running'`);
  assert.equal(await page.evaluate('menu.isOpen()'), false);
  // A tool has the game stand.
  await again('true');
  await page.evaluate('attach()');
  assert.equal(await page.evaluate('menu.isOpen()'), false);
}));

test('a game played with keys alone has no column for a controller', () => onPage(async (page) => {
  const column = () => page.locator('[data-rusty-key="action-kick-2"]').isVisible();
  await open(page, 'controls');
  assert.equal(await column(), true);
  await page.evaluate('menu.close(), engine.actions.forEach((one) => { one.gameDefault = { ...one.gameDefault, button: null }; })');
  await open(page, 'controls');
  await page.waitForSelector('.rusty-options--keys-only');
  assert.equal(await column(), false);
  assert.equal(await page.locator('[data-rusty-key="action-kick-1"]').isVisible(), true);
}));

test('the headings of the keys stand over their columns, at every size', () => onPage(async (page) => {
  // How far the middle of a heading's words is from the middle of each slot below it, at most.
  const off = () => page.evaluate(`(() => {
    const middle = (box) => box.left + box.width / 2;
    const words = [...document.querySelectorAll('.rusty-options__columns span')].filter((one) => one.textContent && one.offsetParent);
    return Math.max(...words.flatMap((one, place) => {
      const range = document.createRange();
      range.selectNodeContents(one);
      return [...document.querySelectorAll('[data-rusty-key^="action-"][data-rusty-key$="-' + place + '"]')]
        .map((slot) => Math.abs(middle(range.getBoundingClientRect()) - middle(slot.getBoundingClientRect())));
    }));
  })()`) as Promise<number>;
  await open(page, 'video');
  for (const [width, height, text] of [[1920, 1080, 'Home'], [1920, 1080, 'End'], [1280, 720, 'End'], [700, 500, 'Home'], [700, 500, 'End']] as const) {
    await page.setViewportSize({ width, height });
    await page.evaluate(`menu.open('video')`);
    await press(page, 'textSize', text);
    await page.waitForFunction(`Math.round(100 * (document.documentElement.style.getPropertyValue('--rusty-text-scale') || 1)) ===
      Number(document.querySelector('[data-rusty-key="option-textSize"]').getAttribute('aria-value${text === 'Home' ? 'min' : 'max'}'))`);
    await page.evaluate(`menu.open('controls')`);
    assert.ok(await off() < 1.5, `${width}x${height}, text ${text}: ${await off()}`);
  }
}));

test('a slider follows the hand to both ends, steps by key and takes a typed number', () => onPage(async (page) => {
  await open(page, 'video');
  const slider = page.locator('[data-rusty-key="option-viewDistance"]');
  const box = (await slider.locator('.rusty-options__track').boundingBox())!;
  const y = box.y + box.height / 2;
  await page.mouse.move(box.x + 5, y);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width + 80, y + 40, { steps: 4 });
  assert.equal(await slider.getAttribute('aria-valuenow'), '2000', 'the greatest value, though no step meets it');
  await page.mouse.move(box.x - 60, y, { steps: 4 });
  await page.mouse.up();
  assert.equal(await slider.getAttribute('aria-valuenow'), '768');
  await page.keyboard.press('ArrowRight');
  assert.equal(await slider.getAttribute('aria-valuenow'), '896');
  await page.evaluate(`press('button-14')`);
  assert.equal(await slider.getAttribute('aria-valuenow'), '768');
  await page.keyboard.type('1500');
  await page.keyboard.press('Enter');
  assert.equal(await slider.getAttribute('aria-valuenow'), '1536', 'the nearest step');
  await page.keyboard.type('99');
  await page.keyboard.press('Escape');
  assert.equal(await slider.getAttribute('aria-valuenow'), '1536');
  assert.equal(await page.evaluate('menu.isOpen()'), true, 'Escape left the number only');
  assert.equal(await at(page), 'option-viewDistance');
  await page.waitForFunction(`engine.options.find((option) => option.id === 'viewDistance').value === 1536`);
  const values = (await sent(page)) as { choose: { value: number } }[];
  assert.ok(values.every((change) => change.choose.value >= 768 && change.choose.value <= 2000));
}));

test('going over a list chooses nothing, and a refusal leaves what held', () => onPage(async (page) => {
  await open(page, 'video');
  const list = page.locator('[data-rusty-key="option-shadows"]');
  await list.click();
  await page.waitForSelector('[role=option]');
  assert.equal(await page.evaluate('document.activeElement.textContent'), 'Sharp');
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('Escape');
  assert.deepEqual(await sent(page), []);
  assert.equal(await at(page), 'option-shadows');
  await page.keyboard.press('Enter');
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('Enter');
  assert.deepEqual(await sent(page), [{ choose: { id: 'shadows', value: 'off' } }]);
  await page.waitForFunction(`document.activeElement.textContent === 'Off'`);
  await page.keyboard.press('Enter');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  await page.waitForFunction(`document.querySelector('.rusty-options__status').textContent === 'Not on this device.'`);
  assert.equal(await list.textContent(), 'Off');
}));

test('what the device cannot do is there with its reason, and cannot be pressed', () => onPage(async (page) => {
  await open(page, 'video');
  assert.match((await page.locator(row('rays')).textContent())!, /This device traces no rays\./u);
  await page.focus('[data-rusty-key="option-rays"]');
  await page.keyboard.press('Enter');
  assert.deepEqual(await sent(page), []);
  assert.match((await page.locator('.rusty-options__about').textContent())!, /Traced light.*traces no rays/u);
}));

test('one line is lit, and its words are beside the list', () => onPage(async (page) => {
  await open(page, 'video');
  await page.hover(row('viewDistance'));
  await page.hover(row('shadows'));
  assert.equal(await page.locator('[data-lit]').count(), 1);
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  assert.equal(await page.locator('[data-lit]').count(), 1);
  const lit = await page.locator('[data-lit] .rusty-options__label').textContent();
  assert.equal(await page.locator('.rusty-options__about h3').textContent(), lit);
}));

test('Tab goes past a part that only scrolls, both ways', () => onPage(async (page) => {
  await open(page, 'video');
  // The words beside the list no longer fit, and a browser's Tab stops at such a part.
  await page.addStyleTag({ content: '.rusty-options__about { flex: none; height: 1rem !important; max-height: 1rem; padding: 0 !important }' });
  await page.evaluate(`window.stops = []; document.addEventListener('focusin', (event) => stops.push(event.target.className))`);
  await page.locator('.rusty-options__foot button:visible').first().focus();
  for (const [key, there] of [['Shift+Tab', 'page'], ['Tab', 'foot'], ['Shift+Tab', 'page']]) {
    await page.keyboard.press(key!);
    await page.waitForFunction(`document.activeElement.closest('.rusty-options__${there}') && document.activeElement.matches('button, [role=slider]')`);
  }
  assert.ok((await page.evaluate('stops') as string[]).includes('rusty-options__about'), 'the browser did stop there');
}));

test('a key is chosen by pressing it, and one in use is asked about', () => onPage(async (page) => {
  await open(page, 'controls');
  const slot = (id: string, place: number) => page.locator(`[data-rusty-key="action-${id}-${place}"]`);
  await slot('kick', 0).click();
  assert.equal(await slot('kick', 0).textContent(), 'Press a key');
  await page.keyboard.press('Escape');
  assert.equal(await slot('kick', 0).textContent(), 'G');
  assert.equal(await page.evaluate('menu.isOpen()'), true, 'Escape ended the choosing only');
  await page.keyboard.press('Enter');
  await page.keyboard.press('KeyR');
  await page.waitForFunction(`engine.actions[2].now.keys[0].control === 'key-r'`);
  assert.deepEqual(await sent(page), [{ bind: { action: 'kick', slot: 0, control: 'key-r' } }]);

  await page.keyboard.press('Enter');
  await page.keyboard.press('KeyE');
  await page.waitForSelector('[role=alertdialog]');
  assert.match((await page.locator('[role=alertdialog]').textContent())!, /E is already used for Use/u);
  assert.deepEqual(await page.locator('[role=alertdialog] button').allTextContents(), ['Swap: Use gets R', 'Use it for Kick only', 'Leave it']);
  await page.keyboard.press('ArrowDown');
  await page.locator('text=Use it for Kick only').click();
  await page.waitForFunction(`engine.actions[1].missing`);
  await page.waitForFunction(`document.querySelector('[data-rusty-key="action-use-0"]').textContent === 'No key'`);
  assert.equal(await at(page), 'action-kick-0');

  // The mouse, the wheel and the controller.
  await sent(page);
  await slot('forward', 1).click();
  await slot('use', 1).click({ button: 'right' });
  await slot('forward', 1).click();
  await page.mouse.wheel(0, 100);
  await slot('forward', 2).focus();
  await page.evaluate(`press('button-0'); press('button-1')`);
  await page.waitForFunction('sent.length === 3');
  assert.deepEqual(await sent(page), [
    { bind: { action: 'forward', slot: 1, control: 'mouse-secondary' } },
    { bind: { action: 'forward', slot: 1, control: 'wheel-down' } },
    { bind: { action: 'forward', slot: 0, control: 'button-1' } },
  ]);
  await page.keyboard.press('Delete');
  assert.deepEqual(await sent(page), [{ unbind: { action: 'forward', control: 'button-1' } }]);
  await slot('look', 0).focus();
  await page.keyboard.press('Enter');
  assert.equal(await slot('look', 0).textContent(), 'Left mouse');
}));

test('a tab goes back to what the game starts with, after a question', () => onPage(async (page) => {
  await open(page, 'sound');
  await page.focus('[data-rusty-key="option-musicVolume"]');
  await page.keyboard.press('ArrowLeft');
  await page.waitForSelector('.rusty-options__reset-tab:not([hidden])');
  await sent(page);
  await page.click('.rusty-options__reset-tab');
  await page.keyboard.press('Enter');
  await page.waitForFunction('sent.length === 1');
  assert.deepEqual(await sent(page), [{ forget: ['musicVolume'] }]);
}));

test('only the keys of the tab go back, and those that others have by now are asked about', () => onPage(async (page) => {
  await page.evaluate(`menu.dispose(), engine.actions.forEach((one) => { one.chosen = one.fixed === null; }),
    window.mine = own({ place: { kick: 'game' }, labels: { use: 'Take' } })`);
  await page.waitForSelector('[role=tab]');
  await page.evaluate(`mine.show('game'), window.together = ['kick', 'use']`);
  await page.click('.rusty-options__reset-tab');
  await page.keyboard.press('Enter');
  await page.waitForSelector('text=G is already used for Take.');
  assert.deepEqual(await sent(page), [{ forgetKeys: ['kick'] }]);
  assert.deepEqual(await page.locator('[role=alertdialog] button').allTextContents(), ['Put Take back too', 'Leave it']);
  await page.keyboard.press('Enter');
  await page.waitForFunction('sent.length === 1');
  assert.deepEqual(await sent(page), [{ forgetKeys: ['kick', 'use'] }]);
  await page.waitForFunction('!engine.actions[2].chosen');
  assert.deepEqual(await page.evaluate('engine.actions.map((one) => one.chosen)'), [true, false, false, false]);
}));

test('a key chosen with the mouse in hand marks the answer that Enter gives', () => onPage(async (page) => {
  await open(page, 'controls');
  await page.click('[data-rusty-key="action-kick-0"]');
  await page.keyboard.press('KeyE');
  await page.waitForSelector('[role=alertdialog]');
  assert.equal(await page.evaluate('getComputedStyle(document.activeElement).outlineStyle'), 'solid');
}));

test('a swap is not offered where the other cannot have the key', () => onPage(async (page) => {
  await open(page, 'controls');
  await page.evaluate('window.noSwap = true');
  await page.click('[data-rusty-key="action-kick-0"]');
  await page.keyboard.press('KeyE');
  await page.waitForSelector('[role=alertdialog]');
  assert.deepEqual(await page.locator('[role=alertdialog] button').allTextContents(), ['Use it for Kick only', 'Leave it']);
}));

test('presses faster than the answers all count', () => onPage(async (page) => {
  await open(page, 'video');
  await page.evaluate('window.slowly = () => new Promise((resolve) => { window.answerOne = resolve; })');
  const slider = page.locator('[data-rusty-key="option-textSize"]');
  await slider.focus();
  for (let count = 0; count < 2; count += 1) await page.keyboard.press('ArrowRight');
  // The answer to the first comes while the second waits, and the third counts from the second.
  await page.waitForFunction('sent.length === 1 && window.answerOne');
  await page.evaluate('answerOne()');
  await page.waitForFunction(`document.documentElement.style.getPropertyValue('--rusty-text-scale') === '1.1'`);
  assert.equal(await slider.getAttribute('aria-valuenow'), '120');
  await page.keyboard.press('ArrowRight');
  await page.evaluate('window.slowly = null, answerOne()');
  await page.waitForFunction(`document.documentElement.style.getPropertyValue('--rusty-text-scale') === '1.3'`);
  assert.equal(await slider.getAttribute('aria-valuenow'), '130');
}, { width: 1920, height: 1080 }));

test('the interface has the size the player chose, as far as the window has room', () => onPage(async (page) => {
  await open(page, 'video');
  const slider = page.locator('[data-rusty-key="option-interfaceSize"]');
  assert.equal(await slider.getAttribute('aria-valuemax'), '130', 'no more than fits');
  await slider.focus();
  await page.keyboard.press('End');
  await page.waitForFunction('scale() === 1.3');
  for (const button of await page.locator('.rusty-options__foot button:visible, [role=tab]').all()) {
    const box = (await button.boundingBox())!;
    assert.ok(box.x >= 0 && box.y >= 0 && box.x + box.width <= 860 && box.y + box.height <= 510, JSON.stringify(box));
  }
  await page.setViewportSize({ width: 700, height: 500 });
  await page.waitForFunction('scale() < 1.1');
}, { width: 860, height: 510 }));

const fits = async (page: Page, width: number, height: number): Promise<void> => {
  for (const button of await page.locator('.rusty-options__foot button:visible, [role=tab]').all()) {
    const box = (await button.boundingBox())!;
    assert.ok(box.x >= 0 && box.y >= 0 && box.x + box.width <= width && box.y + box.height <= height, JSON.stringify(box));
  }
  // Nothing on the page is cut off at its side.
  assert.equal(await page.evaluate(`(() => { const page = document.querySelector('.rusty-options__page'); return page.scrollWidth - page.clientWidth; })()`), 0);
};
const textPx = (page: Page, selector: string): Promise<number> => page.evaluate(`Number.parseFloat(getComputedStyle(document.querySelector('${selector}')).fontSize)`);
const press = async (page: Page, id: string, key: string): Promise<void> => {
  await page.locator(`[data-rusty-key="option-${id}"]`).focus();
  await page.keyboard.press(key);
};

test('the text has the size the player chose, in the menu and for the game, and the boxes stay', () => onPage(async (page) => {
  await open(page, 'video');
  await page.addStyleTag({ content: ':root { --rusty-options-heading-font: 700 2rem serif; --rusty-options-font: 1.25rem serif }' });
  await press(page, 'textSize', 'End');
  await page.waitForFunction(`document.documentElement.style.getPropertyValue('--rusty-text-scale') === '2'`);
  assert.equal(await page.evaluate('scale()'), 1);
  assert.equal(await textPx(page, '.rusty-options__label'), 40);
  assert.equal(await textPx(page, '.rusty-options__title-text'), 64);
  await fits(page, 1920, 1080);
  // The interface comes first, and the text has what room it leaves.
  await press(page, 'interfaceSize', 'End');
  await page.waitForFunction(`scale() === 1.6 && document.documentElement.style.getPropertyValue('--rusty-text-scale') === '1.7'`);
  const text = page.locator('[data-rusty-key="option-textSize"]');
  assert.deepEqual([await text.getAttribute('aria-valuenow'), await text.getAttribute('aria-valuemax')], ['170', '170']);
  await fits(page, 1920, 1080);
  await page.evaluate(`menu.open('controls')`);
  await fits(page, 1920, 1080);
}, { width: 1920, height: 1080 }));

test('a size without its room is kept, and is there again with the room', () => onPage(async (page) => {
  await open(page, 'video');
  const scaled = (to: string): Promise<unknown> => page.waitForFunction(`document.documentElement.style.getPropertyValue('--rusty-text-scale') === '${to}'`);
  const text = page.locator('[data-rusty-key="option-textSize"]');
  await press(page, 'textSize', 'End');
  await scaled('2');
  await press(page, 'interfaceSize', 'End');
  await scaled('1.7');
  // Neither a key nor a click at the end chooses the less that fits.
  await sent(page);
  await press(page, 'textSize', 'ArrowRight');
  await press(page, 'textSize', 'End');
  await text.scrollIntoViewIfNeeded();
  const box = (await text.boundingBox())!;
  await page.mouse.click(box.x + box.width - 1, box.y + box.height / 2);
  assert.deepEqual(await sent(page), []);
  await press(page, 'interfaceSize', 'Home');
  await scaled('2');
  assert.equal(await text.getAttribute('aria-valuenow'), '200');
  // A window made smaller and larger again moves the slider's end with it.
  await page.setViewportSize({ width: 800, height: 450 });
  await scaled('1.6');
  assert.deepEqual([await text.getAttribute('aria-valuenow'), await text.getAttribute('aria-valuemax')], ['160', '160']);
  await page.setViewportSize({ width: 1920, height: 1080 });
  await scaled('2');
  assert.deepEqual([await text.getAttribute('aria-valuenow'), await text.getAttribute('aria-valuemax')], ['200', '200']);
  assert.deepEqual(await sent(page), [{ choose: { id: 'interfaceSize', value: 70 } }]);
  // Less is a choice again, from what is shown.
  await page.setViewportSize({ width: 800, height: 450 });
  await scaled('1.6');
  await press(page, 'textSize', 'ArrowLeft');
  await scaled('1.5');
}, { width: 1920, height: 1080 }));

test('stronger contrast has the menu in colours of its own and tells the page, until it is off again', () => onPage(async (page) => {
  await open(page, 'video');
  await page.addStyleTag({ content: ':root { --rusty-options-text: #777; --rusty-options-background: #555 }' });
  const colours = (): Promise<unknown> => page.evaluate(`(({ color, backgroundColor }) => [color, backgroundColor])(getComputedStyle(document.querySelector('.rusty-options')))`);
  assert.deepEqual(await colours(), ['rgb(119, 119, 119)', 'rgb(85, 85, 85)']);
  await press(page, 'strongerContrast', 'Enter');
  await page.waitForFunction(`document.documentElement.dataset.rustyContrast === 'stronger'`);
  assert.deepEqual(await colours(), ['rgb(255, 255, 255)', 'rgb(0, 0, 0)']);
  await page.keyboard.press('Enter');
  await page.waitForFunction(`document.documentElement.dataset.rustyContrast === undefined`);
  assert.deepEqual(await colours(), ['rgb(119, 119, 119)', 'rgb(85, 85, 85)']);
}));

test('a game leaves things out, names them its own way, puts them elsewhere and has tabs of its own', () => onPage(async (page) => {
  await page.evaluate(`window.mods = [];
    window.mine = own({
      tabs: ['sound', { id: 'mods', label: 'Mods', mount(host) { host.innerHTML = '<button data-rusty-key="mod">A mod</button>'; mods.push('in'); return () => mods.push('out'); } }, 'video', 'nothing', { id: 'later', label: 'Later', when: () => false, mount() {} }],
      hide: ['shadows', 'Lighting'], labels: { musicVolume: 'Songs', World: 'The land' },
      place: { subtitles: 'sound' }, order: ['viewDistance', 'World'],
      buttons: [{ label: 'Save', press: () => mods.push('saved') }],
    })`);
  await page.waitForSelector('[role=tab]');
  assert.deepEqual(await page.locator('[role=tab]').allTextContents(), ['Sound', 'Mods', 'Video']);
  assert.deepEqual(await page.locator('.rusty-options__label').allTextContents(), ['Songs', 'Subtitles']);
  await page.keyboard.press(']');
  assert.equal(await at(page), 'mod');
  await page.keyboard.press(']');
  assert.deepEqual(await page.locator('.rusty-options__group > h3').allTextContents(), ['The land', 'Interface']);
  await page.click('text=Save');
  assert.deepEqual(await page.evaluate('mods'), ['in', 'out', 'saved']);
}));

test('a game without sounds, keys or a picture has none of their tabs', () => onPage(async (page) => {
  await page.evaluate(`engine.options = engine.options.filter(({ id }) => id === 'subtitles'); engine.actions = []; engine.presets = null; menu.open()`);
  await page.waitForFunction(`document.querySelectorAll('[role=tab]').length === 1`);
  assert.deepEqual(await page.locator('[role=tab]').allTextContents(), ['Game']);
}));
