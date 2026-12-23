const CONTRACT = 'voxel-bodies.hud.v1';
const PANEL = 'white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(12,12,16,.55)';
const KEYS = [
  ['WASD', 'walk'], ['Shift', 'run'], ['Space', 'jump'],
  ['Left', 'rounds'], ['Right', 'spread'], ['E', 'blast'],
  ['F', 'drone'], ['V', 'drawing'], ['1–4', 'views'], ['5', 'walk through'], ['Q', 'back to walking'],
  ['H', 'hero sequence'], ['R', 'reset'],
];

export function mountProductUi(root, context) {
  const layer = document.createElement('div');
  layer.style.cssText = 'position:absolute;inset:0;pointer-events:none;color:#e9e4da;font:13px ui-monospace,monospace';
  const reticle = document.createElement('div');
  reticle.style.cssText = 'position:absolute;left:50%;top:50%;width:6px;height:6px;margin:-3px 0 0 -3px;border-radius:3px;background:rgba(255,240,215,.85)';
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:12px;bottom:12px;' + PANEL;
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(6)}${does}`).join('\n');
  const readout = document.createElement('div');
  readout.dataset.fixtureHud = 'voxel-bodies';
  readout.style.cssText = 'position:absolute;right:12px;top:12px;text-align:right;' + PANEL;
  layer.append(reticle, keys, readout);
  root.append(layer);

  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    const walking = value.view === 'walker';
    // The hero sequence is for watching.
    reticle.hidden = !walking;
    keys.hidden = value.hero > 0;
    readout.textContent = [
      `drawn as ${value.drawing}`,
      `bodies ${value.bodies}, loose ${value.loose}`,
      `cells shot away ${value.destroyed}`,
      `last hit ${value.lastDestroyed} cells, ${value.lastPieces} pieces, ${value.hitMilliseconds.toFixed(2)} ms`,
      `solver ${value.solverMilliseconds.toFixed(2)} ms, drawing work ${value.drawingMilliseconds.toFixed(2)} ms`,
      ...(walking ? [] : [`view: ${value.view}${value.hero > 0 ? `, step ${value.hero}` : ''}`]),
    ].join('\n');
  }) ?? (() => {});

  return { dispose() { unsubscribe(); layer.remove(); } };
}
