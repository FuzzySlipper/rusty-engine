/**
 * Moving round the screens of a game's UI with the keyboard and a controller,
 * once for the Engine's options menu, shared screens and a game's own.
 *
 * Every screen registers here while it is part of the page. The topmost open
 * one has all the keys: a direction goes to the nearest thing that way, one
 * key presses it, one goes back, two step through the tabs and two turn the
 * page. The focused element is always the place the player is at.
 */
import type {
  RustyApplicationInterfaceInputObservation,
  RustyApplicationUiContext,
} from '@rusty-engine/application-host';

import { drawn, focusable, nearest, reachable, type Direction } from './places.js';

export { reachable, type Direction } from './places.js';

/** What the player last used, for a prompt to name its keys. */
export type InputDevice = 'pointer' | 'keys' | 'controller';

export interface Screen {
  /** For diagnostics; also the root's `data-rusty-screen`. */
  readonly name: string;
  readonly root: HTMLElement;
  /** A higher screen lies over a lower one; of equals, the later one does. 0 when omitted. */
  readonly layer?: number;
  /** Whether it is open now; always, while registered, when omitted. */
  isOpen?(): boolean;
  /** Escape, or a controller's B. Without it the screen has to be answered another way. */
  back?(): void;
  /** `[` and `]`, or a controller's shoulder buttons. */
  tab?(step: -1 | 1): void;
  /** Page Up and Down, or a controller's triggers. The part around the player scrolls when omitted. */
  page?(step: -1 | 1): void;
  /** A controller button that does none of this, such as X or Y. */
  button?(button: string): void;
  /** What turning a page does here now, such as "Zoom"; "Page" when omitted, null when nothing. */
  pageHint?(): string | null;
  /** Where the player is when it first opens; its first control when omitted. */
  start?(): HTMLElement | null;
  /** Where the line that names the keys is drawn; none is drawn when omitted. */
  readonly hints?: HTMLElement;
}

export interface ScreenNavigationOptions {
  /**
   * Gives the page the keys while a screen is open and the game after, for a
   * game that does not switch the interaction mode itself.
   */
  readonly switchesMode?: boolean;
  /** Escape with no screen open. */
  readonly onEscape?: () => void;
  /** A controller button that no screen has a use for. */
  readonly onButton?: (button: string) => void;
  /** The controller's A on a text field, for a way to enter text without a keyboard. */
  readonly editText?: (field: HTMLInputElement | HTMLTextAreaElement) => void;
}

export interface ScreenNavigation {
  /** Adds a screen; returns a function that takes it away. */
  register(screen: Screen): () => void;
  /** The open screen that has the keys, or null in play. */
  top(): Screen | null;
  /** Looks again at which screens are open. Call it when one has opened or closed. */
  refresh(): void;
  /** What the player last used. */
  device(): InputDevice;
  /** Tells `listener` when the player takes up another device; returns a function that ends it. */
  onDevice(listener: (device: InputDevice) => void): () => void;
  /**
   * Hands every key and controller button to `listener` first, which returns
   * true for one it took, as while the player chooses a key. Returns a
   * function that ends it.
   */
  capture(listener: (control: KeyboardEvent | { readonly button: string }) => boolean): () => void;
  dispose(): void;
}

/**
 * The event an element gets before a direction leaves it, bubbling and
 * cancellable, with the {@link Direction} as its `detail`. A slider or a map
 * that uses the direction itself cancels it.
 */
export const DIRECTION_EVENT = 'rusty-direction';
/** The event an element gets before Back leaves its screen; cancelled when it had something to leave first. */
export const BACK_EVENT = 'rusty-back';

/** Controller buttons and axes in the standard layout. */
const BUTTON = Object.freeze({
  press: 'button-0',
  back: 'button-1',
  previousTab: 'button-4',
  nextTab: 'button-5',
  previousPage: 'button-6',
  nextPage: 'button-7',
});
const DIRECTION_OF_BUTTON: Readonly<Record<string, Direction>> = {
  'button-12': 'up', 'button-13': 'down', 'button-14': 'left', 'button-15': 'right',
};
const DIRECTION_OF_KEY: Readonly<Record<string, Direction>> = {
  ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right',
};
/** A stick steps once past the first and again only after it has come back inside the second. */
const STICK_STEPS_AT = 0.6;
const STICK_RESTS_AT = 0.35;
/** A held direction steps again after the first, and then after each of the second. */
const REPEAT_AFTER_MS = 420;
const REPEAT_EVERY_MS = 110;
/** How much of what was in view stays in view when a page turns. */
const PAGE_OVERLAP = 0.15;

