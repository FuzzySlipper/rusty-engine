// The page's side of its game worker (`../host/game.mjs`): the runtime
// adapter the Engine's browser host mounts a product's UI on
// (`ProductBrowserRuntimeAdapter`), where a desktop page talks to the local
// host over HTTP. It carries calls and outputs and decides nothing: the
// worker advances the game on its own clock.

/// `surface` answers the canvas the Engine's browser host laid out for the
/// world, once it is mounted.
export function gameWorker(worker, surface) {
    const pending = new Map();
    const [batches, failures] = [new Set(), new Set()];
    let [nextCall, epoch, connected] = [1, 0, false];
    let failure;
    const call = (message, transfer = []) => new Promise((resolve, reject) => {
        if (failure) return reject(new Error(failure));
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
    const subscribeOutputBatches = (listener) => {
        batches.add(listener);
        return () => batches.delete(listener);
    };
    return {
        adapter: {
            /// Hands the worker the world's canvas at its size in device
            /// pixels; the worker creates the product and attaches the page.
            async connect() {
                const canvas = surface();
                const bounds = canvas.getBoundingClientRect();
                canvas.width = Math.max(1, Math.round(bounds.width * devicePixelRatio));
                canvas.height = Math.max(1, Math.round(bounds.height * devicePixelRatio));
                const offscreen = canvas.transferControlToOffscreen();
                const result = await call({ connect: offscreen }, [offscreen]);
                connected = true;
                return result;
            },
            lifecycle: (operation) => call({ lifecycle: operation.kind }),
            input: (batch) => call({ input: batch }),
            advanceRealtime: () => Promise.reject(new Error('the game worker advances realtime on its own clock')),
            subscribeTerminalFailures(listener) {
                failures.add(listener);
                return () => failures.delete(listener);
            },
            subscribeOutputs: (listener) => subscribeOutputBatches((outputs) => outputs.forEach((output) => listener(output))),
            subscribeOutputBatches,
            dispose: () => worker.terminate(),
        },
        /// The page's presentation report, once there is a product to take it.
        reportPresentation: (report) => (connected ? call({ presentation: report }) : Promise.resolve(false)),
        /// Opens the saves of the product with this ID; before the page connects.
        openSaves: (product) => call({ saves: product }),
        /// An image or font the product granted its UI (`files.sw.js`).
        uiFile: (id) => call({ uiFile: id }),
    };
}
