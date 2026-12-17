// Plays the sound worker's mix (`../sound/sound.mjs`) in the audio thread.
// It asks for a block whenever fewer than `#ahead` are here or asked for, so
// the mix is never further ahead of what is heard than that. A worker that
// was late leaves a gap, and the next block plays where the mix had got to.
const BLOCK_FRAMES = 480;
/// What a sound waits before it is heard, and how late the sound worker may
/// answer: 60 ms. A machine that kept the worker from its turn for longer
/// does so again, so each gap adds a block, up to 120 ms.
const AHEAD_BLOCKS = 6;
const MAX_AHEAD_BLOCKS = 12;

class RustySpeaker extends AudioWorkletProcessor {
    // Interleaved stereo, oldest first, and the next frame to play of the
    // first.
    #waiting = [];
    #next = 0;
    #frames = 0;
    #asked = 0;
    #ahead = AHEAD_BLOCKS;
    // Nothing has been missed until something has played.
    #playing = false;
    #gaps = 0;
    #gapFrames = 0;
    #worker;

    constructor() {
        super();
        this.port.onmessage = ({ data }) => {
            this.#worker = data;
            this.#worker.onmessage = ({ data: samples }) => {
                this.#waiting.push(samples);
                this.#frames += samples.length / 2;
                this.#asked -= samples.length / 2;
            };
        };
    }

    process(_inputs, [[left, right]]) {
        let filled = 0;
        while (filled < left.length && this.#waiting.length) {
            const samples = this.#waiting[0];
            const frames = Math.min(left.length - filled, samples.length / 2 - this.#next);
            for (let frame = 0; frame < frames; frame += 1) {
                left[filled + frame] = samples[(this.#next + frame) * 2];
                right[filled + frame] = samples[(this.#next + frame) * 2 + 1];
            }
            filled += frames;
            this.#next += frames;
            this.#frames -= frames;
            if (this.#next === samples.length / 2) {
                this.#waiting.shift();
                this.#next = 0;
            }
        }
        // The output starts silent, so what was not filled is a gap.
        if (filled < left.length && (this.#playing || this.#gaps)) {
            if (this.#playing || filled) {
                this.#gaps += 1;
                this.#ahead = Math.min(this.#ahead + 1, MAX_AHEAD_BLOCKS);
            }
            this.#gapFrames += left.length - filled;
        }
        this.#playing = filled === left.length;
        const blocks = this.#ahead - Math.ceil((this.#frames + this.#asked) / BLOCK_FRAMES);
        if (this.#worker && blocks > 0) {
            this.#asked += blocks * BLOCK_FRAMES;
            this.#worker.postMessage({ blocks, gaps: this.#gaps, gapFrames: this.#gapFrames });
        }
        return true;
    }
}

registerProcessor('rusty-speaker', RustySpeaker);
