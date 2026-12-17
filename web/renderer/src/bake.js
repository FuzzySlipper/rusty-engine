// The worker that bakes indirect light, from both sides: what the renderer
// module calls (`bake.rs`), and the worker itself, which runs this same file
// with an instance of the same module. `wasm-bindgen` puts it in the package.
const NAME = 'rusty-indirect-light';

const workers = new Map();
let made = 0;

export function startBake() {
    const worker = new Worker(import.meta.url, { type: 'module', name: NAME });
    const baked = [];
    worker.onmessage = ({ data }) => baked.push(data);
    worker.onerror = (event) => console.error(`The indirect light volume does not bake: ${event.message ?? 'its worker did not start'}`);
    made += 1;
    workers.set(made, { worker, baked });
    return made;
}

export function sendBake(number, words) {
    const message = words.slice();
    workers.get(number).worker.postMessage(message, [message.buffer]);
}

export const takeBake = (number) => workers.get(number).baked.shift();

export function endBake(number) {
    workers.get(number).worker.terminate();
    workers.delete(number);
}

// The module imports this file, so nothing here may wait for the module
// while the file itself loads.
async function serve() {
    const told = [];
    // Between two bricks the worker takes the messages that came meanwhile.
    const turn = new MessageChannel();
    let baker;
    let baking = false;
    const run = () => {
        for (const message of told.splice(0)) baker.tell(message);
        const baked = baker.step();
        baking = baked !== undefined;
        if (!baking) return;
        self.postMessage(baked, [baked.buffer]);
        turn.port2.postMessage(undefined);
    };
    turn.port1.onmessage = run;
    self.onmessage = ({ data }) => {
        told.push(data);
        if (baker && !baking) run();
    };
    // Where `wasm-bindgen` puts the module from this file.
    const module = await import('../../../rusty_web_renderer.js');
    await module.default();
    baker = new module.IndirectLightBaker();
    run();
}

if (globalThis.name === NAME) serve();
