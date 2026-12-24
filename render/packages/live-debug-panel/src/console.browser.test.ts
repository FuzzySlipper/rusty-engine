// The mounted console in a real browser: a page's suggestions, lines sent
// while others run, and the compact form's scrolling and cursor.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';

import { chromium, type Browser, type Page } from '@playwright/test';

const packages = fileURLToPath(new URL('../..', import.meta.url));

// The page holds a stand-in transport: a test answers each command, and each
// question for suggestions, when it likes.
const PAGE = `<!doctype html>
<html><body>
<script type="importmap">{ "imports": { "@rusty-engine/live-debug-client": "/live-debug-client/dist/index.js" } }</script>
<div id="holder" style="width: 30rem"></div>
<script type="module">
import * as panel from '/live-debug-panel/dist/browser-mount.js';
const pending = (list, item) => new Promise((resolve, reject) => list.push({ ...item, resolve, reject }));
Object.assign(window, panel, {
  holder: document.getElementById('holder'),
  sent: [], asked: [], diagnosticReads: 0,
  answer: (command, message, succeeded = true) =>
    sent.find((line) => line.command === command).resolve({ succeeded, message }),
  transport: {
    catalog: async () => ({ available: true, commands: [
      { name: 'player.visit', description: 'Goes to a place.', parameters: [{ name: 'place', type: 'string' }] },
      { name: 'time.pause', description: 'Holds play.', parameters: [] },
    ] }),
    execute: (command) => pending(sent, { command }),
    diagnostics: async () => {
      diagnosticReads++;
      return { nextCursor: '0', warningCount: 0, errorCount: 0, droppedCount: 0, lagged: false, events: [] };
    },
  },
  suggest: (line, signal) => pending(asked, { line, signal }),
});
window.ready = true;
</script>
</body></html>`;

let server: Server;
let origin: string;
let browser: Browser;

