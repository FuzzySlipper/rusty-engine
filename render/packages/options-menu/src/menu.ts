import type { RustyApplicationUiContext } from '@rusty-engine/application-host';
import { mountScreenNavigation, reachable, type ScreenNavigation } from '@rusty-engine/screen-navigation';

import { arrange, CONTROLS_TAB, type Arrangement, type MenuGroup, type MenuRow } from './arrange.js';
import {
  keyControl, mouseControl,
  type Catalogue, type ControlClash, type OptionsChange, type OptionsTransport, type PlayerAction, type PlayerOption, type ResetClash,
} from './catalogue.js';
import { button, element } from './dom.js';
import { largestInterfaceSize, largestTextSize, readPlayerOptions, textScale, type PageOptions } from './page-options.js';
import { about, buildRow, EMPTY_EVENT, type RowMenu, type RowView } from './rows.js';
import { installStyle } from './style.js';

/** A tab the game draws itself. */
export interface OwnTab {
  readonly id: string;
  readonly label: string;
  /** Whether there is anything on it now, asked as the menu opens; always when omitted. */
  when?(): boolean;
  /** Draws into `host` when the player comes to it; what it returns runs when they leave. */
  mount(host: HTMLElement): void | (() => void);
}

/** A button of the game's at the foot of the menu, such as Save or Leave. */
export interface MenuButton {
  readonly label: string;
  press(): void;
}

export interface OptionsMenuOptions extends Arrangement {
  /** What the Engine gave the game's UI when it mounted. */
  readonly context: RustyApplicationUiContext;
  /** The player is done: Escape, B or Close. Without it the menu has no way out of its own. */
  readonly onClose?: () => void;
  readonly title?: string;
  /** Which tabs, in which order; every tab that has something when omitted. */
  readonly tabs?: readonly (string | OwnTab)[];
  readonly buttons?: readonly MenuButton[];
  /** The game's navigation, which its own screens are on too; the menu brings one when omitted. */
  readonly navigation?: ScreenNavigation;
  /** The game's page options, where it has read them for its prompts. */
  readonly options?: PageOptions;
  /** For a test: answers in place of the Engine. */
  readonly transport?: OptionsTransport;
}

export interface OptionsMenu {
  /** Reads the options again, as after the game declared others. */
  refresh(): Promise<void>;
  /** Goes to a tab. */
  show(tab: string): void;
  dispose(): void;
}

const TAB_LABELS: Readonly<Record<string, string>> = { game: 'Game', video: 'Video', sound: 'Sound', controls: 'Controls' };
const TAB_ORDER = ['game', 'video', 'sound', 'controls'];
const MENU_BUTTON = 'button-9';
const EMPTY_SLOT_BUTTON = 'button-2';
/** Narrower than this, what an option is about goes under the list. */
const WIDE_REM = 56;
/** Above any screen the game opened the menu from. */
const MENU_LAYER = 900;

let mounted = 0;

