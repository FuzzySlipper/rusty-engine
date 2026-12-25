export function element<K extends keyof HTMLElementTagNameMap>(tag: K, name = '', text?: string): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (name !== '') node.className = name.split(' ').map((part) => `rusty-options__${part}`).join(' ');
  if (text !== undefined) node.textContent = text;
  return node;
}

export function button(name: string, text: string, press: () => void): HTMLButtonElement {
  const node = element('button', name, text);
  node.type = 'button';
  node.addEventListener('click', press);
  return node;
}

/** Sets an attribute, or takes it away for null. */
export function mark(node: Element, name: string, value: string | null): void {
  if (value === null) node.removeAttribute(name);
  else node.setAttribute(name, value);
}
