const CONTRACT = 'soft-ground.hud.v1';
const PANEL = 'white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(12,12,16,.55)';
const KEYS = [
  ['1–4', 'views'], ['E', 'on foot, or fly'], ['WASD', 'go'], ['Shift', 'faster'], ['Left', 'throw a crate'],
  ['F', 'snowfall'], ['P', 'the walkers stand'], ['R', 'untrodden'],
];

export function mountProductUi(root, context) {
  const layer = document.createElement('div');
  layer.style.cssText = 'position:absolute;inset:0;pointer-events:none;color:#e9e4da;font:13px ui-monospace,monospace';
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:12px;bottom:12px;' + PANEL;
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(6)}${does}`).join('\n');
  const readout = document.createElement('div');
  readout.dataset.fixtureHud = 'soft-ground';
  readout.style.cssText = 'position:absolute;right:12px;top:12px;text-align:right;' + PANEL;
  layer.append(keys, readout);
  root.append(layer);

  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    readout.textContent = [
      `${value.tiles} tiles of marks, ${value.kilobytes.toFixed(0)} KiB`,
      `the ground here is ${(value.pressed * 100).toFixed(1)} cm trodden down`,
      `${value.afoot ? 'on foot' : 'flying'}${value.snows ? ', snow falls' : ''}`,
    ].join('\n');
  }) ?? (() => {});

  return { dispose() { unsubscribe(); layer.remove(); } };
}