const TEXT_FIELD = 'input:not([type]),input[type="text"],input[type="search"],input[type="number"],input[type="password"],input[type="email"],textarea,[contenteditable="true"]';

/** Mounts the navigation of one page. A page has one, which every screen shares. */
export function mountScreenNavigation(
  context: Pick<RustyApplicationUiContext, 'input' | 'ui'>,
  options: ScreenNavigationOptions = {},
  document: Document = globalThis.document,
): ScreenNavigation {
  const view = document.defaultView!;
  const screens: Screen[] = [];
  const places = new Map<Screen, Place>();
  const cameFrom = new Map<Screen, HTMLElement | null>();
  const captures: ((control: KeyboardEvent | { readonly button: string }) => boolean)[] = [];
  const deviceListeners = new Set<(device: InputDevice) => void>();
  let device: InputDevice = 'pointer';
  let current: Screen | null = null;
  let modeBefore: ReturnType<RustyApplicationUiContext['ui']['interactionMode']> | null = null;
  let stick = { x: 0, y: 0 };
  let stickAt: Direction | null = null;
  let repeating: { direction: Direction; timer: number } | null = null;

  const top = (): Screen | null => {
    let found: Screen | null = null;
    for (const screen of screens) {
      if ((screen.isOpen?.() ?? true) && (found === null || (screen.layer ?? 0) >= (found.layer ?? 0))) found = screen;
    }
    return found;
  };
  const activeIn = (screen: Screen): HTMLElement | null => {
    const active = document.activeElement;
    return active instanceof view.HTMLElement && screen.root.contains(active) && active !== screen.root ? active : null;
  };

  const useDevice = (next: InputDevice): void => {
    if (next === device) return;
    device = next;
    // A look lights what is under the pointer only while this says so, so
    // that one line is lit and not two.
    document.documentElement.dataset['rustyInput'] = next;
    drawHints();
    for (const listener of [...deviceListeners]) listener(next);
  };

  const drawHints = (): void => {
    const screen = top();
    const host = screen?.hints;
    if (!screen || !host) return;
    const page = screen.pageHint ? screen.pageHint() : scrollerOf(screen, activeIn(screen)) ? 'Page' : null;
    const pad = device === 'controller';
    const parts: [string, string][] = [[pad ? 'A' : 'Enter', 'Select']];
    if (screen.back) parts.push([pad ? 'B' : 'Esc', 'Back']);
    if (screen.tab) parts.push([pad ? 'LB RB' : '[ ]', 'Tabs']);
    if (page !== null) parts.push([pad ? 'LT RT' : 'PgUp PgDn', page]);
    const text = parts.map((part) => part.join(' ')).join(' ');
    if (host.dataset['drawn'] === text) return;
    host.dataset['drawn'] = text;
    host.replaceChildren(...parts.map(([keys, label]) => {
      const part = document.createElement('span');
      for (const key of keys.split(' ')) {
        const glyph = document.createElement('kbd');
        glyph.textContent = key;
        part.append(glyph, ' ');
      }
      part.append(label);
      return part;
    }));
  };

  /** Puts the player somewhere on `screen`: where they were, beside it when that has gone, or at its start. */
  const enter = (screen: Screen): void => {
    const items = reachable(screen.root);
    const place = places.get(screen);
    const same = place && (items.includes(place.element) ? place.element : items.find((item) => place.key !== null && keyOf(item) === place.key));
    const start = screen.start?.() ?? null;
    const target = same
      ?? (place ? items[Math.min(place.index, items.length - 1)] : undefined)
      ?? (start && items.includes(start) ? start : undefined)
      // Never on the way out, where the first press would close it again.
      ?? items.find((item) => item.dataset['rustyBack'] === undefined)
      ?? items[0];
    target?.focus();
  };

  const watcher = new view.MutationObserver(() => {
    if (current === null || current !== top()) return;
    const active = activeIn(current);
    if (active === null || !drawn(active)) enter(current);
    drawHints();
  });

  const refresh = (): void => {
    const next = top();
    if (next === current) {
      if (next !== null && activeIn(next) === null) enter(next);
      drawHints();
      return;
    }
    const left = current;
    current = next;
    watcher.disconnect();
    stopRepeating();
    // The press that opened a screen is still down: it does nothing here.
    stickAt = directionOf(stick, stickAt);
    if (next !== null) {
      watcher.observe(next.root, { subtree: true, childList: true, attributes: true, attributeFilter: ['hidden', 'disabled', 'open'] });
      if (!cameFrom.has(next)) {
        const active = document.activeElement;
        cameFrom.set(next, active instanceof view.HTMLElement ? active : null);
      }
      if (options.switchesMode && modeBefore === null) {
        modeBefore = context.ui.interactionMode();
        context.ui.setInteractionMode('interface');
      }
      if (activeIn(next) === null) enter(next);
    } else if (options.switchesMode && modeBefore !== null) {
      const mode = modeBefore;
      modeBefore = null;
      if (context.ui.active()) {
        context.ui.setInteractionMode(mode);
        if (mode === 'gameplay') context.ui.focusGameplay();
      }
    }
    if (left !== null && !(left.isOpen?.() ?? screens.includes(left))) {
      const before = cameFrom.get(left);
      cameFrom.delete(left);
      if (next === null && !options.switchesMode && before?.isConnected) before.focus({ preventScroll: true });
    }
    drawHints();
  };

  const offered = (name: string, detail?: Direction): boolean => {
    const active = current && activeIn(current);
    return active ? !active.dispatchEvent(new view.CustomEvent(name, { detail, bubbles: true, cancelable: true })) : false;
  };

  const move = (direction: Direction): void => {
    const screen = top();
    if (screen === null) return;
    const active = activeIn(screen);
    if (active === null) {
      enter(screen);
      return;
    }
    if (offered(DIRECTION_EVENT, direction)) return;
    let items = reachable(screen.root);
    for (;;) {
      const found = nearest(active, items, direction);
      const vertical = direction === 'up' || direction === 'down';
      // Past the last thing that way, what cannot be stepped on is read by
      // scrolling, and then the way goes round to the other end.
      const scroller: HTMLElement | null = vertical ? scrollerOf(screen, active) : null;
      if (scroller && (found === null || !scroller.contains(found)) && scroll(scroller, direction === 'up' ? -1 : 1, 0.4)) return;
      const target: HTMLElement | undefined = found ?? (vertical ? items[direction === 'up' ? items.length - 1 : 0] : undefined);
      if (!target || target === active) return;
      const next: HTMLElement = shownTab(target, active) ?? target;
      next.focus();
      if (document.activeElement === next || document.activeElement !== active) return;
      // The window's Servo focuses no shape of an SVG: past it to the next.
      items = items.filter((item) => item !== target);
    }
  };

  const page = (step: -1 | 1): void => {
    const screen = top();
    if (screen === null || screen.pageHint?.() === null) return;
    if (screen.page) {
      screen.page(step);
      return;
    }
    const active = activeIn(screen);
    const scroller = scrollerOf(screen, active);
    if (scroller === null || !scroll(scroller, step, 1 - PAGE_OVERLAP)) return;
    // The player is on something they can see, so that a press is never for
    // what has gone out of sight.
    if (active && scroller.contains(active) && inView(scroller, active)) return;
    const seen = reachable(scroller).filter((item) => inView(scroller, item));
    (step > 0 ? seen[0] : seen.at(-1))?.focus({ preventScroll: true });
  };

  const press = (): void => {
    const screen = top();
    const active = screen && activeIn(screen);
    if (!screen || !active) {
      if (screen) enter(screen);
      return;
    }
    if (active.matches(TEXT_FIELD)) options.editText?.(active as HTMLInputElement | HTMLTextAreaElement);
    else active.click();
  };

  const back = (): void => {
    const screen = top();
    if (screen === null) options.onEscape?.();
    else if (!offered(BACK_EVENT)) screen.back?.();
  };

  const captured = (control: KeyboardEvent | { readonly button: string }): boolean =>
    captures.at(-1)?.(control) ?? false;

  /** To what comes after the active element in the page's order, or before it, and round at the end. */
  const tabOn = (screen: Screen, back: boolean): void => {
    const items = reachable(screen.root);
    if (back) items.reverse();
    const active = document.activeElement;
    const onward = back ? view.Node.DOCUMENT_POSITION_PRECEDING : view.Node.DOCUMENT_POSITION_FOLLOWING;
    (items.find((item) => (active?.compareDocumentPosition(item) ?? 0) & onward) ?? items[0])?.focus();
  };

  const onKeyDown = (event: KeyboardEvent): void => {
    if (event.defaultPrevented) return;
    const screen = top();
    if (captured(event)) {
      useDevice('keys');
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    if (event.code === 'Escape') {
      if (screen === null && !options.onEscape) return;
      event.preventDefault();
      event.stopPropagation();
      if (!event.repeat) back();
      return;
    }
    if (screen === null) return;
    const target = event.target instanceof view.Element ? event.target : null;
    if (event.code === 'Tab') {
      useDevice('keys');
      const back = event.shiftKey;
      const items = reachable(screen.root);
      const at = items.indexOf(document.activeElement as HTMLElement);
      if (at < 0 || at === (back ? 0 : items.length - 1)) {
        event.preventDefault();
        tabOn(screen, back);
      } else {
        // The browser moves, and stops at what only scrolls too, Servo at each
        // such part. Nothing there shows where the player is: past it.
        view.setTimeout(() => {
          const now = top() === screen ? activeIn(screen) : null;
          if (now && !focusable(now) && !now.matches(TEXT_FIELD)) tabOn(screen, back);
        });
      }
      return;
    }
    if (event.ctrlKey || event.altKey || event.metaKey) return;
    const inText = target?.matches(TEXT_FIELD) ?? false;
    const direction = DIRECTION_OF_KEY[event.code];
    if (direction !== undefined) {
      if (inText && (direction === 'left' || direction === 'right')) return;
      if (target?.matches('select,input[type="range"]')) return;
      event.preventDefault();
      useDevice('keys');
      move(direction);
    } else if (event.code === 'PageUp' || event.code === 'PageDown') {
      event.preventDefault();
      useDevice('keys');
      page(event.code === 'PageUp' ? -1 : 1);
    } else if (!inText && screen.tab && (event.code === 'BracketLeft' || event.code === 'BracketRight')) {
      event.preventDefault();
      useDevice('keys');
      screen.tab(event.code === 'BracketLeft' ? -1 : 1);
    } else if (!inText && (event.code === 'Enter' || event.code === 'NumpadEnter' || event.code === 'Space')) {
      // The browser presses the button; what comes up shows where the player is.
      useDevice('keys');
    }
  };

  const stopRepeating = (): void => {
    if (repeating) view.clearTimeout(repeating.timer);
    repeating = null;
  };
  const hold = (direction: Direction): void => {
    stopRepeating();
    move(direction);
    const again = (): void => {
      if (repeating === null || top() === null) return;
      move(direction);
      repeating.timer = view.setTimeout(again, REPEAT_EVERY_MS);
    };
    repeating = { direction, timer: view.setTimeout(again, REPEAT_AFTER_MS) };
  };

  const onController = ({ fact }: RustyApplicationInterfaceInputObservation): void => {
    if (fact.kind === 'controller-axis') {
      if (fact.axis !== 'axis-0' && fact.axis !== 'axis-1') return;
      stick = fact.axis === 'axis-0' ? { ...stick, x: fact.value } : { ...stick, y: fact.value };
      const next = directionOf(stick, stickAt);
      if (next === stickAt) return;
      stickAt = next;
      stopRepeating();
      if (next !== null) {
        useDevice('controller');
        hold(next);
      }
      return;
    }
    if (fact.kind !== 'controller-button') return;
    const direction = DIRECTION_OF_BUTTON[fact.button];
    if (fact.edge !== 'pressed') {
      if (direction !== undefined && repeating?.direction === direction) stopRepeating();
      return;
    }
    useDevice('controller');
    if (captured({ button: fact.button })) return;
    const screen = top();
    if (screen === null) options.onButton?.(fact.button);
    else if (direction !== undefined) hold(direction);
    else if (fact.button === BUTTON.press) press();
    else if (fact.button === BUTTON.back) back();
    else if (fact.button === BUTTON.previousTab) screen.tab?.(-1);
    else if (fact.button === BUTTON.nextTab) screen.tab?.(1);
    else if (fact.button === BUTTON.previousPage) page(-1);
    else if (fact.button === BUTTON.nextPage) page(1);
    else if (screen.button) screen.button(fact.button);
    else options.onButton?.(fact.button);
  };

  const onFocusIn = (event: FocusEvent): void => {
    const target = event.target;
    if (!(target instanceof view.HTMLElement)) return;
    const screen = screens.find((one) => one.root.contains(target));
    if (screen && focusable(target)) {
      places.set(screen, { element: target, key: keyOf(target), index: reachable(screen.root).indexOf(target) });
    }
    drawHints();
  };
  // What cannot be pressed can be reached and read, so it is not `disabled`
  // but says so to whoever asks, and a press ends here.
  const onClick = (event: MouseEvent): void => {
    const target = event.target instanceof view.Element ? event.target.closest('[aria-disabled="true"]') : null;
    if (target && screens.some((screen) => screen.root.contains(target))) {
      event.preventDefault();
      event.stopImmediatePropagation();
    }
  };
  const onPointer = (event: PointerEvent): void => {
    if (event.type === 'pointerdown' || event.movementX !== 0 || event.movementY !== 0) useDevice('pointer');
  };
  const onBlur = (): void => {
    stick = { x: 0, y: 0 };
    stickAt = null;
    stopRepeating();
  };

  const endController = context.input?.subscribe(onController);
  document.documentElement.dataset['rustyInput'] = device;
  document.addEventListener('keydown', onKeyDown, true);
  document.addEventListener('focusin', onFocusIn);
  document.addEventListener('click', onClick, true);
  document.addEventListener('pointermove', onPointer, true);
  document.addEventListener('pointerdown', onPointer, true);
  view.addEventListener('blur', onBlur);

  return {
    register(screen) {
      screen.root.dataset['rustyScreen'] = screen.name;
      screens.push(screen);
      refresh();
      return () => {
        const at = screens.indexOf(screen);
        if (at < 0) return;
        screens.splice(at, 1);
        places.delete(screen);
        refresh();
      };
    },
    top,
    refresh,
    device: () => device,
    onDevice(listener) {
      deviceListeners.add(listener);
      return () => deviceListeners.delete(listener);
    },
    capture(listener) {
      captures.push(listener);
      return () => {
        const at = captures.indexOf(listener);
        if (at >= 0) captures.splice(at, 1);
      };
    },
    dispose() {
      screens.length = 0;
      refresh();
      endController?.();
      watcher.disconnect();
      document.removeEventListener('keydown', onKeyDown, true);
      document.removeEventListener('focusin', onFocusIn);
      document.removeEventListener('click', onClick, true);
      document.removeEventListener('pointermove', onPointer, true);
      document.removeEventListener('pointerdown', onPointer, true);
      view.removeEventListener('blur', onBlur);
      delete document.documentElement.dataset['rustyInput'];
    },
  };
}

/** Where a player was: the element, the name it keeps when it is drawn again, and its place in line. */
interface Place {
  readonly element: HTMLElement;
  readonly key: string | null;
  readonly index: number;
}

/** What an element is called through a redraw: its `data-rusty-key`, or its id. */
function keyOf(element: HTMLElement): string | null {
  return element.dataset['rustyKey'] ?? (element.id || null);
}

/** The stick's direction along its longer axis, or null at rest. */
function directionOf(stick: { readonly x: number; readonly y: number }, before: Direction | null): Direction | null {
  const across = Math.abs(stick.x) > Math.abs(stick.y);
  const reach = Math.max(Math.abs(stick.x), Math.abs(stick.y));
  if (reach < STICK_RESTS_AT) return null;
  if (reach < STICK_STEPS_AT) return before;
  return across ? (stick.x < 0 ? 'left' : 'right') : stick.y < 0 ? 'up' : 'down';
}

/** A row of tabs is entered from outside at the tab that is shown. */
function shownTab(target: HTMLElement, from: HTMLElement): HTMLElement | null {
  const tabs = target.closest('[role="tablist"]');
  if (tabs === null || tabs.contains(from)) return null;
  return tabs.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]');
}

/** The part of the screen that scrolls: the one around the player, or the screen's first. */
function scrollerOf(screen: Screen, active: HTMLElement | null): HTMLElement | null {
  const scrolls = (element: HTMLElement): boolean =>
    element.scrollHeight > element.clientHeight + 1 && /auto|scroll/u.test(getComputedStyle(element).overflowY);
  for (let element = active; element !== null && screen.root.contains(element); element = element.parentElement) {
    if (scrolls(element)) return element;
  }
  return [screen.root, ...screen.root.querySelectorAll<HTMLElement>('[data-rusty-scrolls]')].find(scrolls) ?? null;
}

/** Scrolls by a share of the height. Whether there was anywhere to go. */
function scroll(scroller: HTMLElement, step: -1 | 1, share: number): boolean {
  const before = scroller.scrollTop;
  scroller.scrollTop = before + step * scroller.clientHeight * share;
  return Math.abs(scroller.scrollTop - before) >= 1;
}

function inView(scroller: HTMLElement, element: HTMLElement): boolean {
  const [frame, box] = [scroller.getBoundingClientRect(), element.getBoundingClientRect()];
  return box.top >= frame.top - 1 && box.bottom <= frame.bottom + 1;
}
