// The browser driver as a page's worker calls it: the product module's
// exports (`src/exports.rs`, `src/renderer.rs`) over the module's memory,
// and the link that carries its renderer messages to the renderer module.
// Both modules run in the one worker, so every call here is synchronous.

/// `observe`'s answer for a product that is no longer observed: it faulted
/// or was shut down, and nothing changes until the page calls it.
export const STANDS = 2;

/// The driver of a started .NET runtime (`dotnet.create()`).
export function driver(runtime) {
    const module = runtime.Module;
    const heap = () => runtime.localHeapViewU8();
    const text = new TextDecoder();
    const encoder = new TextEncoder();
    const out = module._malloc(16);
    const answer = () => {
        const view = new DataView(heap().buffer);
        return [view.getUint32(out, true), view.getUint32(out + 4, true)];
    };
    const passing = (bytes, call) => {
        const at = module._malloc(bytes.length);
        heap().set(bytes, at);
        try {
            return call(at, bytes.length);
        } finally {
            module._free(at);
        }
    };
    return {
        /// Creates the product the module named, and attaches the page.
        start: () => module._rusty_web_start(),
        /// What the product's renderer starts from (`Scene.start`); after
        /// `persistence`.
        rendererOptions() {
            if (!module._rusty_web_renderer_options(out, out + 4)) return undefined;
            const [at, length] = answer();
            return heap().slice(at, at + length);
        },
        /// Keeps the product's saves under a directory of the module's file
        /// system (`mountSaves` in `saves.mjs`), which the browser may not
        /// let it write (`lasting`); before `rendererOptions`.
        /// Resolves the product's relative container paths under a
        /// directory of the module's file system; before `start`.
        installedContent: (directory) => passing(encoder.encode(directory), (at, length) => module._rusty_web_installed_content(at, length)),
        persistence: (root, lasting) => passing(encoder.encode(root), (at, length) => module._rusty_web_persistence(at, length, lasting ? 1 : 0)),
        /// One observation of the page's clock. What it does is the
        /// product module's to say, from the runtime's state: it advances a
        /// running product, hands a paused one what its UI sent, and
        /// answers `STANDS` for one it leaves alone.
        observe: (ms) => module._rusty_web_observe(ms),
        lifecycle: (operation) => module._rusty_web_lifecycle(operation),
        /// Runs one debug command after the queued input; its answer is the
        /// last `debug` receipt of the next take.
        debug: (command) => passing(encoder.encode(command), (at, length) => module._rusty_web_debug(at, length)),
        /// How the page presents the product (`ProductHostPresentationReport`).
        presentation: (report) => passing(encoder.encode(JSON.stringify(report)), (at, length) => module._rusty_web_presentation(at, length)),
        input: (events) => passing(encoder.encode(JSON.stringify(events)), (at, length) => module._rusty_web_input(at, length)),
        /// The options menu's change, as its request's body. What of it is
        /// the renderer's has it once the next `deliver` hands it over.
        changePlayerOptions: (change) => passing(encoder.encode(change), (at, length) => module._rusty_web_player_options_change(at, length)),
        /// What the options menu shows, as JSON, as of the last report.
        playerOptions() {
            if (!module._rusty_web_player_options(out, out + 4)) return undefined;
            const [at, length] = answer();
            return text.decode(heap().slice(at, at + length));
        },
        /// The player's change of a video option, as the panel's request
        /// body. The renderer has it once the next `deliver` hands it over.
        changeVideoOptions: (change) => passing(encoder.encode(change), (at, length) => module._rusty_web_video_options_change(at, length)),
        /// The video options catalogue as JSON, as of the last report.
        videoOptions() {
            if (!module._rusty_web_video_options(out, out + 4)) return undefined;
            const [at, length] = answer();
            return text.decode(heap().slice(at, at + length));
        },
        take() {
            module._rusty_web_take(out, out + 4);
            const [at, length] = answer();
            // Copied before decoding: the module's memory may be shared.
            return JSON.parse(text.decode(heap().slice(at, at + length)));
        },
        /// An image or font the product granted its UI, by the ID its URL
        /// ends with: what it is served as, and a copy of its bytes.
        uiFile(id) {
            const found = passing(encoder.encode(id), (at, length) => module._rusty_web_ui_file(at, length, out, out + 4, out + 8, out + 12));
            if (!found) return undefined;
            const view = new DataView(heap().buffer);
            const [type, typeLength, at, length] = [0, 4, 8, 12].map((offset) => view.getUint32(out + offset, true));
            return { type: text.decode(heap().slice(type, type + typeLength)), bytes: heap().slice(at, at + length) };
        },
        stop: () => module._rusty_web_stop(),
        /// The next message for the renderer as a view of the module's
        /// memory, good until the next call; undefined when there is none.
        nextRendererMessage() {
            if (!module._rusty_web_renderer_take(out, out + 4)) return undefined;
            const [at, length] = answer();
            return heap().subarray(at, at + length);
        },
        /// A held resource's bytes as a view of the module's memory.
        resource(held, identity) {
            const found = passing(encoder.encode(identity), (at, length) => module._rusty_web_renderer_resource(held, at, length, out, out + 4));
            if (!found) return undefined;
            const [at, length] = answer();
            return heap().subarray(at, at + length);
        },
        release: (held) => module._rusty_web_renderer_release(held),
        /// What the product's calls told the sound module since the last
        /// take, copied out; undefined when that is nothing.
        sounds() {
            if (!module._rusty_web_sound_take(out, out + 4)) return undefined;
            const [at, length] = answer();
            return heap().slice(at, at + length);
        },
        soundReport: (bytes) => (bytes.length === 0 ? module._rusty_web_sound_report(0, 0) : passing(bytes, (at, length) => module._rusty_web_sound_report(at, length))),
        rendererReport: (bytes) => (bytes.length === 0 ? module._rusty_web_renderer_report(0, 0) : passing(bytes, (at, length) => module._rusty_web_renderer_report(at, length))),
    };
}

