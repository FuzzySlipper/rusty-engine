// The page's sound worker: the mixer module (`src/lib.rs`), told what to
// play by the game worker (`../host/game.mjs`) and asked for blocks by the
// page's audio worklet (`../page/speaker.worklet.mjs`). It has nothing else
// to do, so a game worker that stalls (a scene opening) leaves no gap in
// what already plays.
import init, { Mixer } from './sound/rusty_web_sound.js';

const SAMPLE_RATE = 48_000;
/// The mixer's block: 10 ms.
const BLOCK_FRAMES = 480;
const BLOCK_MS = (BLOCK_FRAMES / SAMPLE_RATE) * 1_000;
/// A page that plays asks every few milliseconds; after this long without
/// being asked the mix goes back to the clock.
const UNASKED_MS = 200;
/// The most a late clock mixes at once. A hidden page's timers may come
/// once a second.
const MAX_BEHIND_MS = 2_000;
/// How long impact sounds are made at a time. After it the worker mixes for
/// as long as it took, so that a slow machine keeps its sound.
const MAKE_MS = 3;

/// What a check reads: blocks mixed, the longest a mix and a message from
/// the game took, and how often and for how long the page had no sound left
/// to play.
const readout = { blocks: 0, longestMixMs: 0, longestTellMs: 0, gaps: 0, gapFrames: 0 };
globalThis.rustySound = readout;

// A module that does not start is the page's to say (`speaker.mjs`).
const mixer = init().then(() => new Mixer(SAMPLE_RATE)).catch(reportError);

/// Runs `work` and keeps the longest time it took under `name`.
function timed(name, work) {
    const began = performance.now();
    const result = work();
    readout[name] = Math.max(readout[name], performance.now() - began);
    return result;
}

let game;
function mix(mixer, blocks) {
    const samples = timed('longestMixMs', () => mixer.mix(blocks * BLOCK_FRAMES));
    readout.blocks += blocks;
    const played = mixer.played();
    if (played.length) game?.postMessage(played, [played.buffer]);
    return samples;
}

/// Makes impact sounds that are not made yet, if it is time to.
let makeAfter = 0;
function make(mixer) {
    const began = performance.now();
    if (began < makeAfter) return;
    let now = began;
    while (now - began < MAKE_MS && mixer.make()) now = performance.now();
    makeAfter = now + (now - began);
}

// The mix follows the clock while no page plays it: before the first gesture,
// in a browser that refuses sound, and while the browser has the page's
// audio suspended. It is unheard then, but a sound ends when it would have,
// and the product is told so. `mixed` is the moment the mix has reached.
let mixed;
let playing = false;
function follow(mixer) {
    const now = performance.now();
    if (playing && now - mixed < UNASKED_MS) return;
    playing = false;
    mixed = Math.max(mixed, now - MAX_BEHIND_MS);
    const blocks = Math.floor((now - mixed) / BLOCK_MS);
    if (!blocks) return;
    mixed += blocks * BLOCK_MS;
    mix(mixer, blocks);
    make(mixer);
}

self.onmessage = async ({ data }) => {
    const loaded = await mixer;
    if (!loaded) return;
    if (data.game) {
        game = data.game;
        game.onmessage = ({ data: sounds }) => timed('longestTellMs', () => loaded.tell(new Uint8Array(sounds)));
        mixed = performance.now();
        setInterval(follow, BLOCK_MS, loaded);
    }
    if (data.speaker) {
        data.speaker.onmessage = ({ data: asked }) => {
            if (asked.gaps && !readout.gaps) console.warn('The mix came too late to play without a gap.');
            readout.gaps = asked.gaps;
            readout.gapFrames = asked.gapFrames;
            const samples = mix(loaded, asked.blocks);
            [playing, mixed] = [true, performance.now()];
            data.speaker.postMessage(samples, [samples.buffer]);
            make(loaded);
        };
    }
};
