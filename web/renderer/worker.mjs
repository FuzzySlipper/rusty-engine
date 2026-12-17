// The renderer module in a dedicated worker: opens a scene snapshot on the
// canvas the page transferred, draws it on the worker's animation frames,
// and reports what the renderer says about the device and the frames.
//
// The page posts { canvas, snapshot: ArrayBuffer, frames, choices }.
import init, { Scene } from './pkg/rusty_web_renderer.js';

self.onmessage = async ({ data }) => {
    const report = { frames: [] };
    try {
        const started = performance.now();
        await init();
        report.moduleMs = performance.now() - started;
        const opening = performance.now();
        const scene = await Scene.open(data.canvas, new Uint8Array(data.snapshot), JSON.stringify(data.choices ?? {}));
        report.openMs = performance.now() - opening;
        report.opened = JSON.parse(scene.opened());
        let last;
        let done;
        for (let index = 0; index < data.frames; index += 1) {
            const at = await new Promise((resolve) => self.requestAnimationFrame(resolve));
            const before = performance.now();
            const drawn = JSON.parse(scene.draw());
            const frame = { sinceLastMs: last === undefined ? null : at - last, drawMs: performance.now() - before, ...drawn };
            report.frames.push(frame);
            // When the GPU process has finished the frame's commands: a
            // draw call returns before the browser compiles its pipelines.
            // This runner draws on every animation frame without waiting
            // for that, so where a scene costs the GPU more than a frame
            // the frames queue and `doneMs` grows to the browser's own
            // limit (1.35 s for the forest in Edge on an RTX 3080). That is
            // this runner's queue, not delay a player has: a product
            // page's loop draws only when the last frame has finished
            // (`host/driver.mjs`).
            done = scene.finished().then(() => { frame.doneMs = performance.now() - before; });
            // A page shows its first frame when that work is done, as the
            // product page's loop waits for it (`host/driver.mjs`); the
            // frames after it are timed without that work queued behind them.
            if (index === 0) {
                await done;
                report.firstShownMs = performance.now() - started;
            }
            last = index === 0 ? undefined : at;
        }
        await done;
        // The last frame's work has reached the canvas once another frame begins.
        await new Promise((resolve) => self.requestAnimationFrame(resolve));
        report.readout = JSON.parse(scene.readout());
    } catch (error) {
        report.failed = String(error?.stack ?? error);
    }
    self.postMessage(report);
};
