const CONTRACT = 'smoke-house.hud.v1';
const PANEL = 'white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(12,12,16,.55)';
const KEYS = [
  ['WASD', 'fly'], ['Shift', 'faster'], ['Left', 'shoot the wall'],
  ['F', 'fire'], ['E', 'door'], ['V', 'vent'], ['G', 'smoke grenade'], ['M', 'mend the wall'],
  ['1–4', 'views'], ['H', 'the show'], ['R', 'start over'],
];

export function mountProductUi(root, context) {
  const layer = document.createElement('div');
  layer.style.cssText = 'position:absolute;inset:0;pointer-events:none;color:#e9e4da;font:13px ui-monospace,monospace';
  const reticle = document.createElement('div');
  reticle.style.cssText = 'position:absolute;left:50%;top:50%;width:6px;height:6px;margin:-3px 0 0 -3px;border-radius:3px;background:rgba(255,240,215,.7)';
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:12px;bottom:12px;' + PANEL;
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(6)}${does}`).join('\n');
  const readout = document.createElement('div');
  readout.dataset.fixtureHud = 'smoke-house';
  readout.style.cssText = 'position:absolute;right:12px;top:12px;text-align:right;' + PANEL;
  layer.append(reticle, keys, readout);
  root.append(layer);

  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    readout.textContent = [
      value.inside
        ? `here ${value.smoke.toFixed(2)} g/m³, ${value.warmth.toFixed(0)} K warm, draught ${value.draught.toFixed(2)} m/s`
        : 'outside',
      `the lamp shows ${(value.lamp * 100).toFixed(0)}% through`,
      `smoke ${value.held.toFixed(1)} g of ${value.given.toFixed(1)} given, ${value.gone.toFixed(1)} gone out`,
      `${value.cells} cells, ${value.step.toFixed(2)} ms a step, ${(value.load * 100).toFixed(1)}% of a core`,
    ].join('\n');
  }) ?? (() => {});

  return { dispose() { unsubscribe(); layer.remove(); } };
}
