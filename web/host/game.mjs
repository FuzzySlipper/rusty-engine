// A product's game worker: the product module and the renderer module in
// one worker, driven on the browser's clock, for the page that shows the
// product's UI (`../page`). The page's transport (`../page/transport.mjs`)
// calls it by message; each call here is answered in order.
import { dotnet } from './_framework/dotnet.js';
import { driver, link, run } from './driver.mjs';
import { mountSaves, openSaves } from './saves.mjs';

const LIFECYCLE = { pause: 0, resume: 1, shutdown: 2 };
// The desktop host's answer to input it queued for its loop
// (`ProductHostInputResult::queued`): the update that takes it answers in
// the page's outputs.
const queued = (count) => ({ accepted: true, code: 'PRODUCT_HOST_INPUT_QUEUED', disposition: 'accepted', count, acceptedCount: count, droppedCount: 0 });

// Where the module's file system has the product's saves.
const SAVES = '/saves';

// Both modules load, and the product module names its product, while the
// page mounts the product's UI.
const loading = (async () => {
    const runtime = await dotnet.create();
    await runtime.runMain(runtime.getConfig().mainAssemblyName, []);
    const module = await import('./renderer/rusty_web_renderer.js');
    await module.default();
    return { host: driver(runtime), module, files: runtime.Module.FS };
})();
// The product's saves, opening from when the page names the product.
let saves;
let host;
let scene;
// The frame loop, once there is a product to run.
let loop;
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
// Resolved when the first frame is shown.
let opened;
const open = new Promise((resolve) => { opened = resolve; });
function publish(taken) {
    if (baseline) {
        postMessage({ outputs: outputs(taken.shift()), baseline: true });
        opened();
    }
    baseline = false;
    const page = taken.flatMap(outputs);
    if (page.length) postMessage({ outputs: page, baseline: false });
}

// Starts the renderer on the page's canvas and puts the product's saves in
// place, then creates the product and attaches the page. The page's
// baseline goes out when the first frame is shown, and its connect is
// answered then: until then the page is loading.
async function connect(canvas) {
    const loaded = await loading;
    host = loaded.host;
    drawn = [canvas.width, canvas.height];
    scene = await loaded.module.Scene.start(canvas, host.rendererOptions());
    const renderer = link(host, scene);
    renderer.report();
    if (saves) {
        mountSaves(loaded.files, SAVES, await saves);
        if (!host.persistence(SAVES)) throw new Error(host.take().error);
    }
    if (!host.start()) throw new Error(host.take().error ?? 'the product did not start');
    // A frame loop that stops leaves no game to show: the page says why.
    loop = run(host, scene, renderer, publish, (failure) => postMessage({ failure }));
    return loop.take().receipts.find((receipt) => receipt.kind === 'operation').result;
}

// Why a driver call answered 0. What it published all the same reaches the
// page with the next frame.
function refusal() {
    return new Error(loop.take().error ?? 'the driver refused the call');
}

function call(data) {
    if (data.connect) return connect(data.connect);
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
    if (data.presentation) {
        const report = data.presentation;
        const size = [report.cssWidth, report.cssHeight].map((css) => Math.max(1, Math.round(css * report.devicePixelRatio)));
        if (size[0] !== drawn[0] || size[1] !== drawn[1]) scene.resize(...(drawn = size));
        // A report the runtime does not take is sent again when it changes.
        return host.presentation(report) === 1;
    }
    if (data.uiFile) return host?.uiFile(data.uiFile);
    throw new Error(`no call ${Object.keys(data)}`);
}

let calls = Promise.resolve();
self.onmessage = ({ data }) => {
    const answer = (result) => postMessage({ answer: data.call, result }, result?.bytes ? [result.bytes.buffer] : []);
    calls = calls.then(() => call(data)).then(
        // A page is connected when its first frame is shown. Its other
        // calls (the UI's files) are answered meanwhile.
        (result) => { data.connect ? open.then(() => answer(result)) : answer(result); },
        (error) => postMessage({ answer: data.call, error: String(error?.message ?? error) }),
    );
};
