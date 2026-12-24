const CONTRACT = 'fire.hud.v1';
const PANEL = 'white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(12,12,16,.55)';
const KEYS = [
  ['WASD', 'fly'], ['Shift', 'faster'], ['Left', 'hold a torch to it'],
  ['G', 'splash water'], ['O', 'pour oil'], ['1–4', 'views'], ['F', 'house or field'], ['H', 'the show'], ['R', 'start over'],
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
  readout.dataset.fixtureHud = 'fire';
  readout.style.cssText = 'position:absolute;right:12px;top:12px;text-align:right;' + PANEL;
  layer.append(reticle, keys, readout);
  root.append(layer);

  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    readout.textContent = [
      `${value.burning} places on fire, ${(value.watts / 1e6).toFixed(2)} MW, ${value.burnt} burnt away`,
      `here ${(value.glare / 1000).toFixed(1)} kW/m² of glare, ${value.warmth.toFixed(0)} K warm, ${value.smoke.toFixed(2)} g/m³ of smoke`,
      `the fire takes ${(value.load * 100).toFixed(1)}% of a core`,
    ].join('\n');
  }) ?? (() => {});

  return { dispose() { unsubscribe(); layer.remove(); } };
}
