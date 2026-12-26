/**
 * The world the runtime renders, shown on the Engine canvas.
 *
 * The runtime renders the world with wgpu. With `stream` this view pulls the
 * frames it draws, one request per frame, and paints them on the canvas under
 * the product UI. A frame a video clip covers is shown above the product UI.
 * With `window` the desktop shell presents the world to its native window
 * under this page, so the canvas stays transparent. Either way the canvas
 * stays the application's focus, pointer-lock and input target, and this view
 * runs the one page cadence the application samples input on. A streamed
 * view also plays the sound the runtime mixes for its viewers
 * (`audio-stream.ts`).
 *
 * Several pages may watch one stream (a person's tab, a capture, the page
 * `rusty dev --headless` keeps open), and the runtime draws at one size. A
 * page states its size only when it attaches, resizes or regains focus (a
 * replaced runtime reloads the page); its other requests keep the size
 * drawn. So the page that did so last owns the size, and pages of
 * different shapes do not take turns resizing every frame.
 *
 * Wire format: `rust/crates/product-host/src/frames.rs`, whose header
 * layout is emitted as `FRAME_STREAM_HEADER`.
 */
import { mountRustyApplicationAudioStream } from './audio-stream.js';
import {
  FRAME_SHOWN_PATH,
  FRAME_STREAM_HEADER,
  FRAME_STREAM_PATH,
  type ProductHostRenderOutput,
} from './generated/contracts.js';

/** Above the product UI while a video clip covers the frame. */
const VIDEO_Z_INDEX = '1000';
const RETRY_DELAY_MS = 500;
/** The runtime draws no more frames (its graphics card is gone); the answer says why. */
const FRAMES_ENDED = 410;

export interface RustyApplicationStreamedFrame {
  readonly sequence: number;
  readonly step: number;
  /** The latest update the frame shows, numbered as in the projections. */
  readonly update: number;
  readonly width: number;
  readonly height: number;
  readonly format: number;
  readonly held: boolean;
  readonly video: boolean;
  readonly payload: Uint8Array;
}

/** Parses one `RSF1` frame: its header, then its payload. */
export function parseRustyApplicationStreamedFrame(bytes: Uint8Array): RustyApplicationStreamedFrame {
  const header = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const { offsets, flags } = FRAME_STREAM_HEADER;
  if (bytes.byteLength < FRAME_STREAM_HEADER.bytes || header.getUint32(0, true) !== FRAME_STREAM_HEADER.magic) {
    throw new Error('frame response is not an RSF1 frame');
  }
  const headerBytes = header.getUint32(offsets.headerBytes, true);
  const frameFlags = header.getUint8(offsets.flags);
  return {
    sequence: Number(header.getBigUint64(offsets.sequence, true)),
    step: Number(header.getBigUint64(offsets.step, true)),
    update: Number(header.getBigUint64(offsets.update, true)),
    width: header.getUint32(offsets.width, true),
    height: header.getUint32(offsets.height, true),
    format: header.getUint8(offsets.format),
    held: (frameFlags & flags.held) !== 0,
    video: (frameFlags & flags.video) !== 0,
    payload: bytes.subarray(headerBytes, headerBytes + header.getUint32(offsets.payloadBytes, true)),
  };
}

async function decodeFrame(frame: RustyApplicationStreamedFrame): Promise<ImageBitmap> {
  if (frame.format === FRAME_STREAM_HEADER.formats.jpeg) {
    return createImageBitmap(new Blob([frame.payload as Uint8Array<ArrayBuffer>], { type: 'image/jpeg' }));
  }
  if (frame.format === FRAME_STREAM_HEADER.formats.rgba8) {
    const pixels = new Uint8ClampedArray(frame.payload.buffer as ArrayBuffer, frame.payload.byteOffset, frame.payload.byteLength);
    return createImageBitmap(new ImageData(pixels, frame.width, frame.height));
  }
  throw new Error(`frame stream sent unknown format ${frame.format}`);
}

/** Where a viewer's frame pulls stand: the newest frame shown, and the next cursor to ask after. */
export interface RustyApplicationFrameCursor {
  readonly newest: number;
  readonly nextAfter: number;
}

/**
 * The cursor after a request for frames after `after` answered with frame
 * `sequence`, and whether to show it. A frame never numbers at or below the
 * cursor it answers unless the runtime restarted its numbering (`rusty dev`
 * replaced it), so the viewer starts over from that frame instead of waiting
 * for the old runtime's sequence. With two requests outstanding, an older
 * frame that arrives late is not shown.
 */
export function advanceRustyApplicationFrameCursor(
  cursor: RustyApplicationFrameCursor,
  after: number,
  sequence: number,
): RustyApplicationFrameCursor & { readonly show: boolean } {
  const { newest, nextAfter } = sequence <= after ? { newest: 0, nextAfter: 0 } : cursor;
  const show = sequence > newest;
  const shown = show ? sequence : newest;
  return { show, newest: shown, nextAfter: Math.max(nextAfter + 1, shown) };
}

