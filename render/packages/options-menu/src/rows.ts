import type { MenuRow } from './arrange.js';
import { rangeText, valueText, type OptionsChange, type OptionValue, type PlayerAction, type PlayerOption } from './catalogue.js';
import { button, element, mark } from './dom.js';
import { Slider } from './slider.js';

/** What a row asks of the menu it is on. */
export interface RowMenu {
  send(change: OptionsChange): void;
  /** Opens a list by `anchor`; `choose` gets what the player presses. */
  openList(anchor: HTMLElement, option: Extract<PlayerOption, { kind: 'choice' }>, choose: (value: string) => void): void;
  /** Waits for the key or button that is to be in the slot. */
  listen(action: PlayerAction, slot: number, controller: boolean, at: HTMLButtonElement): void;
}

/** One line of the menu, kept as long as its option is there, so that the player keeps their place. */
export interface RowView {
  row: MenuRow;
  readonly line: HTMLElement;
  update(row: MenuRow): void;
}

/** What a row says about itself beside the list. */
export function about(row: MenuRow): { readonly text: string; readonly warning?: boolean }[] {
  if (row.kind === 'action') {
    const { action } = row;
    const starts = [...action.gameDefault.keys, action.gameDefault.button].flatMap((control) => control?.label ?? []);
    return [
      ...(action.fixed ? [{ text: action.fixed }] : [{ text: 'Choose a slot, then press the key or button for it. Delete, or X on a controller, empties it.' }]),
      ...(action.missing ? [{ text: 'It has no key now.', warning: true }] : []),
      ...(action.chosen ? [{ text: `The game starts with ${starts.join(', ') || 'none'}.` }] : []),
    ];
  }
  const { option } = row;
  return [
    ...(option.description ? [{ text: option.description }] : []),
    ...(option.refused ? [{ text: option.refused, warning: true }] : []),
    ...(option.pending ? [{ text: option.pending, warning: true }] : []),
    ...(option.kind === 'range' ? [{ text: `From ${rangeText(option.min, option.step, option.unit)} to ${rangeText(option.max, option.step, option.unit)}.` }] : []),
    ...(option.chosen ? [{ text: `The game starts with ${valueText(option, option.gameDefault)}.` }] : []),
    ...(option.cost ? [{ text: option.cost }] : []),
  ];
}

export function buildRow(row: MenuRow, menu: RowMenu): RowView {
  return row.kind === 'option' ? optionRow(row, menu) : actionRow(row, menu);
}

/** An answer from the picture is worth a wait, and a size would move the slider under the hand; everything else follows it. */
function followsTheHand(option: PlayerOption): boolean {
  return option.requested === undefined && option.id !== 'interfaceSize' && option.id !== 'textSize';
}

function optionRow(first: Extract<MenuRow, { kind: 'option' }>, menu: RowMenu): RowView {
  const line = element('div', 'row');
  const label = element('span', 'label');
  const control = element('div', 'control');
  const note = element('div', 'note');
  note.hidden = true;
  let option = first.option;
  const choose = (value: OptionValue): void => menu.send({ choose: { id: option.id, value } });
  let place: HTMLElement;
  let draw: (words: string) => void;
  if (option.kind === 'range') {
    const slider = new Slider((value, done) => {
      if (done || followsTheHand(option)) choose(value);
    });
    place = slider.node;
    control.append(slider.node, slider.number);
    draw = (words) => {
      if (option.kind === 'range') slider.show(option, Number(option.requested ?? option.value), words);
    };
  } else if (option.kind === 'toggle') {
    const asked = (): boolean => (option.refused ? option.value : option.requested ?? option.value) === true;
    const toggle = button('toggle', '', () => choose(!asked()));
    toggle.setAttribute('role', 'switch');
    place = toggle;
    control.append(toggle);
    draw = () => {
      toggle.setAttribute('aria-checked', String(asked()));
      toggle.textContent = asked() ? 'On' : 'Off';
      // The device cannot do it, which the row says; there is nothing to press.
      mark(toggle, 'aria-disabled', option.refused ? 'true' : null);
    };
  } else {
    const list = button('choice', '', () => {
      if (option.kind === 'choice') menu.openList(list, option, choose);
    });
    list.setAttribute('aria-haspopup', 'listbox');
    place = list;
    control.append(list);
    draw = () => {
      list.textContent = valueText(option, option.requested ?? option.value);
    };
  }
  place.dataset['rustyKey'] = `option-${option.id}`;
  const reset = button('reset', 'Reset', () => {
    place.focus({ preventScroll: true });
    menu.send({ forget: option.id });
  });
  control.append(reset);
  line.append(label, control, note);
  const view: RowView = {
    row: first,
    line,
    update(row) {
      if (row.kind !== 'option') return;
      view.row = row;
      option = row.option;
      label.textContent = row.label;
      draw(row.label);
      if (option.kind !== 'range') place.setAttribute('aria-label', `${row.label}: ${place.textContent}`);
      reset.hidden = !option.chosen;
      reset.setAttribute('aria-label', `Reset ${row.label}`);
      const said = option.refused ?? option.pending ?? '';
      note.hidden = said === '';
      note.textContent = said;
    },
  };
  return view;
}

