// A product's game worker: the product module and the renderer module in
// one worker, driven on the browser's clock, for the page that shows the
// product's UI (`../page`). The page's transport (`../page/transport.mjs`)
// calls it by message; each call here is answered in order.
import { dotnet } from './_framework/dotnet.js';
import { containerLocation, driver, install, link, linkSound, run } from './driver.mjs';
import { mountSaves, openSaves } from './saves.mjs';

const LIFECYCLE = { pause: 0, resume: 1, shutdown: 2, 'pause-for-menu': 3 };
// The desktop host's answer to input it queued for its loop
// (`ProductHostInputResult::queued`): the update that takes it answers in
// the page's outputs.
const queued = (count) => ({ accepted: true, code: 'PRODUCT_HOST_INPUT_QUEUED', disposition: 'accepted', count, acceptedCount: count, droppedCount: 0 });

// Where the module's file system has the product's saves.
const SAVES = '/saves';
// Where it has the containers the page gives the product: its relative
// container paths resolve there.
const INSTALLED = '/installed';

// Where the module's file system has the page's Product: the staged
// Product packed in one container beside the page (`rusty build --web`), as
// a desktop release has its product.rpak.
const PRODUCT = '/product.rpak';

// Whether the page was built with live debug (`liveDebug` in its
// bootstrap): only a playtest page runs debug commands and installs the
// containers it is sent. The worker reads the page's bootstrap itself, so
// no message turns them on.
let liveDebug = false;

// Both modules load, and the product module names its product, while the
// page mounts the product's UI. A rebuilt page's Product is taken: the
// browser asks the site again rather than its cache. The containers the
// page's bootstrap lists (`containers`, which a product's tool may write
// after the build) download beside them and are installed before the
// product is named, on any page.
const loading = (async () => {
    const reading = fetch(new URL('product-bootstrap.json', self.location.href)).then((response) => response.json());
    const [runtime, product, bootstrap, listed] = await Promise.all([
        dotnet.create(),
        fetch(new URL('product.rpak', self.location.href), { cache: 'no-cache' }),
        reading,
        reading.then(({ containers = [] }) => Promise.all(containers.map(fetchContainer))),
    ]);
    if (!product.ok) throw new Error(`the page's product.rpak could not be fetched: ${product.status} ${product.statusText}`);
    liveDebug = bootstrap.liveDebug === true;
    for (const { name, bytes } of listed) install(runtime.Module.FS, INSTALLED, name, bytes);
    runtime.Module.FS.writeFile(PRODUCT, new Uint8Array(await product.arrayBuffer()), { canOwn: true });
    await runtime.runMain(runtime.getConfig().mainAssemblyName, [PRODUCT]);
    const module = await import('./renderer/rusty_web_renderer.js');
    await module.default();
    return { host: driver(runtime), module, files: runtime.Module.FS };
})();
// The product's saves, opening from when the page names the product.
let saves;
let host;
let scene;
// The page's sound worker, when the page has one (`../page/speaker.mjs`).
let sound;
// The renderer starting on the page's canvas, from when the page hands it
// over, and then the link that carries the product's calls to it.
let starting;
// The frame loop, once there is a product to run.
let loop;
// Resolved when there is one; rejected with why there will be none.
let running, stopped;
const product = new Promise((resolve, reject) => { [running, stopped] = [resolve, reject]; });
product.catch(() => {});
// Resolves with the canvas the page puts in place after a lost graphics
// device.
let another;
// The canvas's size in device pixels.
let drawn = [0, 0];

// What a take published, for the page: the desktop event stream's outputs
// without the marker that ends a baseline there. A refusal or a failed call
// is a diagnostic; the page reads its typed results among the outputs.
function outputs(taken) {
    for (const refused of taken.refused) console.warn(refused);
    if (taken.error) console.warn(taken.error);
    return taken.page.filter((output) => output.kind !== 'complete-baseline');
}