/** Who waits for a picture of which update. */
export interface RustyApplicationPictureWaits {
  /** Resolves once a picture of `update`, or a later one, is on screen. */
  readonly shown: (update: number) => Promise<void>;
  /** A picture that shows everything up to `update` is on screen; `Infinity` when none will follow. */
  readonly show: (update: number) => void;
}

/**
 * The pictures of a page, by update. With `ask`, no picture reaches the page
 * itself and it asks for the updates waited for, one at a time and lowest
 * first: `ask` answers whether a picture of one is on screen, after waiting
 * a while for it.
 */
export function createRustyApplicationPictureWaits(
  ask?: (update: number) => Promise<boolean>,
): RustyApplicationPictureWaits {
  let latest = 0;
  let asking = false;
  const waiting = new Set<{ readonly update: number; readonly resolve: () => void }>();
  const show = (update: number): void => {
    latest = update;
    for (const wait of [...waiting]) {
      if (wait.update > update) continue;
      waiting.delete(wait);
      wait.resolve();
    }
  };
  const askOn = async (answer: (update: number) => Promise<boolean>): Promise<void> => {
    if (asking) return;
    asking = true;
    while (waiting.size > 0) {
      const next = Math.min(...[...waiting].map((wait) => wait.update));
      if (await answer(next)) show(Math.max(latest, next));
    }
    asking = false;
  };
  return {
    show,
    shown: (update) => new Promise<void>((resolve) => {
      if (update <= latest) {
        resolve();
        return;
      }
      waiting.add({ update, resolve });
      if (ask !== undefined) void askOn(ask);
    }),
  };
}

export interface RustyApplicationFrameView {
  /** Resolves once a picture of `update`, or a later one, is on screen. */
  readonly shown: (update: number) => Promise<void>;
  readonly dispose: () => void;
}

/**
 * Starts showing `output` on `canvas` and calls `onCadence` on every
 * animation frame until disposed.
 */
