const CONTRACT = 'flood.hud.v1';
const PANEL = 'white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(10,14,18,.6)';
const KEYS = [
  ['WASD', 'walk or swim, Shift faster'], ['Space C', 'jump, or up and down in water'], ['Left', 'shoot concrete or a crate'],
  ['E', 'sluice gate'], ['F', 'burst main'], ['O', 'outlet in the cave'],
  ['T', 'live wire in the lower hall'], ['G', 'grate in the iron there'], ['M', 'mend every hole'],
  ['K L', 'keep, and build it again'], ['1–5 Q', 'views, and back to the person'], ['H J', 'the show; the wire\'s'], ['R', 'start over'],
];

export function mountProductUi(root, context) {
  const layer = document.createElement('div');
  layer.style.cssText = 'position:absolute;inset:0;pointer-events:none;color:#e6edf0;font:13px ui-monospace,monospace';
  const reticle = document.createElement('div');
  reticle.style.cssText = 'position:absolute;left:50%;top:50%;width:6px;height:6px;margin:-3px 0 0 -3px;border-radius:3px;background:rgba(235,250,255,.7)';
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:12px;bottom:12px;' + PANEL;
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(8)}${does}`).join('\n');
  const readout = document.createElement('div');
  readout.dataset.fixtureHud = 'flood';
  readout.style.cssText = 'position:absolute;right:12px;top:12px;text-align:right;' + PANEL;
  const shock = document.createElement('div');
  shock.style.cssText = 'position:absolute;inset:0;opacity:0;background:rgba(150,200,255,.45)';
  layer.append(shock, reticle, keys, readout);
  root.append(layer);

  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    shock.style.opacity = value.shock > 0 ? value.shock * (0.35 + 0.65 * Math.random()) : 0;
    readout.textContent = [
      ...value.rooms.map((room) => `${room.name} ${room.volume.toFixed(1).padStart(5)} m³ ${room.deep.toFixed(2)} m deep`),
      `${value.volume.toFixed(1)} m³ in all, ${value.gone.toFixed(1)} gone out`,
      value.under > 0 ? `${value.under.toFixed(2)} m under water, current ${value.current.toFixed(1)} m/s` : 'in air',
      ...(value.live ? [
        value.reaches > 0 ? `wire live, reaches ${value.reaches.toFixed(1)} m` : 'wire live, touches nothing',
        value.shock > 0 ? `SHOCKED, ${(value.shock * 100).toFixed(0)}%` : 'you are safe',
      ] : []),
      value.rest
        ? 'at rest'
        : `${value.moving} cells move, ${value.step.toFixed(2)} ms a step, surface ${value.surface.toFixed(2)} ms, ${(value.load * 100).toFixed(1)}% of a core`,
    ].join('\n');
  }) ?? (() => {});

  return { dispose() { unsubscribe(); layer.remove(); } };
}
