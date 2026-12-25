import type { Catalogue, PlayerAction, PlayerOption } from './catalogue.js';

/** What a game changes about the menu; by the names of options, actions, groups and tabs. */
export interface Arrangement {
  /** Options, actions and whole groups the menu leaves out. */
  readonly hide?: readonly string[];
  /** Other words for an option, an action, a group or a tab. */
  readonly labels?: Readonly<Record<string, string>>;
  /** The tab an option or a whole group goes to. */
  readonly place?: Readonly<Record<string, string>>;
  /** Options, actions and groups that come first, in this order. */
  readonly order?: readonly string[];
}

export type MenuRow =
  | { readonly kind: 'option'; readonly id: string; readonly label: string; readonly option: PlayerOption }
  | { readonly kind: 'action'; readonly id: string; readonly label: string; readonly action: PlayerAction };

export interface MenuGroup {
  readonly name: string;
  readonly label: string;
  readonly rows: readonly MenuRow[];
}

export const CONTROLS_TAB = 'controls';
const OTHER_KEYS = 'Keys';

/** Every tab's groups and rows, in the order they are drawn. A tab with nothing on it is not there. */
export function arrange(catalogue: Catalogue, arrangement: Arrangement = {}): Map<string, MenuGroup[]> {
  const { hide = [], labels = {}, place = {}, order = [] } = arrangement;
  const rank = (name: string): number => (order.includes(name) ? order.indexOf(name) : order.length);
  const tabs = new Map<string, Map<string, MenuRow[]>>();
  const add = (row: MenuRow, tab: string, group: string): void => {
    if (hide.includes(row.id) || hide.includes(group)) return;
    const groups = tabs.get(place[row.id] ?? place[group] ?? tab) ?? new Map<string, MenuRow[]>();
    tabs.set(place[row.id] ?? place[group] ?? tab, groups);
    groups.set(group, [...(groups.get(group) ?? []), row]);
  };
  for (const option of catalogue.options) {
    add({ kind: 'option', id: option.id, label: labels[option.id] ?? option.label, option }, option.tab, option.group);
  }
  for (const action of catalogue.actions) {
    add({ kind: 'action', id: action.id, label: labels[action.id] ?? action.label, action }, CONTROLS_TAB, action.group || OTHER_KEYS);
  }
  const arranged = new Map<string, MenuGroup[]>();
  for (const [tab, groups] of tabs) {
    arranged.set(tab, [...groups]
      .map(([name, rows]) => ({
        name,
        label: labels[name] ?? name,
        rows: [...rows].sort((a, b) => rank(a.id) - rank(b.id)),
      }))
      .sort((a, b) => rank(a.name) - rank(b.name)));
  }
  return arranged;
}
