// The check's worker, beside a page `rusty build --web` wrote: it starts the
// page's product module, then drives the browser driver's exports as a page does (a clock, input, taking what was
// published) through the Gameplay Time check below. Given a canvas, it
// starts the renderer module beside it and draws each observation from the
// product's own publications. Asked to run `live`, it runs the page's frame
// loop on the browser's own clock instead, with the W key the page sends.
import { dotnet } from './_framework/dotnet.js';
import { driver, link, run } from './driver.mjs';

// A 60 Hz clock whose every observation covers a whole fixed step.
const STEP_MS = 16.666667;

function key(binding, sequence, edge) {
    return {
        runtime: binding.runtime,
        sequence: String(sequence),
        context: 'gameplay.default',
        fact: { kind: 'key', code: 'key-w', edge },
    };
}

// The live loop's input: what the page's keys become, and its HUD's Clear.
let press = () => {};
let clear = () => {};
// A lifecycle call on the live loop: pause (0), resume (1), shut down (2).
let lifecycle = () => {};

// The renderer's graphics device, to lose it as a driver's reset does.
let device;
const { requestDevice } = globalThis.GPUAdapter?.prototype ?? {};
if (requestDevice) {
    GPUAdapter.prototype.requestDevice = async function (...how) {
        device = await requestDevice.apply(this, how);
        if (live.on) postMessage({ device: true });
        return device;
    };
}

self.onmessage = async ({ data }) => {
    live.on ||= data.live;
    if (data.lose) return device.destroy();
    if (data.key) return press(data.key);
    if (data.clear) return clear();
    if (data.lifecycle !== undefined) return lifecycle(data.lifecycle);
    try {
        const loadStarted = performance.now();
        const runtime = await dotnet.create();
        const host = driver(runtime);
        // The module names its product; nothing is created yet.
        const product = await fetch('./product.rpak');
        runtime.Module.FS.writeFile('/product.rpak', new Uint8Array(await product.arrayBuffer()));
        const named = await runtime.runMain(runtime.getConfig().mainAssemblyName, ['/product.rpak']);
        let scene;
        if (data.canvas) {
            const module = await import('./renderer/rusty_web_renderer.js');
            await module.default();
            scene = await module.Scene.start(data.canvas, host.rendererOptions());
        }
        const renderer = scene && link(host, scene);
        // The renderer's settings and preparation are the Engine's before
        // the product is created, as on a desktop.
        renderer?.report();
        const started = host.start();
        if (data.live) return live(host, scene, renderer, data.busy);
        if (data.late) return await late(host, scene, renderer, data.canvas);
        const report = { named, started, loadMs: performance.now() - loadStarted, observations: [], pictures: [] };
        // Draws what the driver's calls committed, and keeps the picture.
        const draw = async () => {
            if (!renderer) return undefined;
            renderer.deliver();
            // A new object draws once its pipelines are in.
            await scene.prepared();
            const drawn = JSON.parse(scene.draw());
            const picture = data.canvas.convertToBlob({ type: 'image/png' });
            // No frame is submitted while an earlier one's pipelines compile.
            await scene.finished();
            report.pictures.push(await (await picture).arrayBuffer());
            return drawn;
        };
        const attached = host.take();
        const shown = (taken) => taken.page.filter((output) => output.kind === 'ui-projection').at(-1)?.envelope?.value ?? null;
        report.attached = {
            kinds: attached.page.map((output) => output.kind),
            hud: shown(attached),
            receipts: attached.receipts,
            renderer: attached.renderer,
            error: attached.error,
            drawn: await draw(),
        };
        const binding = attached.page.find((output) => output.kind === 'binding');
        let sequence = Number(binding?.nextInputSequence ?? 0);
        // W is held from the second observation to the sixth: the world, held
        // while the player stands still, runs only for those.
        for (let observation = 0; observation < 8; observation += 1) {
            if (observation === 1) host.input([key(binding, sequence++, 'pressed')]);
            if (observation === 5) host.input([key(binding, sequence++, 'released')]);
            renderer?.report();
            const accepted = host.observe(observation * STEP_MS);
            const taken = host.take();
            report.observations.push({
                accepted,
                hud: shown(taken),
                receipts: taken.receipts,
                renderer: taken.renderer,
                refused: taken.refused,
                error: taken.error,
                drawn: await draw(),
            });
        }
        // A key from a binding the runtime no longer has: the page is told
        // the input was not taken, and nothing is replayed.
        host.input([key({ ...binding, runtime: { ...binding.runtime, generation: String(Number(binding.runtime.generation ?? 0) + 7) } }, sequence, 'pressed')]);
        renderer?.report();
        host.observe(8 * STEP_MS);
        const stale = host.take();
        report.staleInput = { receipts: stale.receipts, renderer: stale.renderer, refused: stale.refused, error: stale.error, drawn: await draw() };
        report.lifecycle = [0, 1, 2].map((operation) => host.lifecycle(operation));
        const ended = host.take();
        report.afterLifecycle = ended.error;
        report.lifecycleReceipts = ended.receipts;
        if (renderer) {
            renderer.deliver();
            report.link = renderer.totals;
            report.readout = JSON.parse(scene.readout());
        }
        host.stop();
        postMessage(report, report.pictures);
    } catch (error) {
        postMessage({ failed: String(error), stack: error.stack });
    }
};

