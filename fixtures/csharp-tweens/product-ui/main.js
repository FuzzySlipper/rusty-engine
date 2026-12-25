import { addOptionsMenu } from '@rusty-engine/options-menu';

// This board's own look for the Engine's menu.
const LOOK = {
  background: '#f4ead6', raised: '#fffaf0', lit: '#ead9b8', text: '#33261a', muted: '#7a6650', accent: '#b4532a',
  'on-accent': '#fff7ea', border: '#c9b48f', warning: '#9a3412', radius: '0.9rem', backdrop: 'rgb(40 28 16 / 45%)',
  font: '1rem/1.45 Georgia, serif', 'heading-font': 'italic 700 1.7rem/1.2 Georgia, serif',
};

export function mountProductUi(root, context) {
  const label = document.createElement('output');
  label.textContent = 'Tweens fixture: the Engine plays every hop, squash, breath and flash; the product publishes once per move. Esc: options.';
  label.style.cssText = 'position:absolute;top:8px;left:8px;color:white;pointer-events:none;font:14px system-ui,sans-serif';
  root.append(label);
  for (const [name, value] of Object.entries(LOOK)) root.style.setProperty(`--rusty-options-${name}`, value);
  const menu = addOptionsMenu(root, {
    context,
    title: 'The board',
    labels: { game: 'Play', video: 'Picture', controls: 'Keys' },
    tabs: ['game', 'video', 'sound', 'controls', { id: 'about', label: 'How it goes', mount: drawAbout }],
  });
  return { dispose: () => { menu.dispose(); label.remove(); } };
}

function drawAbout(host) {
  const words = document.createElement('p');
  words.textContent = 'The orange piece goes round the four corners. Whenever it lands, the blue beacon answers.';
  host.append(words);
}
