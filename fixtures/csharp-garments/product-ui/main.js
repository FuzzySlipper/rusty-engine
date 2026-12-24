const KEYS = [
  ['1 2 3 4', 'watch from behind, the side, the front, a quarter'], ['H', 'start the walk again'], ['T', 'put her elsewhere'],
];

export function mountProductUi(root) {
  const keys = document.createElement('div');
  keys.style.cssText = 'position:absolute;left:14px;bottom:14px;pointer-events:none;white-space:pre;padding:9px 12px;border-radius:6px;'
    + 'color:#eef2f5;background:rgba(10,16,24,.5);font:13px/18px ui-monospace,monospace';
  keys.textContent = KEYS.map(([key, does]) => `${key.padEnd(9)}${does}`).join('\n');
  // The Engine's video options, as a game's menu has them: "Cloth simulation"
  // under Quality.
  const toggle = document.createElement('button');
  toggle.textContent = 'Video options';
  toggle.className = 'garments-video-options-toggle';
  toggle.style.cssText = 'position:absolute;top:14px;right:14px;font:15px system-ui;padding:8px 12px';
  const holder = document.createElement('div');
  holder.style.cssText = 'position:absolute;top:58px;right:14px;max-height:calc(100% - 72px);overflow:auto';
  root.append(keys, toggle, holder);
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
  return {
    dispose() {
      panel?.dispose();
      for (const element of [keys, toggle, holder]) element.remove();
    },
  };
}
