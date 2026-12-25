import { mountDeveloperShell } from '@rusty-engine/live-debug';
import { addOptionsMenu, readPlayerOptions } from '@rusty-engine/options-menu';

const CONTRACT = 'impacts.hud.v1';
const PANEL = 'white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(12,12,16,.55)';
const ACTIONS = ['throw', 'nextThing', 'push', 'hammer', 'ironBalls', 'wallWhole'];
const MATERIALS = ['wood', 'stone', 'brick', 'metal', 'glass', 'bone', 'earth', 'crystal'];

export function mountProductUi(root, context) {
  const layer = document.createElement('div');
  layer.style.cssText = 'position:absolute;inset:0;pointer-events:none;color:#e9e4da;font:13px ui-monospace,monospace';
  const reticle = document.createElement('div');
  reticle.style.cssText = 'position:absolute;left:50%;top:50%;width:6px;height:6px;margin:-3px 0 0 -3px;border-radius:3px;background:rgba(255,240,215,.85)';
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:12px;bottom:12px;' + PANEL;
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

  // The keys as the player has them now, and the Engine's options menu with a tab of this yard's own.
  const options = readPlayerOptions(context);
  const drawKeys = ({ actions }) => {
    keys.textContent = [
      ...ACTIONS.map((id) => `${options.label(id).padEnd(12)} ${actions.find((action) => action.id === id)?.label ?? id}`),
      'Esc          options',
      'F3           tune the sounds',
    ].join('\n');
  };
  options.subscribe(drawKeys);
  options.refresh().catch(() => {});
  const menu = addOptionsMenu(root, {
    context,
    options,
    tabs: ['game', 'video', 'sound', 'controls', { id: 'materials', label: 'Materials', mount: drawMaterials }],
  });

  // The Engine's tunables panel, over what Sounds.cs lets one tune.
  const shell = mountDeveloperShell(root, { panels: [{ kind: 'tunables' }] });
  const onKey = (event) => {
    if (event.code === 'F3' && !event.repeat) void shell.toggle();
  };
  window.addEventListener('keydown', onKey);

  return { dispose() { window.removeEventListener('keydown', onKey); shell.dispose(); menu.dispose(); options.dispose(); unsubscribe(); layer.remove(); } };
}

function drawMaterials(host) {
  const words = document.createElement('p');
  words.textContent = 'The strips of the ground, from the left as you come in. Each sounds as what it is.';
  const list = document.createElement('ol');
  list.append(...MATERIALS.map((name) => Object.assign(document.createElement('li'), { textContent: name })));
  host.append(words, list);
}
