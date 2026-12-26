const CONTRACT = 'objects.hud.v1';
const PANEL = 'position:absolute;white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(16,12,10,.6)';
const KEYS = [
  ['WASD', 'walk, Shift faster, Space jump'], ['Left', 'shoot'], ['Right', 'kick'], ['E', 'open a door or a lid'], ['F', 'hold a flame to it'], ['O', 'spill oil there'],
  ['B', 'a charge there'], ['K L', 'save, load'], ['1 to 7', 'look from a place, 0 walk'], ['H', 'the show'], ['R', 'start over'],
];

export function mountProductUi(root, context) {
  const layer = document.createElement('div');
  layer.style.cssText = 'position:absolute;inset:0;pointer-events:none;color:#f0e8da;font:13px ui-monospace,monospace';
  const reticle = document.createElement('div');
  reticle.style.cssText = 'position:absolute;left:50%;top:50%;width:6px;height:6px;margin:-3px 0 0 -3px;border-radius:3px;background:rgba(255,240,215,.8)';
  const keys = document.createElement('div');
  keys.style.cssText = PANEL + ';left:12px;bottom:12px';
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(8)}${does}`).join('\n');
  const readout = document.createElement('div');
  readout.dataset.fixtureHud = 'objects';
  readout.style.cssText = PANEL + ';right:12px;top:12px;text-align:right';
  layer.append(reticle, keys, readout);
  root.append(layer);

  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    // A fixed view and the show are for looking.
    reticle.hidden = !value.walks;
    keys.hidden = !value.walks;
    readout.textContent = [
      `${value.things} things, ${value.whole} whole`,
      `${value.bodies} bodies, ${value.awake} awake`,
      `${value.lit} lamps lit${value.burning ? `, ${value.burning} cubes burn` : ''}`,
      ...(value.said ? [value.said] : []),
    ].join('\n');
  }) ?? (() => {});

  return { dispose() { unsubscribe(); layer.remove(); } };
}
