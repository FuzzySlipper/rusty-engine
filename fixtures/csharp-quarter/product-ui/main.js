const CONTRACT = 'quarter.hud.v1';
const PANEL = 'white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(12,12,16,.58)';
const KEYS = [
  ['WASD', 'fly or walk, Shift faster'], ['Q  1–0', 'the visitor\'s eyes, and views'], ['Left', 'shoot a hole'], ['Right', 'hold a torch to it'], ['G', 'throw a grenade'],
  ['O', 'spill lamp oil'], ['E', 'the door ahead'], ['F', 'light the spilt powder'], ['U', 'the sluice'], ['B', 'ring the bell'], ['K', 'the lamp falls'], ['L', 'lightning'], ['P V N', 'rain, wind, night'], ['H', 'the show'], ['R', 'start over'],
];

export function mountProductUi(root, context) {
  const layer = document.createElement('div');
  layer.style.cssText = 'position:absolute;inset:0;pointer-events:none;color:#ece6da;font:13px ui-monospace,monospace';
  const reticle = document.createElement('div');
  reticle.style.cssText = 'position:absolute;left:50%;top:50%;width:6px;height:6px;margin:-3px 0 0 -3px;border-radius:3px;background:rgba(255,245,230,.7)';
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:12px;bottom:12px;' + PANEL;
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(8)}${does}`).join('\n');
  const readout = document.createElement('div');
  readout.dataset.fixtureHud = 'quarter';
  readout.style.cssText = 'position:absolute;right:12px;top:12px;text-align:right;' + PANEL;
  layer.append(reticle, keys, readout);
  root.append(layer);

  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    readout.textContent = [
      `${value.calm} at home, ${value.flee} flee, ${value.down} down, ${value.out} out`,
      `${value.burning} voxels burn, ${value.megawatts.toFixed(1)} MW, ${value.smoke.toFixed(0)} g of smoke`,
      `${value.cellar.toFixed(1)} m³ in the tavern's cellar, ${value.kegs} kegs of powder`,
      `wind ${value.wind.toFixed(0)} m/s, rain ${value.rain.toFixed(0)} mm/h`,
      `update ${value.update.toFixed(1)} ms` + (value.behind > 0.5 ? `, ${value.behind.toFixed(1)} s behind` : ''),
    ].join('\n');
  }) ?? (() => {});

  return { dispose() { unsubscribe(); layer.remove(); } };
}
