// Moving round real screens in a real browser, with keys and with the
// controller facts the application host hands the page.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';

import { chromium, type Browser, type Page } from '@playwright/test';

const dist = fileURLToPath(new URL('.', import.meta.url));

const PAGE = `<!doctype html><html><head><style>
  body { margin: 0; font: 16px sans-serif } button { width: 100px; height: 30px; margin: 2px }
</style></head><body><script type="module">
import { mountScreenNavigation } from '/index.js';
const observers = new Set();
let mode = 'gameplay';
window.log = [];
window.controller = (fact) => { if (mode === 'interface') for (const observer of [...observers]) observer({ context: 'interface', fact }); };
window.press = (button) => {
  controller({ kind: 'controller-button', button, edge: 'pressed' });
  controller({ kind: 'controller-button', button, edge: 'released' });
};
window.stick = (axis, value) => controller({ kind: 'controller-axis', axis, value });
window.mode = () => mode;
window.navigation = mountScreenNavigation({
  ui: { active: () => true, interactionMode: () => mode, setInteractionMode: (next) => { mode = next; }, focusGameplay: () => log.push('play') },
  input: { subscribe: (observer) => { observers.add(observer); return () => observers.delete(observer); } },
}, { switchesMode: true, onEscape: () => log.push('escape') });
window.screen = (html, more = {}) => {
  const root = document.createElement('div');
  root.innerHTML = html;
  document.body.append(root);
  for (const button of root.querySelectorAll('button')) button.addEventListener('click', () => log.push(button.id));
  const leave = navigation.register({ name: 'test', root, ...more });
  return { root, close() { root.remove(); leave(); } };
};
window.at = () => document.activeElement?.id;
window.ready = true;
</script></body></html>`;

let server: Server;
let origin: string;
let browser: Browser;