function actionRow(first: Extract<MenuRow, { kind: 'action' }>, menu: RowMenu): RowView {
  const line = element('div', 'row');
  const label = element('span', 'label');
  const control = element('div', 'control control--action');
  let action = first.action;
  const slots = [0, 1, 2].map((place) => {
    const controller = place === 2;
    const slot = button('slot', '', () => menu.listen(action, controller ? 0 : place, controller, slot));
    slot.dataset['rustyKey'] = `action-${action.id}-${place}`;
    const has = () => (controller ? action.now.button : action.now.keys[place] ?? null);
    const empty = (): void => {
      const now = has();
      if (now !== null && action.fixed === null) menu.send({ unbind: { action: action.id, control: now.control } });
    };
    slot.addEventListener('keydown', (event) => {
      if (event.code !== 'Delete' && event.code !== 'Backspace') return;
      event.preventDefault();
      empty();
    });
    slot.addEventListener(EMPTY_EVENT, empty);
    return { slot, has, name: controller ? 'controller' : place === 0 ? 'key' : 'second key' };
  });
  const manner = button('reset', '', () => menu.send({ switch: { action: action.id, switched: action.switched !== true } }));
  manner.dataset['rustyKey'] = `action-${action.id}-manner`;
  const reset = button('reset', 'Reset', () => {
    slots[0]!.slot.focus({ preventScroll: true });
    menu.send({ forgetKeys: action.id });
  });
  control.append(...slots.map(({ slot }) => slot), reset);
  line.append(label, manner, control);
  const view: RowView = {
    row: first,
    line,
    update(row) {
      if (row.kind !== 'action') return;
      view.row = row;
      action = row.action;
      label.textContent = row.label;
      for (const { slot, has, name } of slots) {
        const now = has();
        const missing = action.missing && name === 'key';
        slot.textContent = now?.label ?? (missing ? 'No key' : '–');
        slot.setAttribute('aria-label', `${row.label}, ${name}: ${now?.label ?? 'none'}`);
        slot.classList.toggle('rusty-options__slot--empty', now === null);
        slot.classList.toggle('rusty-options__slot--missing', missing);
        mark(slot, 'aria-disabled', action.fixed === null ? null : 'true');
      }
      manner.hidden = action.switched === null;
      manner.style.display = action.switched === null ? 'none' : '';
      manner.textContent = action.switched === true ? 'Switch' : 'Hold';
      manner.setAttribute('aria-label', `${row.label}: ${action.switched === true ? 'pressed for on and off' : 'held down'}`);
      reset.hidden = !action.chosen;
      reset.setAttribute('aria-label', `Reset ${row.label}`);
    },
  };
  return view;
}

/** Asks the slot the player is at to let its key go, as Delete does. */
export const EMPTY_EVENT = 'rusty-options-empty';
