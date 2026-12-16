// The page's worker: it starts the product module, then drives the browser
// driver's exports as a page does (a clock, input, taking what was
// published) through the Gameplay Time check below.
import { dotnet } from './_framework/dotnet.js';

// A 60 Hz clock whose every observation covers a whole fixed step.
const STEP_MS = 16.666667;

function driver(runtime) {
    const module = runtime.Module;
    const heap = () => runtime.localHeapViewU8();
    const text = new TextDecoder();
    const out = module._malloc(8);
    return {
        observe: (ms) => module._rusty_web_observe(ms),
        lifecycle: (operation) => module._rusty_web_lifecycle(operation),
        input(events) {
            const bytes = new TextEncoder().encode(JSON.stringify(events));
            const at = module._malloc(bytes.length);
            heap().set(bytes, at);
            const accepted = module._rusty_web_input(at, bytes.length);
            module._free(at);
            return accepted;
        },
        take() {
            module._rusty_web_take(out, out + 4);
            const view = new DataView(heap().buffer);
            const [at, length] = [view.getUint32(out, true), view.getUint32(out + 4, true)];
            // Copied before decoding: the module's memory may be shared.
            return JSON.parse(text.decode(heap().slice(at, at + length)));
        },
        stop: () => module._rusty_web_stop(),
    };
}

function key(binding, sequence, edge) {
    return {
        runtime: binding.runtime,
        sequence: String(sequence),
        context: 'gameplay.default',
        fact: { kind: 'key', code: 'key-w', edge },
    };
}

try {
    const loadStarted = performance.now();
    const runtime = await dotnet.create();
    const started = await runtime.runMain('GameplayTimeWeb.dll', []);
    const host = driver(runtime);
    const report = { started, loadMs: performance.now() - loadStarted, observations: [] };
    const attached = host.take();
    report.attached = {
        kinds: attached.page.map((output) => output.kind),
        renderer: attached.renderer,
        error: attached.error,
    };
    const binding = attached.page.find((output) => output.kind === 'binding');
    let sequence = Number(binding?.nextInputSequence ?? 0);
    // W is held from the second observation to the sixth: the world, held
    // while the player stands still, runs only for those.
    for (let observation = 0; observation < 8; observation += 1) {
        if (observation === 1) host.input([key(binding, sequence++, 'pressed')]);
        if (observation === 5) host.input([key(binding, sequence++, 'released')]);
        const accepted = host.observe(observation * STEP_MS);
        const taken = host.take();
        const hud = taken.page.filter((output) => output.kind === 'ui-projection').at(-1);
        report.observations.push({
            accepted,
            hud: hud?.envelope?.value ?? null,
            renderer: taken.renderer,
            refused: taken.refused,
            error: taken.error,
        });
    }
    report.lifecycle = [0, 1, 2].map((operation) => host.lifecycle(operation));
    report.afterLifecycle = host.take().error;
    host.stop();
    postMessage(report);
} catch (error) {
    postMessage({ failed: String(error), stack: error.stack });
}
