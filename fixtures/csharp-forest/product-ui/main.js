const KEYS = [
  ['WASD', 'walk'], ['Shift', 'run'], ['mouse', 'look'], ['F', 'fell the tree ahead'],
  ['1–6', 'views'], ['Q', 'walk from here'], ['V', 'how trees are drawn'],
];

export function mountProductUi(root) {
  const keys = document.createElement('output');
  keys.dataset.fixtureHud = 'forest';
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(7)}${does}`).join('\n');
  keys.style.cssText = 'position:absolute;left:12px;bottom:12px;white-space:pre;padding:8px 10px;border-radius:6px;pointer-events:none;'
    + 'color:#eee;background:rgba(12,14,12,.45);font:12px/16px ui-monospace,monospace';
  root.append(keys);
  return { dispose: () => keys.remove() };
}