export function mountRustyApplicationFrameView(
  canvas: HTMLCanvasElement,
  output: ProductHostRenderOutput,
  onCadence: (timeMs: number) => void,
): RustyApplicationFrameView {
  const document = canvas.ownerDocument;
  const window = document.defaultView;
  if (window === null) throw new Error('the frame view needs a window');
  const streamed = output === 'stream';
  const restingZIndex = canvas.style.zIndex;
  const context = streamed ? canvas.getContext('2d', { alpha: false }) : null;
  if (streamed && context === null) throw new Error('the streaming view needs a 2D canvas context');
  let latest: ImageBitmap | null = null;
  let pending: RustyApplicationStreamedFrame | null = null;
  let decoding = false;
  let animationFrame: number | null = null;
  let disposed = false;
  const pulling = new AbortController();
  // The desktop window draws under this page, so the page asks the host what
  // the window shows, only while its UI waits for a picture.
  const pictures = createRustyApplicationPictureWaits(streamed ? undefined : async (update) => {
    try {
      const response = await fetch(`${FRAME_SHOWN_PATH}?update=${update}`, {
        cache: 'no-store',
        signal: pulling.signal,
      });
      if (!response.ok) throw new Error(`picture request refused: HTTP ${response.status}`);
      return await response.json() as boolean;
    } catch {
      // A page that is going waits for no picture.
      if (pulling.signal.aborted) return new Promise<boolean>(() => undefined);
      await new Promise((resolve) => setTimeout(resolve, RETRY_DELAY_MS));
      return false;
    }
  });
  // The size query this page last stated; null states it on the next request.
  let stated: string | null = null;
  const claimSize = (): void => {
    if (document.visibilityState === 'visible') stated = null;
  };

  // One frame pixel per device pixel, so the world stays sharp on a HiDPI
  // display; the CSS width in each request gives the runtime the ratio.
  const backingSize = (): [number, number] => {
    const ratio = window.devicePixelRatio || 1;
    return [
      Math.max(1, Math.round(canvas.clientWidth * ratio)),
      Math.max(1, Math.round(canvas.clientHeight * ratio)),
    ];
  };

  const showFrame = (frame: RustyApplicationStreamedFrame, bitmap: ImageBitmap): void => {
    latest?.close();
    latest = bitmap;
    // The harness can correlate a screenshot with the step it shows.
    canvas.dataset['rustyFrameSequence'] = String(frame.sequence);
    canvas.dataset['rustyFrameStep'] = String(frame.step);
    canvas.dataset['rustyFrameHeld'] = frame.held ? 'true' : 'false';
    canvas.dataset['rustyFrameVideo'] = frame.video ? 'true' : 'false';
    canvas.style.zIndex = frame.video ? VIDEO_Z_INDEX : restingZIndex;
    context?.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    pictures.show(frame.update);
  };

  // Over the last picture and the product UI: the game goes on, unseen.
  let ended: HTMLElement | null = null;
  const tellEnd = (why: string): void => {
    if (ended !== null || disposed) return;
    ended = document.createElement('p');
    ended.dataset['rustyFramesEnded'] = '';
    ended.setAttribute('role', 'alert');
    ended.style.cssText =
      `background:#1b0b0d;color:#ffe8e8;font:16px system-ui;left:0;margin:0;padding:1.5rem 2rem;position:absolute;right:0;top:0;z-index:${VIDEO_Z_INDEX};`;
    ended.textContent = `The picture has stopped: ${why}`;
    canvas.after(ended);
    pictures.show(Infinity);
  };

  // Decode only the newest frame; frames that arrive meanwhile replace it.
  const decodeLatest = (): void => {
    if (decoding || pending === null || disposed) return;
    const frame = pending;
    pending = null;
    decoding = true;
    void decodeFrame(frame).then((bitmap) => {
      if (disposed) bitmap.close();
      else showFrame(frame, bitmap);
    }, () => undefined).finally(() => {
      decoding = false;
      decodeLatest();
    });
  };

  // Frames are pulled, never pushed, so a slow page skips frames instead of
  // queueing them in socket buffers. Two requests are outstanding: one takes
  // the next frame and the other already waits for the frame after it, so a
  // request's setup is never between a frame being drawn and its display.
  const pull = (): void => {
    let cursor: RustyApplicationFrameCursor = { newest: 0, nextAfter: 0 };
    const ask = async (after: number): Promise<void> => {
      while (!pulling.signal.aborted) {
        const [width, height] = backingSize();
        // The CSS width gives the runtime this page's pixel ratio, so labels
        // and pixel-sized sprites keep their CSS size in the frame.
        const cssWidth = Math.max(1, Math.round(canvas.clientWidth));
        const size = `&width=${width}&height=${height}&cssWidth=${cssWidth}`;
        const states = size !== stated;
        stated = size;
        try {
          const response = await fetch(
            `${FRAME_STREAM_PATH}?after=${after}${states ? size : ''}`,
            { cache: 'no-store', signal: pulling.signal },
          );
          if (response.status === 204) {
            // No newer frame within the wait. Reading the empty body finishes
            // the request; left unread, Chromium reports it as aborted.
            await response.arrayBuffer();
            continue;
          }
          if (response.status === FRAMES_ENDED) {
            const answer = await response.json() as { readonly error: { readonly diagnostic: string } };
            tellEnd(answer.error.diagnostic);
            pulling.abort();
            return;
          }
          if (!response.ok) throw new Error(`frame request refused: HTTP ${response.status}`);
          const frame = parseRustyApplicationStreamedFrame(new Uint8Array(await response.arrayBuffer()));
          const advanced = advanceRustyApplicationFrameCursor(cursor, after, frame.sequence);
          cursor = { newest: advanced.newest, nextAfter: advanced.nextAfter };
          if (advanced.show) {
            pending = frame;
            decodeLatest();
          }
          void ask(cursor.nextAfter);
          return;
        } catch {
          if (pulling.signal.aborted) return;
          stated = null;
          await new Promise((resolve) => setTimeout(resolve, RETRY_DELAY_MS));
        }
      }
    };
    void ask(0);
    void ask(0);
  };

  // The canvas backs its CSS size; the next request asks for that size.
  const resize = (): void => {
    const [width, height] = backingSize();
    if (canvas.width === width && canvas.height === height) return;
    canvas.width = width;
    canvas.height = height;
    if (latest !== null) context?.drawImage(latest, 0, 0, width, height);
  };
  const resizeObserver = streamed ? new ResizeObserver(resize) : null;
  resizeObserver?.observe(canvas);

  const onAnimationFrame = (timeMs: number): void => {
    animationFrame = null;
    if (disposed) return;
    // A pixel-ratio change (another monitor, browser zoom) need not resize.
    if (streamed) resize();
    onCadence(timeMs);
    animationFrame = window.requestAnimationFrame(onAnimationFrame);
  };

  const audio = streamed ? mountRustyApplicationAudioStream(window) : null;
  if (streamed) {
    resize();
    window.addEventListener('focus', claimSize);
    document.addEventListener('visibilitychange', claimSize);
    pull();
  }
  animationFrame = window.requestAnimationFrame(onAnimationFrame);

  return Object.freeze({
    shown: pictures.shown,
    dispose: () => {
      if (disposed) return;
      disposed = true;
      pulling.abort();
      audio?.dispose();
      if (animationFrame !== null) window.cancelAnimationFrame(animationFrame);
      animationFrame = null;
      resizeObserver?.disconnect();
      window.removeEventListener('focus', claimSize);
      document.removeEventListener('visibilitychange', claimSize);
      canvas.style.zIndex = restingZIndex;
      ended?.remove();
      latest?.close();
      latest = null;
    },
  });
}