/** Draws the options menu into `host`, which it fills. */
export function mountOptionsMenu(host: HTMLElement, options: OptionsMenuOptions): OptionsMenu {
  const { context } = options;
  installStyle(host.ownerDocument);
  const page = options.options ?? readPlayerOptions(context, options.transport);
  const navigation = options.navigation ?? mountScreenNavigation(context, { switchesMode: true });
  const prefix = `rusty-options-${++mounted}`;

  const root = element('section');
  root.className = 'rusty-options';
  root.dataset['rustyUiInteractive'] = '';
  root.setAttribute('aria-label', options.title ?? 'Options');
  const tabs = element('div', 'tabs');
  tabs.setAttribute('role', 'tablist');
  const body = element('div', 'page');
  body.id = `${prefix}-page`;
  body.dataset['rustyScrolls'] = '';
  body.setAttribute('role', 'tabpanel');
  const aside = element('aside', 'about');
  aside.setAttribute('aria-live', 'polite');
  const hints = element('div', 'hints');
  const status = element('span', 'status', 'Reading the options…');
  status.setAttribute('role', 'status');
  const resetTab = button('reset-tab', 'Reset this tab', () => askToReset());
  resetTab.hidden = true;
  const head = element('header', 'head');
  if (options.title !== '') {
    // The heading has a font of its own, of which the text size is a part.
    const title = element('h2', 'title');
    title.append(element('span', 'title-text', options.title ?? 'Options'));
    head.append(title);
  }
  head.append(tabs);
  const middle = element('div', 'body');
  middle.append(body, aside);
  const foot = element('footer', 'foot');
  foot.append(hints, status, resetTab);
  for (const own of options.buttons ?? []) foot.append(button('own', own.label, () => own.press()));
  if (options.onClose) {
    const close = button('close', 'Close', () => options.onClose!());
    close.dataset['rustyBack'] = '';
    foot.append(close);
  }
  root.append(head, middle, foot);
  host.append(root);

  let disposed = false;
  /** The player is on the page; until the options are read there is nothing to be at. */
  let entered = false;
  let current = '';
  let arranged = new Map<string, MenuGroup[]>();
  let own: { readonly id: string; readonly leave: (() => void) | void } | null = null;
  let lit: RowView | null = null;
  let stopListening: (() => void) | null = null;
  let closeOver: (() => void) | null = null;
  const groups = new Map<string, HTMLElement>();
  const rows = new Map<string, RowView>();
  const presets = element('div', 'presets');
  const columns = element('div', 'columns');
  {
    const names = element('div', 'control control--action');
    for (const name of ['Key', 'Second key', 'Controller']) names.append(Object.assign(element('span', '', name), { style: 'flex: 1 1 0' }));
    names.append(Object.assign(element('span'), { style: 'width: 4rem' }));
    columns.append(names);
  }

  const say = (text: string, error = false): void => {
    status.textContent = text;
    status.classList.toggle('rusty-options__status--error', error);
  };
  const failed = (error: unknown): void => {
    if (!disposed) say(error instanceof Error ? error.message : String(error), true);
  };
  const send = (change: OptionsChange): void => {
    page.change(change).then(
      ({ stored, clash }) => {
        if (disposed) return;
        if (clash) askAboutClash(clash);
        else say(stored ? 'Kept.' : 'Holds until the game closes.');
      },
      (error: unknown) => {
        failed(error);
        // The control shows again what holds.
        const catalogue = page.catalogue();
        if (catalogue && !disposed) draw(catalogue);
      },
    );
  };

  /** A layer over the menu that has the keys until it closes. */
  const openOver = (name: string, content: HTMLElement, onBack: () => void, start: HTMLElement | null): (() => void) => {
    closeOver?.();
    const back = document.activeElement as HTMLElement | null;
    const over = element('div', name);
    over.append(content);
    root.append(over);
    const leave = navigation.register({
      name: 'options-over', root: over, layer: MENU_LAYER + 1, back: onBack, start: () => start,
    });
    closeOver = () => {
      closeOver = null;
      over.remove();
      leave();
      if (back?.isConnected) back.focus({ preventScroll: true });
    };
    over.addEventListener('pointerdown', (event) => {
      if (event.target === over) onBack();
    });
    return closeOver;
  };

  const ask = (text: string, answers: readonly { readonly label: string; press?(): void }[]): void => {
    const box = element('div', 'question');
    box.setAttribute('role', 'alertdialog');
    box.append(element('p', '', text));
    const line = element('div');
    const buttons = answers.map(({ label, press }) => button('answer', label, () => {
      close();
      press?.();
    }));
    line.append(...buttons);
    box.append(line);
    const close = openOver('over over--question', box, () => close(), buttons[0] ?? null);
  };

  const askAboutClash = (clash: ControlClash | ResetClash): void => {
    const labelOf = (id: string, fallback: string): string => options.labels?.[id] ?? fallback;
    const { label, holders } = clash;
    const names = holders.map((holder) => labelOf(holder.id, holder.label)).join(' and ');
    const inUse = `${label} is already used for ${names}.`;
    if ('reset' in clash) {
      ask(inUse, [
        { label: `Put ${names} back too`, press: () => send({ forgetKeys: clash.reset }) },
        { label: 'Leave it' },
      ]);
      return;
    }
    const { action, slot, control, swap } = clash;
    const name = labelOf(action, page.catalogue()?.actions.find(({ id }) => id === action)?.label ?? action);
    const bind = (how: 'take' | 'swap'): void => send({ bind: { action, slot, control, clash: how } });
    ask(inUse, [
      ...(swap !== null ? [{ label: `Swap: ${names} ${holders.length > 1 ? 'get' : 'gets'} ${swap}`, press: () => bind('swap') }] : []),
      { label: `Use it for ${name} only`, press: () => bind('take') },
      { label: 'Leave it' },
    ]);
  };

  const menu: RowMenu = {
    send,
    openList(anchor, option, choose) {
      const list = element('div', 'list');
      list.setAttribute('role', 'listbox');
      const shown = option.requested ?? option.value;
      const choices = option.choices.map((choice) => {
        const item = button('item', choice.label, () => {
          close();
          if (choice.value !== shown) choose(choice.value);
        });
        item.setAttribute('role', 'option');
        item.setAttribute('aria-selected', String(choice.value === shown));
        return item;
      });
      list.append(...choices);
      const start = choices[option.choices.findIndex((choice) => choice.value === shown)] ?? null;
      const close = openOver('over', list, () => close(), start);
      // Under its line, or over it where there is more room.
      const [frame, at] = [root.getBoundingClientRect(), anchor.getBoundingClientRect()];
      const [below, above] = [frame.bottom - at.bottom, at.top - frame.top];
      const under = below >= Math.min(list.scrollHeight + 12, above);
      Object.assign(list.style, {
        left: `${at.left - frame.left}px`,
        minWidth: `${at.width}px`,
        maxHeight: `${(under ? below : above) - 12}px`,
        ...(under ? { top: `${at.bottom - frame.top + 2}px` } : { bottom: `${frame.bottom - at.top + 2}px` }),
      });
      start?.scrollIntoView({ block: 'nearest' });
    },
    listen(action, slot, controller, at) {
      stopListening?.();
      at.classList.add('rusty-options__slot--listening');
      at.textContent = controller ? 'Press a button' : 'Press a key';
      say(`${options.labels?.[action.id] ?? action.label}: press a ${controller ? 'controller button' : 'key, a mouse button or the wheel'}. Escape or the Menu button leaves it.`);
      const stop = (): void => {
        stopListening = null;
        endCapture();
        for (const [name, listener] of pointer) document.removeEventListener(name, listener, true);
        at.classList.remove('rusty-options__slot--listening');
        say('');
        const catalogue = page.catalogue();
        if (catalogue) draw(catalogue);
      };
      const take = (control: string | null): void => {
        stop();
        if (control !== null) send({ bind: { action: action.id, slot, control } });
      };
      const endCapture = navigation.capture((heard) => {
        if (heard instanceof KeyboardEvent) {
          if (heard.repeat) return true;
          if (heard.code === 'Escape') take(null);
          else if (!controller) take(keyControl(heard.code));
        } else if (heard.button === MENU_BUTTON) take(null);
        else if (controller) take(heard.button);
        return true;
      });
      const swallow = (event: Event): void => {
        event.preventDefault();
        event.stopImmediatePropagation();
      };
      const pointer: [string, (event: Event) => void][] = [
        ['pointerdown', (event) => {
          swallow(event);
          // What the browser makes of the press comes after it has been taken.
          const later = (event as PointerEvent).button === 2 ? 'contextmenu' : 'click';
          document.addEventListener(later, swallow, true);
          document.addEventListener('pointerup', () => setTimeout(() => document.removeEventListener(later, swallow, true)), { capture: true, once: true });
          take(controller ? null : mouseControl((event as PointerEvent).button));
        }],
        ['wheel', (event) => {
          swallow(event);
          const { deltaY } = event as WheelEvent;
          if (!controller && deltaY !== 0) take(deltaY < 0 ? 'wheel-up' : 'wheel-down');
        }],
      ];
      for (const [name, listener] of pointer) document.addEventListener(name, listener, { capture: true, passive: false });
      stopListening = stop;
    },
  };

  const light = (view: RowView | null): void => {
    if (lit !== view) lit?.line.removeAttribute('data-lit');
    lit = view;
    view?.line.setAttribute('data-lit', '');
    aside.replaceChildren(...(view ? [
      element('h3', '', view.row.label),
      ...about(view.row).map(({ text, warning }) => element('p', warning ? 'warning' : '', text)),
    ] : [element('p', '', 'Go to an option to read about it.')]));
  };
  const rowAt = (target: EventTarget | null): RowView | null => {
    const line = target instanceof Element ? target.closest('.rusty-options__row') : null;
    return [...rows.values()].find((view) => view.line === line) ?? null;
  };
  root.addEventListener('focusin', (event) => light(rowAt(event.target)));
  root.addEventListener('pointerover', (event) => {
    const view = rowAt(event.target);
    if (view && navigation.device() === 'pointer') light(view);
  });

  const ownTabs = new Map((options.tabs ?? []).flatMap((tab) => (typeof tab === 'string' || tab.when?.() === false ? [] : [[tab.id, tab] as const])));
  const shownTabs = (): { readonly id: string; readonly label: string }[] => {
    const ids = options.tabs?.map((tab) => (typeof tab === 'string' ? tab : tab.id))
      ?? [...TAB_ORDER, ...[...arranged.keys()].filter((id) => !TAB_ORDER.includes(id))];
    return ids.filter((id) => ownTabs.has(id) || arranged.has(id)).map((id) => ({
      id,
      label: options.labels?.[id] ?? ownTabs.get(id)?.label ?? TAB_LABELS[id] ?? id,
    }));
  };

  /** The interface and its text stop where the window has no more room. */
  const fitted = (option: PlayerOption): PlayerOption => {
    if (option.kind !== 'range' || (option.id !== 'interfaceSize' && option.id !== 'textSize')) return option;
    const size = page.value('interfaceSize');
    const room = option.id === 'interfaceSize'
      ? largestInterfaceSize(window.innerWidth, window.innerHeight)
      : largestTextSize(window.innerWidth, window.innerHeight, typeof size === 'number' ? size : 100);
    const steps = Math.floor((Math.min(option.max, room) - option.min) / option.step);
    return { ...option, max: option.min + Math.max(0, steps) * option.step };
  };
  const keyOf = (row: MenuRow): string => {
    const shape = row.kind === 'option' ? row.option.kind : '';
    return `${row.kind}:${row.id}:${shape}`;
  };

  const drawTabs = (): void => {
    const shown = shownTabs();
    if (!shown.some(({ id }) => id === current)) current = shown[0]?.id ?? '';
    const drawn = [...tabs.children].map((tab) => (tab as HTMLElement).dataset['tab']);
    if (JSON.stringify(drawn) !== JSON.stringify(shown.map(({ id }) => id))) {
      tabs.replaceChildren(...shown.map(({ id, label }) => {
        const tab = button('tab', label, () => show(id));
        tab.dataset['tab'] = id;
        tab.dataset['rustyKey'] = `tab-${id}`;
        tab.setAttribute('role', 'tab');
        tab.setAttribute('aria-controls', body.id);
        return tab;
      }));
    }
    for (const tab of tabs.children) tab.setAttribute('aria-selected', String((tab as HTMLElement).dataset['tab'] === current));
  };

  const drawPage = (catalogue: Catalogue): void => {
    const shown = arranged.get(current) ?? [];
    const keys = new Set(shown.flatMap((group) => group.rows.map(keyOf)));
    for (const [key, view] of rows) {
      if (keys.has(key)) continue;
      view.line.remove();
      rows.delete(key);
      if (lit === view) light(null);
    }
    for (const [name, box] of groups) {
      if (shown.some((group) => group.name === name)) continue;
      box.remove();
      groups.delete(name);
    }
    const put = (parent: Element, node: Element, at: number): void => {
      if (parent.children[at] !== node) parent.insertBefore(node, parent.children[at] ?? null);
    };
    let at = 0;
    if (current === 'video' && catalogue.presets?.length && !options.hide?.includes('presets')) {
      if (presets.childElementCount === 0) {
        presets.append(element('span', '', 'Picture'), ...catalogue.presets.map(({ id, label }) => {
          const preset = button('preset', label, () => send({ preset: id }));
          preset.dataset['rustyKey'] = `preset-${id}`;
          return preset;
        }));
      }
      put(body, presets, at++);
    } else presets.remove();
    let headed = false;
    for (const group of shown) {
      let box = groups.get(group.name);
      if (!box) {
        box = element('section', 'group');
        box.append(element('h3'));
        groups.set(group.name, box);
      }
      const heading = box.firstElementChild as HTMLElement;
      heading.textContent = group.label;
      heading.hidden = group.label === '';
      if (!headed && group.rows.some((row) => row.kind === 'action')) {
        headed = true;
        put(body, columns, at++);
      }
      put(body, box, at++);
      group.rows.forEach((row, index) => {
        const key = keyOf(row);
        let view = rows.get(key);
        if (!view) {
          view = buildRow(row, menu);
          rows.set(key, view);
        }
        view.update(row.kind === 'option' ? { ...row, option: fitted(row.option) } : row);
        put(box, view.line, index + 1);
      });
    }
    if (!headed) columns.remove();
    resetTab.hidden = !shown.some((group) => group.rows.some((row) => (row.kind === 'option' ? row.option.chosen : row.action.chosen)));
    light(lit);
  };

  const draw = (catalogue: Catalogue): void => {
    arranged = arrange(catalogue, options);
    root.classList.toggle('rusty-options--keys-only', catalogue.actions.every(({ gameDefault }) => gameDefault.button === null));
    drawTabs();
    const tab = ownTabs.get(current);
    if (own !== null && own.id !== current) {
      own.leave?.();
      own = null;
      body.replaceChildren();
    }
    if (tab) {
      if (own === null) {
        for (const view of rows.values()) view.line.remove();
        rows.clear();
        groups.clear();
        light(null);
        body.replaceChildren();
        resetTab.hidden = true;
        aside.hidden = true;
        own = { id: tab.id, leave: tab.mount(body) };
      }
    } else if (current === '') {
      body.replaceChildren(element('p', '', 'This game has no options.'));
      aside.hidden = true;
    } else {
      aside.hidden = false;
      drawPage(catalogue);
    }
    navigation.refresh();
    const first = entered ? null : firstRow();
    if (first) {
      entered = true;
      if (navigation.top()?.root === root) first.focus({ preventScroll: true });
    }
  };

  const firstRow = (): HTMLElement | null => body.querySelector<HTMLElement>('.rusty-options__row [data-rusty-key]');

  const show = (tab: string): void => {
    const catalogue = page.catalogue();
    if (!catalogue || tab === current) return;
    stopListening?.();
    const onTabs = tabs.contains(document.activeElement);
    current = tab;
    body.scrollTop = 0;
    draw(catalogue);
    if (current !== tab) return;
    const selected = tabs.querySelector<HTMLElement>('[aria-selected="true"]');
    ((onTabs ? null : firstRow() ?? reachable(body)[0]) ?? selected)?.focus({ preventScroll: true });
  };

  const askToReset = (): void => {
    const shown = (arranged.get(current) ?? []).flatMap((group) => group.rows);
    const chosen = shown.flatMap((row) => (row.kind === 'option' && row.option.chosen ? [row.id] : []));
    const keys = shown.flatMap((row) => (row.kind === 'action' && row.action.chosen ? [row.id] : []));
    ask('Put everything on this tab back to what the game starts with?', [
      {
        label: 'Put it back',
        press() {
          if (chosen.length > 0) send({ forget: chosen });
          // Together, or one would refuse another's.
          if (keys.length > 0) send({ forgetKeys: keys });
        },
      },
      { label: 'Leave it' },
    ]);
  };

  const unregister = navigation.register({
    name: 'options',
    root,
    layer: MENU_LAYER,
    hints,
    ...(options.onClose ? { back: options.onClose } : {}),
    tab(step) {
      const shown = shownTabs();
      const at = shown.findIndex(({ id }) => id === current);
      const next = shown[(at + step + shown.length) % Math.max(1, shown.length)];
      if (next) show(next.id);
    },
    button(name) {
      if (name === EMPTY_SLOT_BUTTON) document.activeElement?.dispatchEvent(new CustomEvent(EMPTY_EVENT));
      else if (name === MENU_BUTTON) options.onClose?.();
    },
    start: firstRow,
  });
  const narrow = (): void => {
    const rem = Number.parseFloat(getComputedStyle(document.documentElement).fontSize) || 16;
    root.classList.toggle('rusty-options--narrow', root.clientWidth < WIDE_REM * rem * textScale());
  };
  const measure = new ResizeObserver(narrow);
  measure.observe(root);
  const unsubscribe = page.subscribe((catalogue) => {
    narrow();
    if (stopListening === null) draw(catalogue);
  });
  const before = page.catalogue();
  if (before) draw(before);
  const refresh = (): Promise<void> => page.refresh().then(() => {
    if (!disposed) say(page.catalogue()?.stored === false ? 'Choices hold until the game closes.' : '');
  }, failed);
  void refresh();

  return {
    refresh,
    show,
    dispose() {
      if (disposed) return;
      disposed = true;
      stopListening?.();
      closeOver?.();
      own?.leave?.();
      unsubscribe();
      measure.disconnect();
      unregister();
      root.remove();
      if (!options.navigation) navigation.dispose();
      if (!options.options) page.dispose();
    },
  };
}
