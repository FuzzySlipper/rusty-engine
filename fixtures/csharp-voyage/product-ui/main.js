const CONTRACT = 'voyage.hud.v1';
const PANEL = 'white-space:pre;line-height:18px;padding:9px 12px;border-radius:6px;background:rgba(10,16,24,.5)';
const KEYS = [
  ['W S', 'engine ahead, astern'], ['A D', 'rudder'], ['mouse', 'look about'],
  ['1–9', 'views'], ['C', 'next view'], ['F', 'next weather'], ['T', 'noon or sunset'],
  ['P', 'sail the passage'], ['O', 'watch the ship'], ['R', 'back to the cove'],
];

export function mountProductUi(root, context) {
  const layer = document.createElement('div');
  layer.style.cssText = 'position:absolute;inset:0;pointer-events:none;color:#eef2f5;font:13px ui-monospace,monospace';
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:14px;bottom:14px;' + PANEL;
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(7)}${does}`).join('\n');
  const log = document.createElement('div');
  log.dataset.fixtureHud = 'voyage';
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
    const watching = value.route !== '';
    // A route is for watching.
    keys.hidden = watching;
    log.hidden = watching;
    leg = watching ? value.leg : '';
    say();
    log.textContent = [
      `${value.knots.toFixed(1)} knots`,
      `engine ${(value.throttle * 100).toFixed(0)}%, rudder ${(value.rudder * 100).toFixed(0)}%`,
      `rolled ${Math.abs(value.roll).toFixed(0)}° to ${value.roll > 0 ? 'starboard' : 'port'}`,
      `waves ${value.waves.toFixed(1)} m`,
      `from ${value.view}${value.under ? ', under water' : ''}`,
    ].join('\n');
  }) ?? (() => {});

  return { dispose() { unsubscribe(); document.removeEventListener('pointerlockchange', say); layer.remove(); } };
}