// The frame loop hands over everything taken since the frame before in the
// task that draws a frame, and the page is posted it there, as one batch: the
// UI moves on with its world, to the step the frame drew. The first take
// of all is the page's baseline, the product as attaching found it, and
// goes ahead of the rest as its own batch, when the first frame is shown.
let baseline = true;
// Resolved when the first frame is shown, which answers the page's connect;
// rejected with why there will be none: the renderer did not start, the
// connect failed, or the frame loop stopped before showing it.
let opened, unopened;
const open = new Promise((resolve, reject) => { [opened, unopened] = [resolve, reject]; });
open.catch(() => {});
// Resolved when the page says its player sees that frame (`shown`): the
// page covers the frame until its UI has the connect's answer.
let seen;
const uncovered = new Promise((resolve) => { seen = resolve; });
function publish(taken) {
    const first = baseline;
    if (first) {
        postMessage({ outputs: outputs(taken.shift()), baseline: true });
        opened();
    }
    baseline = false;
    const page = taken.flatMap(outputs);
    if (page.length) postMessage({ outputs: page, baseline: false });
    // The frame loop holds the product still until then.
    return first ? uncovered : undefined;
}

// Puts the product's saves in place, with the player's video options among
// them, and starts the renderer on the page's canvas.
async function startRenderer(canvas) {
    const loaded = await loading;
    host = loaded.host;
    if (saves) {
        const opened = await saves;
        mountSaves(loaded.files, SAVES, opened);
        if (!host.persistence(SAVES, opened.lasting)) throw refusal();
    }
    if (!host.installedContent(INSTALLED)) throw refusal();
    drawn = [canvas.width, canvas.height];
    scene = await loaded.module.Scene.start(canvas, host.rendererOptions());
    let renderer = link(host, scene);
    if (sound) renderer = linkSound(host, sound, renderer);
    renderer.report();
    return renderer;
}

// Fetches a container from the page's site, to be installed whole under
// its file name.
async function fetchContainer(url) {
    const location = containerLocation(url, self.location.href);
    // A newer container at the same URL is taken: the browser asks the site.
    // A redirect off the page's site fails the fetch, as that URL would.
    const response = await fetch(location, { cache: 'no-cache', mode: 'same-origin' });
    if (!response.ok) throw new Error(`the container ${location} could not be fetched: ${response.status} ${response.statusText}`);
    return { name: decodeURIComponent(location.pathname.split('/').pop()), bytes: new Uint8Array(await response.arrayBuffer()) };
}

// Installs a container a playtest page names: before the product starts
// (`?container=`) or while it runs (a newer version, which the product
// opens when it next opens that name).
async function installContainer(url) {
    const loaded = await loading;
    if (!liveDebug) throw new Error(NOT_PLAYTEST);
    const { name, bytes } = await fetchContainer(url);
    install(loaded.files, INSTALLED, name, bytes);
    return { name, byteLength: bytes.length };
}

// Draws at `size`, in device pixels.
function fit(size) {
    if (size[0] !== drawn[0] || size[1] !== drawn[1]) scene.resize(...(drawn = size));
}

// Creates the product and attaches the page, whose canvas has this `size`
// by now. The page's baseline goes out when the first frame is shown, and
// its connect is answered then: until then the page is loading.
async function connect(size) {
    const renderer = await starting;
    fit(size);
    if (!host.start()) throw refusal();
    // A frame loop that stops leaves no game to show: the page says why.
    loop = run(host, scene, renderer, publish, (failure) => {
        unopened(new Error(failure));
        postMessage({ failure });
    }, () => new Promise((resolve) => {
        another = resolve;
        postMessage({ anotherCanvas: true });
    }));
    running();
    return loop.take().receipts.find((receipt) => receipt.kind === 'operation').result;
}

// What the video options panel reads: the catalogue, after `change` (its
// request's body) when there is one. It needs the renderer, not the product.
function videoOptions(change) {
    return changing(change, host.changeVideoOptions, host.videoOptions);
}

