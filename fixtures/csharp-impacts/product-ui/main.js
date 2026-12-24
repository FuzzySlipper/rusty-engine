import { mountDeveloperShell } from '@rusty-engine/live-debug';

const CONTRACT = 'impacts.hud.v1';
const PANEL = 'white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(12,12,16,.55)';
const KEYS = [
  ['WASD', 'walk'], ['Shift', 'run'], ['Space', 'jump'], ['1–0, C', 'choose a thing'], ['Left', 'throw it'],
  ['Right', 'push what is near'], ['F', 'hammer it'], ['E', 'iron balls at the wall'], ['M', 'hear nothing, or all'], ['R', 'reset'],
  ['F3', 'tune the sounds'],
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
  readout.dataset.fixtureHud = 'impacts';
  readout.style.cssText = 'position:absolute;right:12px;top:12px;text-align:right;' + PANEL;
  layer.append(reticle, keys, readout);
  root.append(layer);

  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    readout.textContent = [
      `throwing: ${value.thing}`,
      value.heard ? value.last : 'silent',
      `${value.contacts} contacts, ${value.blows} heard, at most ${value.mostBlows}`,
      `step ${value.stepMilliseconds.toFixed(2)} ms`,
    ].join('\n');
  }) ?? (() => {});

  // The Engine's tunables panel, over what Sounds.cs lets one tune.
  const shell = mountDeveloperShell(root, { panels: [{ kind: 'tunables' }] });
  const onKey = (event) => {
    if (event.code === 'F3' && !event.repeat) void shell.toggle();
  };
  window.addEventListener('keydown', onKey);

  return { dispose() { window.removeEventListener('keydown', onKey); shell.dispose(); unsubscribe(); layer.remove(); } };
}
