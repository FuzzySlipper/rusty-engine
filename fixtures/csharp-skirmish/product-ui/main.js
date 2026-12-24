const CONTRACT = 'skirmish.hud.v1';
const PANEL = 'white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(12,12,16,.55)';
const KEYS = [
  ['WASD', 'walk'], ['Shift', 'run'], ['Left', 'fire a musket'],
  ['F', 'a volley'], ['G', 'the guns'], ['B', 'battle'], ['C', 'cease fire'],
  ['R', 'the runner'], ['X', 'clear the smoke'], ['↑ ↓', 'more and less wind'], ['1–9', 'views'],
];

export function mountProductUi(root, context) {
  const layer = document.createElement('div');
  layer.style.cssText = 'position:absolute;inset:0;pointer-events:none;color:#e9e4da;font:13px ui-monospace,monospace';
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:12px;bottom:12px;' + PANEL;
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(6)}${does}`).join('\n');
  const readout = document.createElement('div');
  readout.dataset.fixtureHud = 'skirmish';
  readout.style.cssText = 'position:absolute;right:12px;top:12px;text-align:right;' + PANEL;
  layer.append(keys, readout);
  root.append(layer);

  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    readout.textContent = [
      `of the other line, ${(value.eye * 100).toFixed(0)}% shows from here`,
      `and ${(value.line * 100).toFixed(0)}% from the red line`,
      `${value.burnt.toFixed(1)} kg of powder burnt, ${value.clouds} clouds`,
      `wind ${value.wind.toFixed(1)} m/s`,
    ].join('\n');
  }) ?? (() => {});

  return { dispose() { unsubscribe(); layer.remove(); } };
}
