import { addOptionsMenu } from '@rusty-engine/options-menu';

const CONTRACT = 'cube-look.hud.v1';
const PANEL = 'white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(12,12,16,.55)';
const KEYS = [
  ['1 2 3', 'hall, cave, cottage'], ['T', 'hall: plain, light, rich'], ['C', 'hall: cut in half cubes, or not'],
  ['V', 'next view, then walk'],
  ['WASD', 'walk'], ['Shift', 'run'], ['Space', 'jump'], ['F', 'fly'], ['G', 'be walked round, shooting'],
  ['Left', 'shoot'], ['Right', 'blast'], ['R', 'build it again'], ['Esc', 'options'],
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
  root.append(layer);
  const menu = addOptionsMenu(root, { context });

  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    // A named view is for looking.
    reticle.hidden = value.view !== '';
    keys.hidden = value.view !== '';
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
      menu.dispose();
      layer.remove();
    },
  };
}
