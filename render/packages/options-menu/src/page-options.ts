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

type RangeOption = Extract<PlayerOption, { kind: 'range' }>;

/** The size in percent at which a screen of the interface just fits the window. */
function room(): number {
  return 100 * Math.min(window.innerWidth / (LEAST_WIDTH_REM * REM_PX), window.innerHeight / (LEAST_HEIGHT_REM * REM_PX));
}

/** `option` as far as the window has room for it: the last step that fits, and no value over that. */
function within(option: RangeOption, most: number): RangeOption {
  const steps = Math.floor((Math.min(option.max, most) - option.min) / option.step);
  const max = option.min + Math.max(0, steps) * option.step;
  return { ...option, max, value: Math.min(Number(option.value), max) };
}

/**
 * The interface size and the text size as far as the window has room for
 * them, the interface before its text; what the player chose stays kept.
 * Every other option comes back as it is.
 */
export function fitted(option: PlayerOption, options: readonly PlayerOption[]): PlayerOption {
  if (option.kind !== 'range') return option;
  if (option.id === INTERFACE_SIZE) return within(option, room());
  if (option.id !== TEXT_SIZE) return option;
  const size = options.find(({ id }) => id === INTERFACE_SIZE);
  return within(option, 100 * room() / (size ? Number(fitted(size, options).value) : 100));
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
  /** A size of the interface or its text, as far as there is room. */
  const size = (name: string): number | null => {
    const option = catalogue?.options.find(({ id }) => id === name);
    return catalogue && option?.kind === 'range' ? Number(fitted(option, catalogue.options).value) : null;
  };
  const fit = (): void => {
    const { style, dataset } = document.documentElement;
    const text = size(TEXT_SIZE);
    if (text !== null) style.setProperty(TEXT_SCALE_PROPERTY, String(text / 100));
    else style.removeProperty(TEXT_SCALE_PROPERTY);
    if (value(STRONGER_CONTRAST) === true) dataset['rustyContrast'] = 'stronger';
    else delete dataset['rustyContrast'];
    const chosen = size(INTERFACE_SIZE);
    if (chosen === null || !context.ui.active()) return;
    // Less than the least choice where not even that fits.
    const scale = Math.max(0.25, Math.min(chosen, Math.floor(room())) / 100);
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