// The page's frame loop on the browser's clock: with each frame drawn the
// page is told the frame's step and the HUDs published since the frame
// before, and every input the runtime did not take.
function live(host, scene, renderer, busy) {
    if (busy) {
        // A GPU that takes `busy` ms longer over each frame.
        const finished = scene.finished.bind(scene);
        scene.finished = () => finished().then(() => new Promise((resolve) => setTimeout(resolve, busy)));
    }
    // What the loop observed of the page's clock before it showed a frame,
    // and how long that first frame took to finish.
    const opening = { began: performance.now(), observed: [] };
    const observe = host.observe;
    host.observe = (ms) => {
        if (opening.observed.length < 2) opening.observed.push(ms);
        return observe(ms);
    };
    let binding;
    let sequence = 0;
    press = (edge) => binding && host.input([key(binding, sequence++, edge)]);
    clear = () => binding && host.input([{
        runtime: binding.runtime,
        sequence: String(sequence++),
        context: 'gameplay.default',
        intent: 'gameplay-time.clear',
        value: { kind: 'product-payload', contract: 'gameplay-time.clear.v1', data: {} },
    }]);
    const shown = (taken, frame) => {
        if (opening.began !== undefined) {
            postMessage({ opened: { waitedMs: performance.now() - opening.began, observedBefore: opening.observed.slice(), step: frame.step, draws: frame.draws } });
            opening.began = undefined;
        }
        const huds = [];
        for (const outputs of taken) {
            for (const output of outputs.page) {
                // A new binding restarts the input sequence.
                if (output.kind === 'binding') [binding, sequence] = [output, Number(output.nextInputSequence)];
                if (output.kind === 'ui-projection') huds.push(output.envelope.value);
            }
            const refusals = outputs.receipts.filter((receipt) => !receipt.result.accepted).map((receipt) => receipt.result);
            if (refusals.length || outputs.refused.length || outputs.error) postMessage({ refusals, refused: outputs.refused, error: outputs.error });
        }
        postMessage({ frame: { step: frame.step, held: frame.held, draws: frame.draws }, huds });
    };
    // What attaching published goes with the first frame.
    const running = run(host, scene, renderer, shown);
    running.take();
    // The call's answer goes to the page at once; what it published goes
    // with the next frame, like the loop's own.
    lifecycle = (operation) => {
        const accepted = host.lifecycle(operation);
        const answer = running.take().receipts.findLast((receipt) => receipt.kind === 'operation');
        postMessage({ lifecycle: { operation, accepted, state: answer?.result.readout?.state } });
    };
}

// A renderer handed nothing until the product is gone: created, attached,
// shut down and destroyed, its resources released. Each call still draws
// from the resources it was committed with.
async function late(host, scene, renderer, canvas) {
    const attached = host.take().renderer.messages;
    const lifecycle = host.lifecycle(2);
    host.stop();
    // The attached world first, as the scripted check draws it.
    for (let index = 0; index < attached; index += 1) scene.message(host.nextRendererMessage());
    await scene.prepared();
    const drawn = JSON.parse(scene.draw());
    const picture = canvas.convertToBlob({ type: 'image/png' });
    await scene.finished();
    const pictures = [await (await picture).arrayBuffer()];
    const pulled = { ...renderer.totals };
    // Then what shutting down committed.
    renderer.deliver();
    await scene.prepared();
    const after = JSON.parse(scene.draw());
    await scene.finished();
    postMessage({ late: { lifecycle, attached, drawn, pulled, after, readout: JSON.parse(scene.readout()) }, pictures }, pictures);
}
