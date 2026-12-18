// A product's page with no server behind it: the Engine's browser host
// mounts the product's UI as on a desktop, on a transport to the page's
// game worker (`transport.mjs`) in place of the local host's HTTP routes.
import { mountProductBrowserHost } from './engine/product-browser-host.js';
import { startSound } from './speaker.mjs';
import { gameWorker } from './transport.mjs';

async function start(root) {
    // The runtime loads while the page reads its product and mounts the UI.
    const worker = new Worker(new URL('./game.mjs', import.meta.url), { type: 'module' });
    const game = gameWorker(worker, () => root.querySelector('canvas[data-rusty-application-renderer]'));
    // A page that cannot start ends its game with why: a call waiting on
    // the worker (a debug command sent early) is answered with it.
    await mount(root, game).catch((error) => {
        game.stop(error instanceof Error ? error.message : String(error));
        throw error;
    });
}

async function mount(root, game) {
    game.playSound(startSound()).catch(failed);
    game.adapter.subscribeTerminalFailures(({ diagnostic }) => failed(diagnostic));
    const bootstrap = await (await fetch(new URL('product-bootstrap.json', document.baseURI))).json();
    document.title = bootstrap.product.title;
    // What the page was built from (`rusty build --web`).
    if (bootstrap.engine) console.info(`rusty: ${bootstrap.product.id} ${bootstrap.product.commit ?? '(no commit)'} on Engine pair ${bootstrap.engine.pair}`);
    // Chromium grants this without asking the player, by its own measure of
    // how the site is used, so each visit asks again. Until it is granted
    // the browser may clear the saves when the disk runs low.
    navigator.storage?.persist().catch(() => {});
    await game.openSaves(bootstrap.product.id);
    if (bootstrap.liveDebug === true) await offerPlaytest(game);
    uncovering(game);
    await serveUiRequests(game);
    const { mountProductUi } = await import(new URL(bootstrap.ui.entry, document.baseURI).href);
    if (typeof mountProductUi !== 'function') throw new Error('Product UI entry must export mountProductUi(root, context)');
    await mountProductBrowserHost({
        root,
        transport: game.adapter,
        reportPresentation: game.reportPresentation,
        realtimeAdvanceOwner: 'rust-host',
        initialInteractionMode: 'gameplay',
        gameplayCursorMode: bootstrap.input.cursorMode,
        runtimeInput: { maximumWheelDelta: 64, selectedController: { index: 0 } },
        // The world is not streamed to this page: the game worker draws it
        // on the canvas the browser host lays out, as a desktop window
        // draws it under the page.
        output: 'window',
        ...(bootstrap.uiProjection === undefined ? {} : { uiProjection: bootstrap.uiProjection }),
        ...(bootstrap.renderer.presentationAspect === undefined ? {} : { presentationAspectBounds: bootstrap.renderer.presentationAspect }),
        mountUi: (uiRoot, context) => mountProductUi(uiRoot, context),
    });
}

// A page built with live debug (`liveDebug` in its bootstrap, as a desktop
// host started with `--live-debug`) is a playtest page. For its own script
// and, in a frame, for a page of the same origin around it, it runs the
// product's debug commands (`rustyDebug.execute(command)`) and installs
// content containers from its site (`rustyContent.install(url)`); those it
// is opened with (`?container=<url>`, any number) are in place before the
// product starts. A page built without it has none of these.
async function offerPlaytest(game) {
    for (const url of new URLSearchParams(location.search).getAll('container')) await game.install(url);
    Object.defineProperty(window, 'rustyContent', {
        value: Object.freeze({ install: (url) => game.install(url) }),
    });
    Object.defineProperty(window, 'rustyDebug', {
        value: Object.freeze({ execute: (command) => game.debug(command) }),
    });
}

// Registers the service worker that answers the UI's requests to the
// product host (`files.sw.js`) and waits until it controls this page.
async function serveUiRequests(game) {
    navigator.serviceWorker.addEventListener('message', ({ data, ports }) => {
        if (data.rustyVideoOptions) {
            game.videoOptions(data.rustyVideoOptions.change).then(
                (catalogue) => ports[0].postMessage({ catalogue }),
                (error) => ports[0].postMessage({ diagnostic: error.message }),
            );
        }
        if (data.rustyUiFile === undefined) return;
        game.uiFile(data.rustyUiFile).then(
            (file) => ports[0].postMessage(file, file ? [file.bytes.buffer] : []),
            () => ports[0].postMessage(undefined),
        );
    });
    navigator.serviceWorker.startMessages();
    await navigator.serviceWorker.register(new URL('./files.sw.js', import.meta.url));
    const controlled = new Promise((resolve) => {
        navigator.serviceWorker.addEventListener('controllerchange', resolve, { once: true });
    });
    const { active } = await navigator.serviceWorker.ready;
    if (navigator.serviceWorker.controller) return;
    // A first visit is claimed as the worker activates; a page reloaded
    // past its cache asks.
    active.postMessage('claim');
    await controlled;
}

// The page covers the world until the browser host has the product
// (`index.html`). The worker holds the product at its first frame until
// the browser has painted the page without that cover: the frame after the
// one that first draws it so.
function uncovering(game) {
    const state = new MutationObserver(() => {
        if ((document.body.dataset.rustyProductHostState ?? 'starting') === 'starting') return;
        state.disconnect();
        requestAnimationFrame(() => requestAnimationFrame(game.shown));
    });
    state.observe(document.body, { attributes: true, attributeFilter: ['data-rusty-product-host-state'] });
}

// Says in place of the game why there is none: a start that failed, or a
// game that stopped. The first reason stands.
function failed(reason) {
    if (document.querySelector('#rusty-runtime-shell-failure')) return;
    const detail = document.createElement('pre');
    detail.id = 'rusty-runtime-shell-failure';
    detail.textContent = reason instanceof Error ? reason.message : String(reason);
    document.body.append(detail);
}

start(document.querySelector('#application')).catch(failed);
