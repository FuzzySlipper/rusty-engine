// The page's side of a product's sound: it starts the sound worker
// (`../sound/sound.mjs`) and plays the worker's mix from the first gesture
// on, which is when a browser allows it. A browser that refuses leaves the
// game playing in silence.

const SAMPLE_RATE = 48_000;

/// Starts the sound worker. Answers the port the game worker tells it what
/// to play through.
export function startSound() {
    let refused = false;
    const refuse = (reason) => {
        if (!refused) console.warn(`This page plays no sound: ${reason?.message ?? reason}`);
        refused = true;
    };
    const game = new MessageChannel();
    let worker;
    try {
        worker = new Worker(new URL('./sound.mjs', import.meta.url), { type: 'module' });
    } catch (reason) {
        // Nobody hears what the game tells, as when the mixer has failed.
        game.port1.close();
        refuse(reason);
        return game.port2;
    }
    worker.onerror = (event) => {
        event.preventDefault();
        // A mixer that failed once fails at every call after.
        worker.terminate();
        refuse(event.message ?? 'its sound worker did not start');
    };
    worker.postMessage({ game: game.port1 }, [game.port1]);

    let context;
    const start = async () => {
        context = new AudioContext({ latencyHint: 'interactive', sampleRate: SAMPLE_RATE });
        context.onerror = () => refuse('the audio device failed');
        await context.audioWorklet.addModule(new URL('./speaker.worklet.mjs', import.meta.url));
        const node = new AudioWorkletNode(context, 'rusty-speaker', { numberOfInputs: 0, outputChannelCount: [2] });
        node.connect(context.destination);
        const speaker = new MessageChannel();
        node.port.postMessage(speaker.port1, [speaker.port1]);
        worker.postMessage({ speaker: speaker.port2 }, [speaker.port2]);
    };
    // A gesture also resumes a context the browser suspended.
    const play = () => {
        if (refused) return;
        (context ? context.resume() : start()).catch(refuse);
    };
    for (const gesture of ['pointerdown', 'keydown']) document.addEventListener(gesture, play, { capture: true });
    return game.port2;
}