before(async () => {
  server = createServer(async (request, response) => {
    if (request.url === '/') return void response.setHeader('content-type', 'text/html').end(PAGE);
    response.setHeader('content-type', 'text/javascript');
    response.end(await readFile(`${dist}${request.url!.slice(1)}`));
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}/`;
  browser = await chromium.launch();
});
after(async () => {
  await browser.close();
  server.close();
});

async function onPage(run: (page: Page) => Promise<void>): Promise<void> {
  const page = await browser.newPage({ viewport: { width: 800, height: 600 } });
  try {
    await page.goto(origin);
    await page.waitForFunction('window.ready');
    await run(page);
  } finally {
    await page.close();
  }
}
const at = (page: Page): Promise<unknown> => page.evaluate('at()');
const log = (page: Page): Promise<unknown> => page.evaluate('log.splice(0)');

test('directions, presses and the way back are the same by key and by controller', () => onPage(async (page) => {
  await page.evaluate(`window.back = 0;
    window.one = screen('<button id="leave" data-rusty-back>x</button><button id="a">a</button><div><button id="b">b</button><button id="c">c</button></div>', { back: () => { back += 1; one.close(); } })`);
  assert.equal(await page.evaluate('mode()'), 'interface');
  assert.equal(await at(page), 'a', 'it does not open on the way out');
  await page.keyboard.press('ArrowDown');
  assert.equal(await at(page), 'c');
  await page.evaluate(`press('button-14')`);
  assert.equal(await at(page), 'b');
  await page.evaluate(`press('button-0')`);
  await page.keyboard.press('Enter');
  assert.deepEqual(await log(page), ['b', 'b']);
  // Held, Escape closes the one screen and does not go on to the next thing.
  await page.keyboard.down('Escape');
  await page.keyboard.down('Escape');
  await page.keyboard.up('Escape');
  assert.equal(await page.evaluate('back'), 1);
  assert.equal(await page.evaluate('mode()'), 'gameplay');
  assert.deepEqual(await log(page), ['play']);
  await page.keyboard.press('Escape');
  assert.deepEqual(await log(page), ['escape']);
}));

test('a stick steps once while it trembles about its threshold, and goes on while it is held', () => onPage(async (page) => {
  await page.evaluate(`screen(Array.from({ length: 12 }, (_, i) => '<div><button id="n' + i + '">' + i + '</button></div>').join(''))`);
  await page.evaluate(`for (const value of [0.5, 0.62, 0.55, 0.63, 0.5, 0.61]) stick('axis-1', value)`);
  assert.equal(await at(page), 'n1');
  await page.evaluate(`stick('axis-1', 0.1); stick('axis-1', 0.9)`);
  assert.equal(await at(page), 'n2');
  await page.waitForFunction(`Number(at().slice(1)) >= 5`);
  await page.evaluate(`stick('axis-1', 0)`);
  const stopped = await at(page);
  await page.waitForTimeout(300);
  assert.equal(await at(page), stopped);
}));

test('from a wide line down is the first button beneath it, and folded parts are passed over', () => onPage(async (page) => {
  await page.evaluate(`screen('<button id="wide" style="width:320px">w</button><div style="display:flex"><button id="x">x</button><button id="y">y</button><button id="z">z</button></div><details><summary id="more">more</summary><button id="in">in</button></details><button id="end">end</button>')`);
  await page.keyboard.press('ArrowDown');
  assert.equal(await at(page), 'x');
  await page.keyboard.press('ArrowDown');
  assert.equal(await at(page), 'more');
  await page.keyboard.press('ArrowDown');
  assert.equal(await at(page), 'end');
  await page.keyboard.press('ArrowDown');
  assert.equal(await at(page), 'wide', 'round to the other end');
}));

test('what cannot be pressed can be reached, and a press on it does nothing', () => onPage(async (page) => {
  await page.evaluate(`screen('<button id="a">a</button><button id="no" aria-disabled="true">no</button>')`);
  await page.keyboard.press('ArrowRight');
  assert.equal(await at(page), 'no');
  await page.keyboard.press('Enter');
  await page.evaluate(`press('button-0')`);
  await page.click('#no', { force: true });
  assert.deepEqual(await log(page), []);
}));

test('drawn again, a screen keeps the place, and what vanished hands over to what came after it', () => onPage(async (page) => {
  await page.evaluate(`window.rows = (names) => names.map((name) => '<div><button id="' + name + '">' + name + '</button></div>').join('');
    window.one = screen(rows(['a', 'b', 'c', 'd']))`);
  await page.focus('#b');
  await page.evaluate(`one.root.innerHTML = rows(['new', 'a', 'b', 'c'])`);
  await page.waitForFunction(`at() === 'b'`);
  await page.evaluate(`one.root.innerHTML = rows(['new', 'a', 'c'])`);
  await page.waitForFunction(`at() === 'c'`);
}));

test('a page turns to where the player can see what a press is for', () => onPage(async (page) => {
  await page.evaluate(`screen('<div id="long" style="height:200px;overflow-y:auto">' + Array.from({ length: 40 }, (_, i) => '<div><button id="n' + i + '">' + i + '</button></div>').join('') + '</div>')`);
  await page.keyboard.press('PageDown');
  const seen = `(() => { const box = document.activeElement.getBoundingClientRect(), frame = long.getBoundingClientRect(); return box.top >= frame.top - 1 && box.bottom <= frame.bottom + 1; })()`;
  assert.notEqual(await at(page), 'n0');
  assert.equal(await page.evaluate(seen), true);
  await page.evaluate(`press('button-7')`);
  assert.equal(await page.evaluate(seen), true);
  // A text longer than its box is read by going down.
  await page.evaluate(`document.body.replaceChildren(); window.text = screen('<div id="tall" style="height:100px;overflow-y:auto" tabindex="0"><p style="height:900px">text</p></div>', { layer: 1 })`);
  await page.keyboard.press('ArrowDown');
  assert.ok(Number(await page.evaluate('tall.scrollTop')) > 0);
}));

test('only the topmost screen has the keys, and a listener before it takes what it wants', () => onPage(async (page) => {
  await page.evaluate(`window.under = screen('<button id="u">u</button>', { back: () => log.push('under back') });
    window.over = screen('<button id="o">o</button>', { layer: 2, back: () => over.close(), tab: (step) => log.push('tab ' + step) })`);
  await page.focus('#o');
  await page.keyboard.press(']');
  await page.evaluate(`press('button-4')`);
  assert.deepEqual(await log(page), ['tab 1', 'tab -1']);
  await page.evaluate(`window.end = navigation.capture((heard) => { log.push(heard.code ?? heard.button); return true; })`);
  await page.keyboard.press('Escape');
  await page.evaluate(`press('button-1')`);
  assert.deepEqual(await log(page), ['Escape', 'button-1']);
  await page.evaluate(`end()`);
  await page.keyboard.press('Escape');
  assert.equal(await at(page), 'u');
  await page.evaluate(`press('button-1')`);
  assert.deepEqual(await log(page), ['under back']);
}));

test('the page says which device is in use, so that one line is lit', () => onPage(async (page) => {
  await page.evaluate(`screen('<button id="a">a</button><div id="hints"></div>', { back() {}, hints: undefined });`);
  const device = (): Promise<unknown> => page.evaluate(`document.documentElement.dataset.rustyInput`);
  assert.equal(await device(), 'pointer');
  await page.keyboard.press('ArrowDown');
  assert.equal(await device(), 'keys');
  await page.evaluate(`press('button-13')`);
  assert.equal(await device(), 'controller');
  await page.mouse.move(50, 50);
  await page.mouse.move(60, 60);
  assert.equal(await device(), 'pointer');
  await page.focus('#a');
  await page.keyboard.press('Enter');
  assert.equal(await device(), 'keys');
}));
