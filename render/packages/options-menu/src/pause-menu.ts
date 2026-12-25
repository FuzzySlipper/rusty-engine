import { mountScreenNavigation } from '@rusty-engine/screen-navigation';

import { element } from './dom.js';
import { mountOptionsMenu, type OptionsMenu, type OptionsMenuOptions } from './menu.js';
import { readPlayerOptions } from './page-options.js';
import { installStyle } from './style.js';

export interface PauseMenuOptions extends Omit<OptionsMenuOptions, 'onClose'> {
  /** The game stands while the menu is open; true when omitted. */
  readonly pauses?: boolean;
  /** Called as the menu opens, however it was opened: for a game that holds its own world. */
  readonly onOpen?: () => void;
  /** Called as the menu closes. */
  readonly onClose?: () => void;
}

export interface PauseMenu {
  open(tab?: string): void;
  close(): void;
  isOpen(): boolean;
  /** Reads the options again, as after the game declared others. */
  refresh(): Promise<void>;
  dispose(): void;
}

/** Kept for the tab while its menu has the game stand. */
const STANDS = 'rusty-options-stands';

/**
 * The options menu as a whole: over the game, opened and closed with Escape
 * or a controller's Menu button, with the game standing meanwhile. A game's
 * own screen that takes Escape cancels the key event, and the menu stays shut.
 */
export function addOptionsMenu(root: HTMLElement, options: PauseMenuOptions): PauseMenu {
  const { context, pauses = true } = options;
  installStyle(root.ownerDocument);
  // From the start, so that the interface has the player's size before the
  // menu has ever been open.
  const page = options.options ?? readPlayerOptions(context, options.transport);
  if (!options.options) page.refresh().catch(() => undefined);
  const navigation = options.navigation ?? mountScreenNavigation(context, { switchesMode: true });
  const overlay = element('div');
  overlay.className = 'rusty-options-overlay';
  overlay.dataset['rustyUiInteractive'] = '';
  overlay.setAttribute('role', 'dialog');
  overlay.setAttribute('aria-modal', 'true');
  overlay.hidden = true;
  root.append(overlay);
  let menu: OptionsMenu | null = null;
  let paused = false;
  // The last answer still says that the game stands while it is let go on.
  let resuming = false;
  // A page that saw the game running knows that a later pause is somebody
  // else's. Before that nothing else may be left to let it go on.
  let sawRunning = false;
  // The page was loaded again with the menu open.
  let stoodBefore = sessionStorage.getItem(STANDS) !== null;

  const close = (): void => {
    if (menu === null) return;
    menu.dispose();
    menu = null;
    overlay.hidden = true;
    if (paused) {
      paused = false;
      sessionStorage.removeItem(STANDS);
      resuming = true;
      context.lifecycle?.resume().catch(() => undefined).finally(() => { resuming = false; });
    }
    options.onClose?.();
  };
  const open = (tab?: string): void => {
    if (menu === null) {
      overlay.hidden = false;
      const state = pauses ? (resuming ? 'running' : context.lifecycle?.state()) : null;
      if (state === 'running') context.lifecycle?.pause().catch(() => undefined);
      paused = state === 'running' || (state === 'paused' && !sawRunning);
      if (paused) sessionStorage.setItem(STANDS, '');
      menu = mountOptionsMenu(overlay, { ...options, navigation, options: page, onClose: close });
      options.onOpen?.();
    }
    if (tab !== undefined) menu.show(tab);
  };

  const onState = (state: ReturnType<NonNullable<typeof context.lifecycle>['state']>): void => {
    sawRunning ||= state === 'running';
    if (state === null || !stoodBefore) return;
    stoodBefore = false;
    if (state === 'paused' && pauses) {
      open();
      paused = true;
    } else if (!paused) sessionStorage.removeItem(STANDS);
  };
  const endState = context.lifecycle?.subscribe(onState);
  onState(context.lifecycle?.state() ?? null);

  const onEscape = (event: KeyboardEvent): void => {
    if (event.code !== 'Escape' || event.repeat || event.defaultPrevented || navigation.top() !== null) return;
    event.preventDefault();
    open();
  };
  // Escape in a mouselook game ends the pointer lock, and the page gets no key.
  const onLockChange = (): void => {
    if (document.pointerLockElement === null && context.ui.active() && navigation.top() === null
      && context.ui.interactionMode() === 'gameplay' && context.ui.cursorMode() === 'pointer-lock') open();
  };
  window.addEventListener('keydown', onEscape);
  document.addEventListener('pointerlockchange', onLockChange);
  const endMenuButton = context.input?.onMenuButton(() => {
    if (navigation.top() === null) open();
  });

  return {
    open,
    close,
    isOpen: () => menu !== null,
    refresh: async () => {
      await page.refresh();
    },
    dispose() {
      close();
      window.removeEventListener('keydown', onEscape);
      document.removeEventListener('pointerlockchange', onLockChange);
      endMenuButton?.();
      endState?.();
      overlay.remove();
      if (!options.navigation) navigation.dispose();
      if (!options.options) page.dispose();
    },
  };
}
