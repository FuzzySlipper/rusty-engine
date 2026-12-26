/** Each canvas's request the browser hasn't answered, with the wish it serves. */
const pending = new WeakMap<HTMLCanvasElement, { wanted: () => boolean }>();

/**
 * Requests pointer lock on the canvas and releases it again if the browser
 * grants the request after `wanted` stops holding.
 *
 * The browser grants pointer lock asynchronously. Between `focusGameplay` and
 * the grant the host can enter interface mode, close or dispose; releasing an
 * already-held lock at that moment finds nothing to release, so the late grant
 * is reconciled here against the host's current wish.
 *
 * While a request is pending, another call only replaces its wish. Chromium
 * can answer a second request for one click with a lock change that names no
 * element, which reads as Escape.
 */
export function requestPointerLockWhile(canvas: HTMLCanvasElement, wanted: () => boolean): void {
  const asked = pending.get(canvas);
  if (asked !== undefined) {
    asked.wanted = wanted;
    return;
  }
  let request: Promise<void> | undefined;
  try {
    request = canvas.requestPointerLock() as Promise<void> | undefined;
  } catch {
    // Pointer lock can be rejected by host policy or a missing user gesture.
    return;
  }
  // The desktop shell grants within the call.
  if (request === undefined || canvas.ownerDocument.pointerLockElement === canvas) return;
  const wish = { wanted };
  pending.set(canvas, wish);
  void request.then(
    () => {
      pending.delete(canvas);
      const document = canvas.ownerDocument;
      if (!wish.wanted() && document.pointerLockElement === canvas) document.exitPointerLock();
    },
    () => {
      pending.delete(canvas);
    },
  );
}
