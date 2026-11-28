// The fixture's label. The puppets are drawn by the Engine; the UI only
// names them.
export function mountProductUi(root) {
  const label = document.createElement('output');
  label.textContent = 'Puppets fixture: Catchlight .clm heroes drawn by the Engine as billboards (facing, mirrored) and a Ui portrait in the lower left; live debug puppets.attack, puppets.param, puppets.observe.';
  label.style.cssText = 'position:absolute;top:8px;left:8px;color:white;pointer-events:none;font:14px system-ui,sans-serif';
  root.append(label);
  return { dispose() { label.remove(); } };
}
