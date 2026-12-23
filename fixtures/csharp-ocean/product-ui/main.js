export function mountProductUi(root) {
  const label = document.createElement('output');
  label.textContent = 'Ocean fixture: the buoys float on sampled heights; the sea is drawn by the Engine.';
  label.style.cssText = 'position:absolute;top:8px;left:8px;color:white;pointer-events:none;font:14px system-ui,sans-serif';
  root.append(label);
  return { dispose: () => label.remove() };
}
