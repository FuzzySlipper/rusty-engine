const CONTRACT = 'coastline.hud.v1';
const PANEL = 'white-space:pre;line-height:18px;padding:9px 12px;border-radius:6px;background:rgba(10,16,24,.5)';
const ALWAYS = [['mouse', 'look about'], ['J', 'make the whole trip by itself'], ['T', 'storm or clear evening'], ['R', 'start again']];
const KEYS = {
  steers: [['W S', 'engine ahead, astern'], ['A D', 'rudder'], ['G', 'anchor'], ['E', 'leave the wheel']],
  aboard: [['W A S D', 'walk'], ['Space', 'jump, over the rail too'], ['E', 'take the ladder, or the wheel'], ['G', 'anchor']],
  climbs: [['W S', 'up, down'], ['Space', 'jump off'], ['E', 'let go']],
  swims: [['W A S D', 'swim'], ['Space C', 'up, down'], ['E', 'climb out, onto the raft or the ship']],
  walks: [['W A S D', 'walk'], ['Space', 'jump'], ['F', 'fell the tree ahead']],
};

export function mountProductUi(root, context) {
  const layer = document.createElement('div');
  layer.style.cssText = 'position:absolute;inset:0;pointer-events:none;color:#eef2f5;font:13px ui-monospace,monospace';
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:14px;bottom:14px;' + PANEL;
  const log = document.createElement('div');
  log.dataset.fixtureHud = 'coastline';
  log.style.cssText = 'position:absolute;right:14px;bottom:14px;text-align:right;' + PANEL;
  const title = document.createElement('div');
  title.style.cssText = 'position:absolute;left:0;right:0;bottom:7%;text-align:center;font:20px Georgia,serif;letter-spacing:.04em;text-shadow:0 1px 6px rgba(0,0,0,.7)';
  layer.append(keys, log, title);
  root.append(layer);

  // The keys reach the game once the view has the mouse, which takes a click.
  let leg = '';
  const say = () => { title.textContent = leg || (document.pointerLockElement ? '' : 'click, and the ship is yours'); };
  document.addEventListener('pointerlockchange', say);
  say();

  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    const watching = value.leg !== '';
    keys.hidden = watching;
    log.hidden = watching;
    leg = watching ? value.leg : '';
    say();
    keys.textContent = [...KEYS[value.does], ...ALWAYS].map(([key, does]) => `${key.padEnd(9)}${does}`).join('\n');
    log.textContent = [
      `${value.knots.toFixed(1)} knots, engine ${(value.throttle * 100).toFixed(0)}%`,
      value.anchored ? 'at anchor' : 'under way',
      `wind ${value.wind.toFixed(0)} m/s, waves ${value.waves.toFixed(1)} m`,
    ].join('\n');
  }) ?? (() => {});

  return { dispose() { unsubscribe(); document.removeEventListener('pointerlockchange', say); layer.remove(); } };
}
