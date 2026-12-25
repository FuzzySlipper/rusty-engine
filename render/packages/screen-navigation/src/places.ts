/** The things on a screen that a player can be at, and which of them lies next. */

export type Direction = 'up' | 'down' | 'left' | 'right';

const FOCUSABLE =
  'button:not(:disabled),select:not(:disabled),input:not(:disabled):not([type="hidden"]),textarea:not(:disabled),a[href],summary,[tabindex]:not([tabindex="-1"])';

/** Whether a player can be at `element` at all. */
export function focusable(element: HTMLElement): boolean {
  return element.matches(FOCUSABLE);
}

/** Everything under `root` a player can be at now, in the page's order: not what is hidden or folded away. */
export function reachable(root: HTMLElement): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(
    (element) => element.tabIndex >= 0 && drawn(element) && !element.closest('details:not([open]) > :not(summary)'),
  );
}

/** Whether it takes up room and is not made invisible. */
export function drawn(element: HTMLElement): boolean {
  return element.getClientRects().length > 0 && getComputedStyle(element).visibility !== 'hidden';
}

/** Sideways counts this many times what counts ahead, so that a thing in line comes before a nearer one beside it. */
const ASIDE = 3;

/**
 * The nearest of `items` in a direction, or null. One that begins past the
 * edge of `from` comes before one that only has its middle further on, so a
 * wide line below never answers for the button beside. What the spans share
 * sideways counts as in line, so from a wide line down is the first of the
 * buttons beneath it.
 */
export function nearest(from: HTMLElement, items: readonly HTMLElement[], direction: Direction): HTMLElement | null {
  const start = from.getBoundingClientRect();
  const vertical = direction === 'up' || direction === 'down';
  const forward = direction === 'down' || direction === 'right';
  const span = (box: DOMRect, along: boolean): [number, number] =>
    vertical === along ? [box.top, box.bottom] : [box.left, box.right];
  const middle = ([low, high]: [number, number]): number => (low + high) / 2;
  let best: { element: HTMLElement; clear: boolean; distance: number } | null = null;
  for (const element of items) {
    if (element === from) continue;
    const box = element.getBoundingClientRect();
    const [here, there] = [span(start, true), span(box, true)];
    const ahead = (middle(there) - middle(here)) * (forward ? 1 : -1);
    if (ahead <= 1) continue;
    const clear = forward ? there[0] >= here[1] - 1 : there[1] <= here[0] + 1;
    const [mine, its] = [span(start, false), span(box, false)];
    const aside = Math.max(0, its[0] - mine[1], mine[0] - its[1]);
    const distance = ahead + aside * ASIDE;
    if (best === null || (clear && !best.clear) || (clear === best.clear && distance < best.distance)) {
      best = { element, clear, distance };
    }
  }
  return best?.element ?? null;
}
