import type { RustyApplicationUiContext } from '@rusty-engine/application-host';

import { httpTransport, type Catalogue, type OptionsChange, type OptionsTransport, type OptionValue, type PlayerOption } from './catalogue.js';

/** The player's options as the page knows them: for the menu, and for a game's own prompts. */
export interface PageOptions {
  /** As last read, or null before the first answer. */
  catalogue(): Catalogue | null;
  /** An option's value, or undefined when there is none of that name. */
  value(option: string): OptionValue | undefined;
  /** The name of an action's key, or of its controller button; empty when it has none. */
  label(action: string, device?: 'keys' | 'controller'): string;
  /** Reads them again, as after the game changed one or declared others. */
  refresh(): Promise<void>;
  /**
   * Changes one as the menu does. Rejects with why it is not taken. Of
   * changes to one option made faster than the Engine answers, the last is sent.
   */
  change(change: OptionsChange): Promise<Catalogue>;
  subscribe(listener: (catalogue: Catalogue) => void): () => void;
  dispose(): void;
}

const INTERFACE_SIZE = 'interfaceSize';
const TEXT_SIZE = 'textSize';
const STRONGER_CONTRAST = 'strongerContrast';
/** On the document's root, for a game's screens and the menu alike. */
const TEXT_SCALE_PROPERTY = '--rusty-text-scale';
/** The least room a screen of the interface needs, in the interface's own rem. */
const LEAST_WIDTH_REM = 40;
const LEAST_HEIGHT_REM = 24;
const REM_PX = 16;

/** The largest interface size in percent at which a screen still fits the window. */
export function largestInterfaceSize(width: number, height: number): number {
  return Math.floor(100 * Math.min(width / (LEAST_WIDTH_REM * REM_PX), height / (LEAST_HEIGHT_REM * REM_PX)));
}

/** The largest text size in percent at which a screen still fits the window, over the interface size `size`. */
export function largestTextSize(width: number, height: number, size: number): number {
  const room = largestInterfaceSize(width, height);
  return Math.max(100, Math.floor(100 * room / Math.min(size, room)));
}

/** What the text of the page is scaled by now, over the interface size. */
export function textScale(): number {
  return Number(document.documentElement.style.getPropertyValue(TEXT_SCALE_PROPERTY)) || 1;
}

/**
 * Reads the player's options for this page. From then on the interface and
 * its text have the size the player chose, as far as the window has room for
 * it, and the page says whether the player wants more contrast.
 */
export function readPlayerOptions(
  context: Pick<RustyApplicationUiContext, 'ui'>,
  transport: OptionsTransport = httpTransport,
): PageOptions {
  let catalogue: Catalogue | null = null;
  let disposed = false;
  const listeners = new Set<(catalogue: Catalogue) => void>();
  /** Requests go one after another, so that no answer is older than the one before. */
  let last: Promise<unknown> = Promise.resolve();
  const waiting = new Map<string, { change: OptionsChange; answer: Promise<Catalogue> }>();

  const value = (name: string): OptionValue | undefined => catalogue?.options.find((option) => option.id === name)?.value;
  const fitText = (): void => {
    const { style, dataset } = document.documentElement;
    const [text, size] = [value(TEXT_SIZE), value(INTERFACE_SIZE)];
    if (typeof text === 'number') {
      const room = largestTextSize(window.innerWidth, window.innerHeight, typeof size === 'number' ? size : 100);
      style.setProperty(TEXT_SCALE_PROPERTY, String(Math.min(text, room) / 100));
    } else style.removeProperty(TEXT_SCALE_PROPERTY);
    if (value(STRONGER_CONTRAST) === true) dataset['rustyContrast'] = 'stronger';
    else delete dataset['rustyContrast'];
  };
  const fit = (): void => {
    fitText();
    const size = value(INTERFACE_SIZE);
    if (typeof size !== 'number' || !context.ui.active()) return;
    const scale = Math.max(0.25, Math.min(size, largestInterfaceSize(window.innerWidth, window.innerHeight)) / 100);
    if (context.ui.scale() !== scale) context.ui.setScale(scale);
  };
  /** With the choices that still wait their turn, which are newer than the answer to the one before. */
  const withWaiting = (from: Catalogue): Catalogue => (waiting.size === 0 ? from : {
    ...from,
    options: from.options.map((option) => {
      const change = waiting.get(option.id)?.change;
      if (!change || !('choose' in change)) return option;
      const { value: chosen } = change.choose;
      return { ...option, ...(option.requested === undefined ? { value: chosen } : { requested: chosen }) } as PlayerOption;
    }),
  });
  const ask = (change?: () => OptionsChange): Promise<Catalogue> => {
    const answer = last.then(() => transport(change?.())).then((next) => {
      if (disposed) return next;
      catalogue = next;
      fit();
      for (const listener of [...listeners]) listener(withWaiting(next));
      return next;
    });
    last = answer.catch(() => undefined);
    return answer;
  };

  window.addEventListener('resize', fit);
  return {
    catalogue: () => catalogue && withWaiting(catalogue),
    value,
    label(name, device = 'keys') {
      const now = catalogue?.actions.find((action) => action.id === name)?.now;
      const control = device === 'controller' ? now?.button : now?.keys.find((key) => key !== null);
      return control?.label ?? '';
    },
    refresh: async () => void await ask(),
    change(change) {
      if (!('choose' in change)) return ask(() => change);
      const { id } = change.choose;
      const before = waiting.get(id);
      if (before) {
        before.change = change;
        return before.answer;
      }
      const entry = { change: change as OptionsChange, answer: undefined as unknown as Promise<Catalogue> };
      waiting.set(id, entry);
      entry.answer = ask(() => {
        waiting.delete(id);
        return entry.change;
      });
      return entry.answer;
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    dispose() {
      disposed = true;
      listeners.clear();
      window.removeEventListener('resize', fit);
    },
  };
}
