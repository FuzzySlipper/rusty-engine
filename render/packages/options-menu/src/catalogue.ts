/** What the Engine's options route answers, and how the menu asks it. */

export const PLAYER_OPTIONS_PATH = '/__rusty/product/runtime/player-options';

export type OptionValue = number | boolean | string;

export interface OptionChoice {
  readonly value: string;
  readonly label: string;
}

/** One option of the Engine's or the game's. */
export type PlayerOption = OptionAbout & (
  | { readonly kind: 'range'; readonly min: number; readonly max: number; readonly step: number; readonly unit: string }
  | { readonly kind: 'toggle' }
  | { readonly kind: 'choice'; readonly choices: readonly OptionChoice[] }
);

export interface OptionAbout {
  readonly id: string;
  readonly label: string;
  readonly description: string;
  readonly tab: string;
  readonly group: string;
  /** What holds now. */
  readonly value: OptionValue;
  /** What was asked for, where the picture may not be drawn as asked. */
  readonly requested?: OptionValue;
  readonly gameDefault: OptionValue;
  /** The player chose it. */
  readonly chosen: boolean;
  /** What a picture option costs. */
  readonly cost?: string;
  /** Why the picture is not drawn as asked. */
  readonly refused?: string | null;
  /** That it will be after a restart. */
  readonly pending?: string | null;
}

export interface ActionControl {
  readonly control: string;
  readonly label: string;
}

export interface ActionSlots {
  readonly keys: readonly (ActionControl | null)[];
  readonly button: ActionControl | null;
}

/** Something the player does with a key. */
export interface PlayerAction {
  readonly id: string;
  readonly label: string;
  readonly group: string;
  readonly now: ActionSlots;
  readonly gameDefault: ActionSlots;
  readonly chosen: boolean;
  /** It has no key or button any more. */
  readonly missing: boolean;
  /** Why it cannot be changed. */
  readonly fixed: string | null;
  /** Pressed for on and again for off, rather than held; null where the player has no say. */
  readonly switched: boolean | null;
}

/** Who has a control the player asked for. */
export interface ControlClash {
  readonly action: string;
  readonly slot: number;
  readonly control: string;
  readonly label: string;
  readonly holders: readonly ControlHolder[];
  /** What the holders would get for it; null where one of them cannot have it. */
  readonly swap: string | null;
}

export interface ControlHolder {
  readonly id: string;
  readonly label: string;
}

/** Actions that cannot go back to the game's keys while others have those. */
export interface ResetClash {
  /** The actions asked for, and the holders. */
  readonly reset: readonly string[];
  readonly label: string;
  readonly holders: readonly ControlHolder[];
}

export interface Catalogue {
  /** Whether choices are kept for the next start. */
  readonly stored: boolean;
  readonly presets: readonly { readonly id: string; readonly label: string }[] | null;
  readonly options: readonly PlayerOption[];
  readonly actions: readonly PlayerAction[];
  readonly clash?: ControlClash | ResetClash | null;
}

export type OptionsChange =
  | { readonly choose: { readonly id: string; readonly value: OptionValue } }
  | { readonly forget: string | readonly string[] | null }
  | { readonly preset: string }
  | { readonly bind: { readonly action: string; readonly slot: number; readonly control: string; readonly clash?: 'ask' | 'take' | 'swap' } }
  | { readonly unbind: { readonly action: string; readonly control: string } }
  | { readonly switch: { readonly action: string; readonly switched: boolean } }
  | { readonly forgetKeys: string | readonly string[] | null };

/** Reads the catalogue, after `change` where there is one. */
export type OptionsTransport = (change?: OptionsChange) => Promise<Catalogue>;

/** The host's route, which answers without the game and so while it is paused. */
export const httpTransport: OptionsTransport = async (change) => {
  const response = await fetch(PLAYER_OPTIONS_PATH, change === undefined ? {} : {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(change),
  });
  const body = await response.json().catch(() => null) as { error?: { diagnostic?: string } } | null;
  if (!response.ok || body === null) throw new Error(body?.error?.diagnostic ?? `The options cannot be read (HTTP ${response.status}).`);
  return body as Catalogue;
};

/** A range's value in words, with as many decimals as its step has. */
export function rangeText(value: number, step: number, unit: string): string {
  const decimals = Math.min(4, (String(step).split('.')[1] ?? '').length);
  const text = value.toFixed(decimals);
  return unit === '' ? text : /^[%°x×]/u.test(unit) ? text + unit : `${text} ${unit}`;
}

/** An option's value in words. */
export function valueText(option: PlayerOption, value: OptionValue): string {
  if (option.kind === 'range') return rangeText(Number(value), option.step, option.unit);
  if (option.kind === 'toggle') return value === true ? 'On' : 'Off';
  return option.choices.find((choice) => choice.value === value)?.label ?? String(value);
}

/** The Engine's name for a key the page heard, by its place on the keyboard: `KeyG` is `key-g`. */
export function keyControl(code: string): string {
  if (/^F\d+$/u.test(code)) return code.toLowerCase();
  return code.replace(/([a-z])([A-Z0-9])/gu, '$1-$2').toLowerCase();
}

/** The Engine's name for a mouse button of a DOM event. */
export function mouseControl(button: number): string | null {
  return ['mouse-primary', 'mouse-middle', 'mouse-secondary', 'mouse-back', 'mouse-forward'][button] ?? null;
}
