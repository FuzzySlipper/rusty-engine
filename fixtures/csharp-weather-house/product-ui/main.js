const CONTRACT = 'weather-house.hud.v1';
const PANEL = 'white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(12,12,16,.55)';
const KEYS = [
  ['WASD', 'fly'], ['Shift', 'faster'], ['Left', 'shoot the roof or a wall'],
  ['V', 'wind: none, a breeze, a gale'], ['T', 'turn the wind'], ['P', 'rain'], ['N', 'a cold night'],
  ['F', 'fire'], ['E, B', 'front and back door'], ['G', 'fill with smoke'], ['M', 'mend'],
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
  readout.dataset.fixtureHud = 'weather-house';
  readout.style.cssText = 'position:absolute;right:12px;top:12px;text-align:right;' + PANEL;
  layer.append(reticle, keys, readout);
  root.append(layer);

  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    readout.textContent = [
      `wind ${value.wind.toFixed(1)} m/s, rain ${value.rain.toFixed(0)} mm/h` + (value.cold ? `, ${value.cold.toFixed(0)} K colder outside` : ''),
      `in at the front door ${value.front.toFixed(1)} m/s, out at the back ${value.back.toFixed(1)}`,
      `smoke ${value.held.toFixed(1)} g, ${value.leaving.toFixed(2)} g/s leaving`,
      `rain water ${value.water.toFixed(1)} l`,
      `${value.cells} cells, ${value.step.toFixed(2)} ms a step, ${(value.load * 100).toFixed(1)}% of a core`,
    ].join('\n');
  }) ?? (() => {});

  return { dispose() { unsubscribe(); layer.remove(); } };
}
