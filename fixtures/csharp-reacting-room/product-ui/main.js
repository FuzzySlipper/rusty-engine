const CONTRACT = 'room.hud.v1';
const PANEL = 'position:absolute;white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(10,14,18,.6)';
const KEYS = [
  ['WASD', 'fly, Shift faster'], ['Left', 'hold a flame to it'], ['O', 'spill oil there'], ['B', 'a charge there'], ['F', 'burst main'],
  ['E', 'door'], ['K', 'storm'], ['1 2 3', 'front, inside, above'], ['H', 'the show'], ['J', 'with the door shut'], ['L', 'a flood'], ['R', 'start over'],
];

export function mountProductUi(root, context) {
  const layer = document.createElement('div');
  layer.style.cssText = 'position:absolute;inset:0;pointer-events:none;color:#e6edf0;font:13px ui-monospace,monospace';
  const reticle = document.createElement('div');
  reticle.style.cssText = 'position:absolute;left:50%;top:50%;width:6px;height:6px;margin:-3px 0 0 -3px;border-radius:3px;background:rgba(235,250,255,.7)';
  const keys = document.createElement('div');
  keys.style.cssText = PANEL + ';left:12px;bottom:12px';
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(7)}${does}`).join('\n');
  const readout = document.createElement('div');
  readout.dataset.fixtureHud = 'room';
  readout.style.cssText = PANEL + ';right:12px;top:12px;text-align:right';
  layer.append(reticle, keys, readout);
  root.append(layer);

  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    readout.textContent = [
      `${value.burning} burn, ${(value.watts / 1e6).toFixed(2)} MW`,
      `${value.smoke.toFixed(0)} g of smoke, ${value.water.toFixed(1)} m³ of water`,
      `here ${value.breathes.toFixed(2)} g/m³, ${value.warmth.toFixed(0)} K warmer, ${(value.glare / 1000).toFixed(1)} kW/m²${value.under > 0 ? `, ${value.under.toFixed(2)} m under` : ''}`,
      `${(value.load * 100).toFixed(1)}% of a core`,
    ].join('\n');
  }) ?? (() => {});

  return { dispose() { unsubscribe(); layer.remove(); } };
}