// What the options menu reads, in the same way. The options are the
// product's, so a page that asks before it connected is answered then.
async function playerOptions(change) {
    await product;
    return changing(change, host.changePlayerOptions, host.playerOptions);
}

async function changing(change, take, read) {
    const renderer = await starting;
    if (change !== undefined) {
        if (!take(change)) throw refusal();
        renderer.deliver();
        // A product that stands is drawn with the change.
        loop?.wake();
    }
    renderer.report();
    const answer = read();
    if (answer === undefined) throw refusal();
    return answer;
}

// Why a driver call answered 0. What it published all the same reaches the
// page with the next frame.
const NOT_PLAYTEST = 'this page was built without live debug: it runs no debug commands and installs no containers it is sent';

function refusal() {
    return new Error((loop ?? host).take().error ?? 'the driver refused the call');
}

function call(data) {
    if (data.sound) return void (sound = data.sound);
    if (data.canvas) {
        starting = startRenderer(data.canvas);
        // A page whose renderer cannot start shows no opening frame.
        starting.catch(unopened);
        starting.catch(stopped);
    }
    if (data.connect) {
        const connected = connect(data.connect);
        connected.catch(stopped);
        return connected;
    }
    if (data.videoOptions) return videoOptions(data.videoOptions.change);
    if (data.playerOptions) return playerOptions(data.playerOptions.change);
    if (data.saves) {
        saves = openSaves(data.saves);
        return undefined;
    }
    if (data.input) {
        if (!host.input(data.input)) throw refusal();
        return queued(data.input.length);
    }
    if (data.lifecycle) {
        if (!(data.lifecycle in LIFECYCLE)) throw new Error(`the game worker has no lifecycle operation ${data.lifecycle}`);
        if (!host.lifecycle(LIFECYCLE[data.lifecycle])) throw refusal();
        return loop.take().receipts.findLast((receipt) => receipt.kind === 'operation').result;
    }
    if (data.debug !== undefined) {
        if (!liveDebug) throw new Error(NOT_PLAYTEST);
        if (!loop) throw new Error('no product is started');
        // What the command published reaches the page with the next frame.
        if (!host.debug(data.debug)) throw refusal();
        return loop.take().receipts.findLast((receipt) => receipt.kind === 'debug').result;
    }
    if (data.presentation) {
        const report = data.presentation;
        fit([report.cssWidth, report.cssHeight].map((css) => Math.max(1, Math.round(css * report.devicePixelRatio))));
        // A report the runtime does not take is sent again when it changes.
        const taken = host.presentation(report) === 1;
        // A product that stands is drawn at the page's new size.
        loop?.wake();
        return taken;
    }
    if (data.uiFile) return host?.uiFile(data.uiFile);
    throw new Error(`no call ${Object.keys(data)}`);
}

let calls = Promise.resolve();
self.onmessage = ({ data }) => {
    if (data.shown) return seen();
    if (data.anotherCanvas) return another(data.anotherCanvas);
    const answer = (result) => postMessage({ answer: data.call, result }, result?.bytes ? [result.bytes.buffer] : []);
    const failed = (error) => postMessage({ answer: data.call, error: String(error?.message ?? error) });
    // A container downloads beside the page's other calls, and is put in
    // place between two of them.
    if (data.install) return void installContainer(data.install).then(answer, failed);
    // A debug command runs once the page's opening frame and its baseline
    // are out: what it publishes then reaches the page with a frame drawn
    // after its changes, never with the opening one. It waits outside the
    // other calls, so a command sent before the page connects holds nothing.
    // A page that never shows its opening frame answers it with why.
    if (data.debug !== undefined) {
        return void open.then(() => {
            calls = calls.then(() => call(data)).then(answer, failed);
        }, failed);
    }
    calls = calls.then(() => call(data)).then(
        // A page is connected when its first frame is shown. Its other
        // calls (the UI's files) are answered meanwhile.
        (result) => { data.connect ? open.then(() => answer(result), failed) : answer(result); },
        (error) => {
            if (data.connect) unopened(error);
            failed(error);
        },
    );
};
