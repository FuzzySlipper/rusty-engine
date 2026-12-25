// The page's side of its game worker (`../host/game.mjs`): the runtime
// adapter the Engine's browser host mounts a product's UI on
// (`ProductBrowserRuntimeAdapter`), where a desktop page talks to the local
// host over HTTP. It carries calls and outputs and decides nothing: the
// worker advances the game on its own clock.

const CLOSED = 'the page closed its game worker';

/// `surface` answers the canvas the Engine's browser host laid out for the
/// world, once it is mounted.
export function gameWorker(worker, surface) {
    const pending = new Map();
    const [batches, failures] = [new Set(), new Set()];
    let [nextCall, epoch, connected] = [1, 0, false];
    // The first known cause that ended the game wins; a game closed with
    // none ends with `CLOSED`.
    let [failure, closed] = [undefined, false];
    const ended = () => failure ?? (closed ? CLOSED : undefined);
    const call = (message, transfer = []) => new Promise((resolve, reject) => {
        if (ended()) return reject(new Error(ended()));
        pending.set(nextCall, { resolve, reject });
        worker.postMessage({ call: nextCall, ...message }, transfer);
        nextCall += 1;
    });
    // A worker that stops outside a call, or whose frame loop stops, has
    // no game left to show.
    const fail = (diagnostic) => {
        failure ??= diagnostic;
        for (const { reject } of pending.values()) reject(new Error(failure));
        pending.clear();
        for (const listener of [...failures]) listener({ kind: 'runtime-failure', diagnostic: failure });
    };
    worker.onerror = (event) => fail(event.message ?? 'the game worker failed');
    worker.onmessage = ({ data }) => {
        if (data.failure) return fail(data.failure);
        if (data.anotherCanvas) return replaceCanvas();
        if (data.outputs) {
            // The outputs of a connection start from its baseline.
            if (data.baseline) epoch += 1;
            for (const listener of [...batches]) listener(data.outputs, { epoch, baseline: data.baseline, recovery: 'none' });
            return;
        }
        const answered = pending.get(data.answer);
        pending.delete(data.answer);
        if (data.error === undefined) answered?.resolve(data.result);
        else answered?.reject(new Error(data.error));
    };
    // The world's canvas at its size in device pixels.
    const laidOut = () => {
        const canvas = surface();
        const bounds = canvas.getBoundingClientRect();
        return { canvas, size: [bounds.width, bounds.height].map((css) => Math.max(1, Math.round(css * devicePixelRatio))) };
    };
    // After a lost graphics device the world is drawn on another canvas
    // behind the first, which stays the one input and pointer lock are on
    // and shows nothing any more (`run` in `driver.mjs` says why).
    let behind;
    const replaceCanvas = () => {
        const canvas = surface();
        behind?.remove();
        behind = document.createElement('canvas');
        behind.style.cssText = `${canvas.style.cssText}opacity:1;pointer-events:none;`;
        behind.setAttribute('aria-hidden', 'true');
        canvas.style.opacity = '0';
        canvas.before(behind);
        const offscreen = behind.transferControlToOffscreen();
        worker.postMessage({ anotherCanvas: offscreen }, [offscreen]);
    };
    // A call that needs the renderer. The first hands the worker the world's
    // canvas, on which it starts one: connecting, or the product's UI
    // reading the video options while it mounts, before the page connects.
    let handed = false;
    const rendererCall = async (message) => {
        if (handed) return call(message);
        const { canvas, size } = laidOut();
        [canvas.width, canvas.height] = size;
        handed = true;
        const offscreen = canvas.transferControlToOffscreen();
        return call({ canvas: offscreen, ...message }, [offscreen]);
    };
    const subscribeOutputBatches = (listener) => {
        batches.add(listener);
        return () => batches.delete(listener);
    };
    return {
        adapter: {
            /// The worker creates the product and attaches the page.
            async connect() {
                const result = await rendererCall({ connect: laidOut().size });
                connected = true;
                return result;
            },
            lifecycle: (operation) => call({ lifecycle: operation.kind }),
            input: (batch) => call({ input: batch }),
            subscribeTerminalFailures(listener) {
                failures.add(listener);
                return () => failures.delete(listener);
            },
            subscribeOutputs: (listener) => subscribeOutputBatches((outputs) => outputs.forEach((output) => listener(output))),
            subscribeOutputBatches,
            /// The host is done with the game, ended by `cause` when one
            /// ended it: every call still waiting rejects, and so does every
            /// later call.
            dispose(cause) {
                failure ??= cause;
                closed = true;
                for (const { reject } of pending.values()) reject(new Error(ended()));
                pending.clear();
                worker.terminate();
            },
        },
        /// Where the game's sound goes (`speaker.mjs`), before it connects.
        playSound: (port) => call({ sound: port }, [port]),
        /// The page's presentation report, once there is a product to take it.
        reportPresentation: (report) => (connected ? call({ presentation: report }) : Promise.resolve(false)),
        /// Says the player sees the first frame: the worker's clock starts.
        shown: () => worker.postMessage({ shown: true }),
        /// Opens the saves of the product with this ID; before the page connects.
        openSaves: (product) => call({ saves: product }),
        /// The video options catalogue, after `change` (a panel's request
        /// body) when there is one (`files.sw.js`).
        videoOptions: (change) => rendererCall({ videoOptions: { change } }),
        /// What the options menu shows, in the same way, once the product
        /// has started.
        playerOptions: (change) => call({ playerOptions: { change } }),
        /// An image or font the product granted its UI (`files.sw.js`).
        uiFile: (id) => call({ uiFile: id }),
        /// Fetches a container from the page's site and installs it where
        /// the product's relative container paths resolve:
        /// `{ name, byteLength }`, or a rejection when it could not be
        /// fetched, in which case nothing was installed.
        install: (url) => call({ install: String(url) }),
        /// Runs a debug command, as the desktop host's `debug/execute`
        /// route does: `{ succeeded, message }`, or a rejection when the
        /// call failed.
        debug: (command) => call({ debug: String(command) }),
        /// Ends the game with `reason`, for a page that could not start:
        /// every call still waiting rejects with it, as when the worker
        /// fails, and the worker stops.
        stop(reason) {
            fail(reason);
            worker.terminate();
        },
    };
}
