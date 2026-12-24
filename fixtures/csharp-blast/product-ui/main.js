const CONTRACT = 'blast.hud.v1';
const PANEL = 'white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(10,14,18,.6)';
const KEYS = [
  ['WASD', 'walk or fly, Shift faster'], ['Left G', 'throw a grenade'], ['E', '1 kg of TNT where you look'],
  ['B N', '1 kg, 6 kg in the store'], ['T', 'time: whole, a tenth, a thirtieth'], ['P', 'pressure as colours, roof off'],
  ['1–6 Q', 'views, and to a person\'s eyes'], ['H', 'the show'], ['R', 'start over'],
];

export function mountProductUi(root, context) {
  const layer = document.createElement('div');
  layer.style.cssText = 'position:absolute;inset:0;pointer-events:none;color:#ece8e0;font:13px ui-monospace,monospace';
  const reticle = document.createElement('div');
  reticle.style.cssText = 'position:absolute;left:50%;top:50%;width:6px;height:6px;margin:-3px 0 0 -3px;border-radius:3px;background:rgba(255,245,230,.7)';
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:12px;top:12px;' + PANEL;
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(8)}${does}`).join('\n');
  const readout = document.createElement('div');
  readout.dataset.fixtureHud = 'blast';
  readout.style.cssText = 'position:absolute;right:12px;top:12px;text-align:right;' + PANEL;
  const rings = document.createElement('div');
  rings.style.cssText = 'position:absolute;inset:0;opacity:0;background:rgba(255,250,240,.75)';
  layer.append(rings, reticle, keys, readout);
  root.append(layer);

  const kilo = (pascals) => `${(pascals / 1000).toFixed(1).padStart(6)} kPa`;
  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    rings.style.opacity = value.rings;
    readout.textContent = [
      ...value.people.map((someone) => `${someone.name}: ${someone.harm.padStart(13)} ${kilo(someone.peak)} ${someone.impulse.toFixed(0).padStart(4)} Pa s`),
      ...value.rooms.map((room) => `${room.name} ${kilo(room.pressure)} now`),
      `${value.broken} broke` + (value.rate < 1 ? `, time at ${value.rate}` : ''),
      value.rest ? 'air at rest' : `${value.awake} cells of air, ${value.work.toFixed(0)} ms of a core so far, ${value.behind.toFixed(2)} s behind`,
    ].join('\n');
  }) ?? (() => {});

  return { dispose() { unsubscribe(); layer.remove(); } };
}