/// Puts a container the page was given (`bytes`) at `name` in `directory`
/// of the module's file system `files`, where the product's relative
/// container paths resolve, as a desktop install does: written beside it
/// and renamed into place whole, so a product never opens half of one, and
/// one it has open is replaced, never rewritten.
export function install(files, directory, name, bytes) {
    if (name === '' || name.includes('/') || name.startsWith('.')) throw new Error(`a container cannot be installed as '${name}'`);
    files.mkdirTree(directory);
    const part = `${directory}/.${name}.part`;
    files.writeFile(part, bytes, { canOwn: true });
    files.rename(part, `${directory}/${name}`);
}

/// Where a container named by `url` comes from, resolved against the page
/// (`page`, a URL): only the page's own site, so a link cannot hand the
/// product content from another one.
export function containerLocation(url, page) {
    const location = new URL(url, page);
    if (location.origin !== new URL(page).origin) throw new Error(`the container ${location} could not be fetched: it is not on the page's site`);
    return location;
}

/// Joins a driver to a renderer module's `Scene`. Call `report` before
/// `start` and before each driver call, and `deliver` after each.
export function link(host, scene) {
    const totals = { messages: 0, bytes: 0, deliverMs: 0, resources: 0, resourceBytes: 0 };
    // The renderer module reads a call's resources through these when its
    // scene applies the call, and says when it has.
    globalThis.rustyHost = {
        resource(held, identity) {
            const bytes = host.resource(held, identity);
            if (bytes) {
                totals.resources += 1;
                totals.resourceBytes += bytes.length;
            }
            return bytes;
        },
        release: host.release,
    };
    return {
        totals,
        /// Tells the product module what the renderer observed.
        report: () => host.rendererReport(scene.report()),
        /// Hands the renderer every message the driver's calls queued.
        deliver() {
            const began = performance.now();
            for (let message = host.nextRendererMessage(); message; message = host.nextRendererMessage()) {
                totals.messages += 1;
                totals.bytes += message.length;
                scene.message(message);
            }
            totals.deliverMs += performance.now() - began;
        },
    };
}

/// Joins a driver to the page's sound worker too (`../sound/sound.mjs`),
/// through `port`: the same link, carrying what is to be played ahead of
/// what is to be drawn, which may take long to apply.
export function linkSound(host, port, renderer) {
    const played = [];
    port.onmessage = ({ data }) => played.push(data);
    // The first report attaches the sound module, as the renderer's does.
    host.soundReport([]);
    return {
        ...renderer,
        report() {
            for (const bytes of played.splice(0)) host.soundReport(bytes);
            renderer.report();
        },
        deliver() {
            const sounds = host.sounds();
            if (sounds) port.postMessage(sounds, [sounds.buffer]);
            renderer.deliver();
        },
    };
}

