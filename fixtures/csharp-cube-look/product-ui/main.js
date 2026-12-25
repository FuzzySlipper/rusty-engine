const CONTRACT = 'cube-look.hud.v1';
const PANEL = 'white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(12,12,16,.55)';
const KEYS = [
  ['1 2 3', 'hall, cave, cottage'], ['T', 'hall: plain, light, rich'], ['C', 'hall: cut in half cubes, or not'],
  ['V', 'next view, then walk'],
  ['WASD', 'walk'], ['Shift', 'run'], ['Space', 'jump'], ['F', 'fly'], ['G', 'be walked round, shooting'],
  ['Left', 'shoot'], ['Right', 'blast'], ['R', 'build it again'],
];

export function mountProductUi(root, context) {
  const layer = document.createElement('div');
  layer.style.cssText = 'position:absolute;inset:0;pointer-events:none;color:#e9e4da;font:13px ui-monospace,monospace';
  const reticle = document.createElement('div');
  reticle.style.cssText = 'position:absolute;left:50%;top:50%;width:6px;height:6px;margin:-3px 0 0 -3px;border-radius:3px;background:rgba(255,240,215,.85)';
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:12px;bottom:12px;' + PANEL;
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(7)}${does}`).join('\n');
  const readout = document.createElement('div');
  readout.dataset.fixtureHud = 'cube-look';
  readout.style.cssText = 'position:absolute;right:12px;top:12px;text-align:right;' + PANEL;
  layer.append(reticle, keys, readout);
  // The Engine's video options, as a game's menu has them: "Distant cubes"
  // and "Surface relief" under Quality.
  const toggle = document.createElement('button');
  toggle.textContent = 'Video options';
  toggle.className = 'cube-look-video-options-toggle';
  toggle.style.cssText = 'position:absolute;left:12px;top:12px;font:15px system-ui;padding:8px 12px';
  const holder = document.createElement('div');
  holder.style.cssText = 'position:absolute;left:12px;top:56px;max-height:calc(100% - 68px);overflow:auto';
  let panel = null;
  toggle.addEventListener('click', async () => {
    if (panel) {
      panel.dispose();
      panel = null;
      return;
    }
    const { mountVideoOptions } = await import('@rusty-engine/video-options');
    panel = await mountVideoOptions(holder, {});
  });
  root.append(layer, toggle, holder);

  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    // A named view is for looking.
    reticle.hidden = value.view !== '';
    keys.hidden = value.view !== '';
    toggle.hidden = value.view !== '' && !panel;
    readout.textContent = [
      `${value.scene}${value.relief ? `, ${value.relief} relief` : ''}`,
      ...(value.building ? [`building ${value.building} …`] : []),
      ...(value.view ? [`view: ${value.view}`] : value.flies ? ['flying'] : []),
      ...(value.gone > 0 ? [`last hit ${value.gone} cubes in ${value.hitMilliseconds.toFixed(1)} ms, ${value.pieces} loose`] : []),
    ].join('\n');
  }) ?? (() => {});

  return {
    dispose() {
      unsubscribe();
      panel?.dispose();
      for (const element of [layer, toggle, holder]) element.remove();
    },
  };
}
