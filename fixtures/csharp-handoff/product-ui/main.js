const CONTRACT = 'handoff.hud.v1';
const PANEL = 'white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(12,14,18,.55)';
const KEYS = [
  ['N P', 'next scene, the one before'], ['R', 'again'], ['G', 'another two people'], ['V', 'another view'],
  ['B', 'a barrel in the way'], ['C', 'take all barrels away'], ['X', 'call it off'],
];

export function mountProductUi(root, context) {
  const layer = document.createElement('div');
  layer.style.cssText = 'position:absolute;inset:0;pointer-events:none;color:#e9e6de;font:13px ui-monospace,monospace';
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:12px;bottom:12px;' + PANEL;
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(5)}${does}`).join('\n');
  const readout = document.createElement('div');
  readout.dataset.fixtureHud = 'handoff';
  readout.style.cssText = 'position:absolute;right:12px;top:12px;text-align:right;' + PANEL;
  layer.append(keys, readout);
  root.append(layer);

  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    readout.textContent = [
      `${value.scene}: the ${value.giver} gives, the ${value.receiver} takes`,
      `${value.phase}${value.outcome === 'Open' ? '' : `, ${value.outcome}`}; the ${value.carrier} has the cup`,
      value.last,
      `last search for a place ${value.search.toFixed(1)} ms`,
    ].join('\n');
  }) ?? (() => {});

  return { dispose() { unsubscribe(); layer.remove(); } };
}