/// The page's frame loop: each animation frame observes the page's clock,
/// hands the renderer what the product's calls committed, and draws.
///
/// The loop opens with the product as attaching left it. It draws that
/// first frame once the opening scene's new objects are prepared
/// (`Scene.prepared`: a browser compiles a new object's pipelines off its
/// queue, and the object draws nothing until they are in), and then waits
/// for the renderer to say the GPU has finished it (`Scene.finished`):
/// seconds on a first visit. `shown` is first called then, with
/// everything taken so far (the page's baseline) and that frame, and may
/// answer a promise: a page that covers the frame until its UI is ready
/// resolves it when its player sees the frame. Nothing is observed and
/// nothing more is drawn until then. The page's clock starts there, so no
/// gameplay time passes unseen.
///
/// After that `shown` is called once for each frame drawn, in the task
/// that drew it, with everything taken since the frame before, oldest
/// first, and the frame (`Scene.draw`'s answer). The browser takes the
/// canvas when that task ends, so what a page shows of the product is
/// handed to it with the frame of the same step: never a step's outputs
/// without its world, and no new world over the outputs of an older step.
///
/// No frame is submitted while the GPU has not finished the one before (a
/// frame that first uses a pipeline takes long, and a draw behind it would
/// block), and a draw may be skipped (a surface that has to be
/// reconfigured). Once open, the product goes on being observed meanwhile;
/// the page keeps the frame and the outputs it has, and the next frame
/// drawn brings every step since at once.
///
/// A product that stands (`STANDS`: it faulted or was shut down) is drawn
/// and handed over once more, and then the loop rests: no animation frame
/// is asked for, and the page keeps the picture and the outputs it has. A
/// call that may change what is shown wakes it for a frame (`take`, `wake`),
/// and it goes on from there if the product is observed again (a resume).
/// The page's clock runs through the rest, as through a pause: what a
/// product owes of it is the runtime's to say, and a resumed one owes none.
///
/// After a lost graphics device draws are skipped until there is another,
/// and then until the scene handed over for it is prepared, as before the
/// first frame. It is drawn on the canvas `another` promises, when given:
/// Chromium shows one frame of a canvas whose GPU process died, and then
/// gives its worker no animation frame (https://issues.chromium.org/40191737).
///
/// A frame that throws, or a draw that says no other device came, ends the
/// loop: the reason goes to the console and to `failed`. Returns `stop`,
/// `wake`, and `take`: the driver's take for a caller outside the loop (a
/// lifecycle call), whose outputs go with the next frame like the loop's.
export function run(host, scene, renderer, shown, failed, another) {
    let [first, drawing, opening, stopped, resting] = [undefined, false, true, false, false];
    // What was taken since the last frame handed over, oldest first.
    const waiting = [];
    const take = () => {
        const taken = host.take();
        waiting.push(taken);
        return taken;
    };
    const fail = (error) => {
        if (stopped) return;
        stopped = true;
        // A text is for the player as it is.
        const diagnostic = typeof error === 'string' ? error : `the frame loop stopped: ${error?.message ?? error}`;
        console.error(diagnostic);
        failed?.(diagnostic);
    };
    // What came of a draw that drew nothing, for the next to go on from.
    const skipped = (drawn) => {
        drawing = false;
        if (drawn.gone) return fail(drawn.gone);
        if (!drawn.replaced) return;
        drawing = true;
        Promise.resolve(another?.()).then((canvas) => {
            scene.drawOn(canvas);
            return scene.prepared();
        }).then(() => {
            drawing = false;
        }).catch(fail);
    };
    // Draws the first frame and, once the GPU has finished it, hands the
    // page its baseline. A skipped draw is tried again at the next frame.
    const open = () => {
        const drawn = JSON.parse(scene.draw());
        if (drawn.skipped !== undefined) return skipped(drawn);
        scene.finished().then(async () => {
            if (!stopped) await shown(waiting.splice(0), drawn);
            [drawing, opening] = [false, false];
        }).catch(fail);
    };
    const frame = (now) => {
        if (stopped) return;
        // The product stands, and this frame handed the page what it left.
        let [stands, handed] = [false, false];
        try {
            // The first frame is being finished or shown: the product
            // stands.
            if (!(opening && drawing)) {
                renderer.report();
                if (!opening) {
                    first ??= now;
                    stands = host.observe(now - first) === STANDS;
                }
                take();
                renderer.deliver();
            }
            if (!drawing && opening) {
                drawing = true;
                scene.prepared().then(() => {
                    if (!stopped) open();
                }).catch(fail);
            } else if (!drawing) {
                const drawn = JSON.parse(scene.draw());
                if (drawn.skipped === undefined) {
                    drawing = true;
                    shown(waiting.splice(0), drawn);
                    handed = true;
                    scene.finished().then(() => {
                        drawing = false;
                    }).catch(fail);
                } else {
                    skipped(drawn);
                }
            }
        } catch (error) {
            return fail(error);
        }
        if (stands && handed) resting = true;
        else if (!stopped) requestAnimationFrame(frame);
    };
    const wake = () => {
        if (!resting || stopped) return;
        resting = false;
        requestAnimationFrame(frame);
    };
    requestAnimationFrame(frame);
    return {
        take() {
            const taken = take();
            wake();
            return taken;
        },
        wake,
        stop() {
            stopped = true;
        },
    };
}
