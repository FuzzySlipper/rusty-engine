import { addOptionsMenu } from '@rusty-engine/options-menu';

const KEYS = [
  ['1 2 3 4', 'watch from behind, the side, the front, a quarter'], ['H', 'start the walk again'], ['T', 'put her elsewhere'],
  ['Esc', 'options: Cloth simulation under Video'],
];

export function mountProductUi(root, context) {
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:14px;bottom:14px;pointer-events:none;white-space:pre;padding:9px 12px;border-radius:6px;'
    + 'color:#eef2f5;background:rgba(10,16,24,.5);font:13px/18px ui-monospace,monospace';
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(9)}${does}`).join('\n');
  root.append(keys);
  // She walks on behind the menu, so a choice shows on her as it is made.
  const menu = addOptionsMenu(root, { context, pauses: false });
  return {
    dispose() {
      menu.dispose();
      keys.remove();
    },
  };
}
