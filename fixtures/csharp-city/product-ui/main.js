const KEYS = [
  ['W A S D', 'walk'], ['shift', 'run'], ['mouse', 'look about'], ['1 2 3', 'street, market, roofs'],
  ['P', 'walk through the town'], ['T', 'noon or night'], ['L', 'the lantern in your hand'],
];

export function mountProductUi(root) {
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:14px;bottom:14px;pointer-events:none;white-space:pre;padding:9px 12px;border-radius:6px;'
    + 'color:#eef2f5;background:rgba(10,16,24,.5);font:13px/18px ui-monospace,monospace';
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(9)}${does}`).join('\n');
  root.append(keys);
  return { dispose: () => keys.remove() };
}
