const CONTRACT = 'crowds.hud.v1';
const PANEL = 'white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(12,14,18,.55)';
const KEYS = [
  ['1', 'market'], ['2', 'jam at a door'], ['3', 'panic'], ['4', 'company'], ['C', 'twice as many people'],
  ['O', 'side door of the hall'], ['L', 'front door of the hall'], ['H', 'company halts, marches on'],
  ['F', 'on foot or flying'], ['WASD', 'move'], ['Shift', 'faster'],
];

export function mountProductUi(root, context) {
  const layer = document.createElement('div');
  layer.style.cssText = 'position:absolute;inset:0;pointer-events:none;color:#e9e6de;font:13px ui-monospace,monospace';
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:12px;bottom:12px;' + PANEL;
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(6)}${does}`).join('\n');
  const readout = document.createElement('div');
  readout.dataset.fixtureHud = 'crowds';
  readout.style.cssText = 'position:absolute;right:12px;top:12px;text-align:right;' + PANEL;
  layer.append(keys, readout);
  root.append(layer);

  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    readout.textContent = [
      `${value.scene}: ${value.bodies} bodies, ${value.walking} walk, ${value.waiting} wait their turn`,
      ...(value.scene === 'door' ? [`${value.cameOut} came out of the hall`] : []),
      `a step of all of them ${value.step.toFixed(2)} ms`,
    ].join('\n');
  }) ?? (() => {});

  return { dispose() { unsubscribe(); layer.remove(); } };
}
