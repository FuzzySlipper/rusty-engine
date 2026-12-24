const CONTRACT = 'weather-fronts.hud.v1';
const PANEL = 'white-space:pre;line-height:17px;padding:8px 10px;border-radius:6px;background:rgba(12,12,16,.55)';
const KEYS = [
  ['WASD', 'fly'], ['Shift', 'faster'], ['1–6', 'views'], ['T', 'how fast the hours go'], ['J, K', 'an hour on, back'],
  ['N', 'the next dawn'], ['G', 'valley fog'], ['L', 'hills or a flat sea'], ['M', 'draw the weather'],
];

export function mountProductUi(root, context) {
  const layer = document.createElement('div');
  layer.style.cssText = 'position:absolute;inset:0;pointer-events:none;color:#e9e4da;font:13px ui-monospace,monospace';
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:12px;bottom:12px;' + PANEL;
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(6)}${does}`).join('\n');
  const readout = document.createElement('div');
  readout.dataset.fixtureHud = 'weather-fronts';
  readout.style.cssText = 'position:absolute;right:12px;top:12px;text-align:right;' + PANEL;
  layer.append(keys, readout);
  root.append(layer);

  const clock = (hours) => {
    const minutes = Math.floor((hours % 24) * 60);
    return `${String(Math.floor(minutes / 60)).padStart(2, '0')}:${String(minutes % 60).padStart(2, '0')}`;
  };
  const unsubscribe = context.projection?.subscribe((projection) => {
    if (projection?.contract !== CONTRACT) return;
    const value = projection.value;
    const falls = value.snow > 0.5 ? 'snow' : 'rain';
    readout.textContent = [
      `day ${Math.floor(value.hours / 24) + 1}, ${clock(value.hours)}`,
      `${falls} ${value.rain.toFixed(1)} mm/h, ${value.share.toFixed(2)} of the front's own`,
      `cloud ${(value.cover * 100).toFixed(0)}% from ${value.base.toFixed(0)} m, ground ${(value.wet * 100).toFixed(0)}% wet`,
      `${value.warm.toFixed(1)} °C, wind ${value.wind.toFixed(1)} m/s${value.fog > 0.0005 ? `, fog: ${(3 / value.fog).toFixed(0)} m can be seen` : ''}`,
      ...value.said,
      `the maps drawn: ${value.maps.toFixed(0)} ms of a worker`,
    ].join('\n');
  }) ?? (() => {});

  return { dispose() { unsubscribe(); layer.remove(); } };
}