before(async () => {
  server = createServer(async (request, response) => {
    if (request.url === '/') {
      response.writeHead(200, { 'content-type': 'text/html' }).end(PAGE);
      return;
    }
    try {
      const body = await readFile(`${packages}${request.url!}`);
      response.writeHead(200, { 'content-type': 'text/javascript' }).end(body);
    } catch {
      response.writeHead(404).end();
    }
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  browser = await chromium.launch();
});

after(async () => {
  await browser?.close();
  server?.close();
});

/** A page, and what `mount` (browser code) left in `window.mounted`. */
async function open(mount: string): Promise<Page> {
  const page = await browser.newPage();
  await page.goto(origin);
  await page.waitForFunction('window.ready');
  await page.evaluate(`(async () => { window.mounted = await (${mount}); })()`);
  return page;
}

const mountPanel = (options: string): string => `mountLiveDebugPanel(holder, { enabled: true, transport, ${options} })`;
const line = (page: Page) => page.getByRole('textbox', { name: 'Command' });
const suggestions = (page: Page) => page.getByRole('list', { name: 'Command completions' }).getByRole('button');
const answers = (page: Page) => page.getByRole('log').first().locator('li');

test('a page suggests for the whole line, and a late answer to an older line is dropped', async () => {
  const page = await open(mountPanel('suggest'));
  await page.waitForFunction('asked.length === 1');
  assert.equal(await page.evaluate('asked[0].line'), '', 'asked once connected');
  await page.evaluate(`asked[0].resolve([{ line: 'go ', description: 'Walk to somebody.' }])`);
  await suggestions(page).getByText('Walk to somebody.').waitFor();
  assert.equal(await suggestions(page).count(), 1, "the page's suggestions replace the catalogue's commands");

  await line(page).fill('go k');
  await line(page).fill('go ke');
  assert.deepEqual(await page.evaluate('asked.map((question) => [question.line, question.signal.aborted])'),
    [['', false], ['go k', true], ['go ke', false]]);
  await line(page).press('Tab');
  assert.equal(await line(page).inputValue(), 'go ke', 'Tab puts in nothing suggested for another line');
  await page.evaluate(`asked[2].resolve([
    { line: 'go keeper', description: 'The keeper, 4 m away.' },
    { line: 'go kennel', description: 'The kennel.', label: 'place', refusal: 'The gate is shut.' },
  ])`);
  await suggestions(page).getByText('The gate is shut.').waitFor();
  await page.evaluate(`asked[1].resolve([{ line: 'go king', description: 'Too late.' }])`);
  await page.evaluate('new Promise((resolve) => setTimeout(resolve, 20))');
  assert.deepEqual(await suggestions(page).evaluateAll((buttons) => buttons.map((button) => [...button.children].map((part) => part.textContent))), [
    ['go keeper', 'The keeper, 4 m away.'],
    ['go kennel', 'place', 'The kennel.', 'The gate is shut.'],
  ]);
  assert.deepEqual(await suggestions(page).evaluateAll((buttons) =>
    buttons.map((button) => button.classList.contains('rusty-live-debug-panel__suggestion--refused'))), [false, true]);

  await suggestions(page).nth(1).click();
  assert.equal(await line(page).inputValue(), 'go kennel', 'a refused line can still be put in');
  assert.equal(await line(page).evaluate((input) => document.activeElement === input), true);
  await page.evaluate(`asked[3].resolve([{ line: 'go keeper', description: '' }])`);
  await page.waitForFunction(`holder.querySelectorAll('.rusty-live-debug-panel__suggestion').length === 1`);
  await line(page).press('Tab');
  assert.equal(await line(page).inputValue(), 'go keeper', 'Tab puts in the first');

  await page.evaluate('mounted.refreshSuggestions()');
  assert.deepEqual(await page.evaluate('asked.slice(4).map((question) => [question.line, question.signal.aborted])'),
    [['go keeper', true], ['go keeper', false]], 'the page can have it ask again');
  await page.evaluate(`asked[5].reject(new Error('the game is gone'))`);
  await page.getByRole('alert').getByText('the game is gone').waitFor();
  await page.evaluate('mounted.dispose()');
  await page.close();
});

test('lines can be sent while others run, and each answer comes under its own line', async () => {
  const page = await open(mountPanel('sendWhileRunning: true'));
  await line(page).fill('go keeper');
  await line(page).press('Enter');
  await page.keyboard.type('pause');
  await page.keyboard.press('Enter');
  await line(page).fill('dance');
  await line(page).press('Enter');
  assert.deepEqual(await page.evaluate('sent.map((one) => one.command)'), ['go keeper', 'pause', 'dance']);
  assert.deepEqual(await answers(page).allInnerTexts().then((texts) => texts.map((text) => text.split(/\n+/u))),
    [['> go keeper', 'Running…'], ['> pause', 'Running…'], ['> dance', 'Running…']]);
  await page.evaluate(`answer('pause', 'Held.'); sent[2].reject(new Error('no such line'))`);
  await answers(page).getByText('no such line').waitFor();
  assert.deepEqual(await answers(page).evaluateAll((items) => items.map((item) =>
    [...[...item.children].map((part) => part.textContent), item.classList.contains('rusty-live-debug-panel__response--failure')])), [
    ['> go keeper', 'Running…', false],
    ['> pause', 'Held.', false],
    ['> dance', 'no such line', true],
  ]);
  await page.getByRole('button', { name: 'Clear' }).click();
  await page.evaluate(`answer('go keeper', 'You stand before the keeper.')`);
  await answers(page).getByText('You stand before the keeper.').waitFor();
  assert.deepEqual(await answers(page).allInnerTexts().then((texts) => texts.map((text) => text.split(/\n+/u))),
    [['> go keeper', 'You stand before the keeper.']], 'clearing keeps the line that still ran');
  await page.close();
});

/** Whether the item is wholly inside the answers' box, and where the line is. */
const seen = (page: Page, text: string) => page.evaluate((wanted) => {
  const log = document.querySelector('.rusty-live-debug-panel__transcript')!;
  const item = [...log.children].find((child) => child.textContent!.includes(wanted))!;
  const [box, own] = [log.getBoundingClientRect(), item.getBoundingClientRect()];
  return {
    inView: own.top >= box.top - 1 && own.bottom <= box.bottom + 1,
    topInView: Math.abs(own.top - box.top) <= 1,
    line: document.querySelector('.rusty-live-debug-panel input')!.getBoundingClientRect().top,
  };
}, text);

test('the compact form holds only the answers, the suggestions and the line, which stays in its place', async () => {
  const page = await open(mountPanel('suggest, sendWhileRunning: true, compact: true'));
  await page.evaluate('mounted.focus()');
  await page.waitForFunction(`document.activeElement === holder.querySelector('input')`);
  await page.waitForFunction('asked.length === 1');
  const visible = await page.locator('.rusty-live-debug-panel').innerText();
  assert.equal(visible.trim(), 'Run', 'no heading, diagnostics or figures');
  const start = await page.evaluate(`holder.querySelector('input').getBoundingClientRect().top`);
  for (let index = 0; index < 12; index += 1) {
    await page.keyboard.type(`say ${index}`);
    await page.keyboard.press('Enter');
    await page.evaluate(`answer('say ${index}', 'answer ${index}.\\nand a second line of it')`);
    await answers(page).getByText(`answer ${index}.`).waitFor();
  }
  assert.deepEqual(await seen(page, 'answer 11.'), { inView: true, topInView: false, line: start });
  assert.equal((await seen(page, 'answer 0.')).inView, false, 'the answers have outgrown their room');

  await page.evaluate(`asked.at(-1).resolve(Array.from({ length: 30 }, (_, index) => ({ line: 'go ' + index, description: 'Somewhere.' })))`);
  await suggestions(page).first().waitFor();
  await page.waitForFunction(() => {
    const log = document.querySelector('.rusty-live-debug-panel__transcript')!;
    return Math.abs(log.scrollTop + log.clientHeight - log.scrollHeight) <= 1;
  });
  assert.deepEqual(await seen(page, 'answer 11.'), { inView: true, topInView: false, line: start }, 'suggestions take their room from the answers');

  await page.keyboard.type('help');
  await page.keyboard.press('Enter');
  await page.evaluate(`answer('help', Array.from({ length: 80 }, (_, index) => 'command ' + index).join('\\n'))`);
  await answers(page).getByText('command 79').waitFor();
  assert.deepEqual(await seen(page, 'command 79'), { inView: false, topInView: true, line: start }, 'a long answer is shown from its start');
  assert.equal(await page.evaluate('diagnosticReads'), 0, 'what is not shown is not read');
  assert.equal(await page.evaluate(`document.activeElement === holder.querySelector('input')`), true, 'the cursor stayed in the line');
  await page.close();
});

test('the compact form offers to reconnect when it has no connection', async () => {
  const page = await open(`(transport.catalog = async () => { throw new Error('nobody answers'); }, ${mountPanel('compact: true')})`);
  await page.getByRole('alert').getByText('nobody answers').waitFor();
  assert.equal(await page.getByRole('button', { name: 'Reconnect' }).isVisible(), true);
  await page.evaluate(`transport.catalog = async () => ({ available: true, commands: [] })`);
  await page.getByRole('button', { name: 'Reconnect' }).click();
  await page.getByRole('button', { name: 'Reconnect' }).waitFor({ state: 'hidden' });
  assert.equal(await line(page).isEnabled(), true);
  await page.close();
});

test('a developer shell passes the same to its console, and its focus shows the tab', async () => {
  const page = await open(`mountDeveloperShell(holder, { presentation: 'tabs', transport, panels: [
    { kind: 'product', title: 'Mine', mount: () => ({ dispose() {} }) },
    { kind: 'console', options: { suggest, sendWhileRunning: true, compact: true } },
  ] })`);
  assert.equal(await page.evaluate('mounted.console'), null);
  await page.evaluate('mounted.open().then(() => mounted.console.focus())');
  await page.waitForFunction(`document.activeElement === holder.querySelector('input')`);
  assert.equal(await page.evaluate('asked.length'), 1);
  await page.evaluate('mounted.console.refreshSuggestions()');
  assert.equal(await page.evaluate('asked.length'), 2);
  for (let index = 0; index < 20; index += 1) {
    await page.keyboard.type(`say ${index}`);
    await page.keyboard.press('Enter');
  }
  await page.getByRole('button', { name: 'Mine' }).click();
  await page.evaluate(`answer('say 19', 'answer 19.')`);
  await page.getByRole('button', { name: 'Console' }).click();
  await page.waitForFunction(() => {
    const log = document.querySelector('.rusty-live-debug-panel__transcript')!;
    return Math.abs(log.scrollTop + log.clientHeight - log.scrollHeight) <= 1;
  });
  assert.equal((await seen(page, 'answer 19.')).inView, true, 'an answer that came while the tab was hidden');
  await page.evaluate('mounted.close()');
  assert.equal(await page.evaluate('mounted.console'), null);
  await page.close();
});

test('a page that asks for none of it gets the catalogue, one line at a time and the diagnostics', async () => {
  const page = await open(mountPanel(''));
  await suggestions(page).first().waitFor();
  assert.deepEqual(await suggestions(page).evaluateAll((buttons) => buttons.map((button) => button.textContent)),
    ['player.visit place: stringGoes to a place.', 'time.pauseHolds play.']);
  await line(page).fill('time');
  await line(page).press('Tab');
  assert.equal(await line(page).inputValue(), 'time.pause');
  await line(page).press('Enter');
  assert.equal(await line(page).isDisabled(), true);
  assert.equal(await answers(page).count(), 0);
  await page.evaluate(`answer('time.pause', 'Held.')`);
  await answers(page).getByText('Held.').waitFor();
  await page.waitForFunction(`document.activeElement === holder.querySelector('input')`);
  assert.equal(await page.getByRole('region', { name: 'Engine diagnostics' }).isVisible(), true);
  await page.waitForFunction('diagnosticReads > 0');
  await page.close();
});
