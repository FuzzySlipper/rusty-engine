/**
 * The menu's look. A game sets the `--rusty-options-*` properties on the
 * menu or anything around it, or styles the classes. The menu only reads
 * them, into the `--_ro-*` copies with the plain look as their fallback.
 * With stronger contrast the colours are the menu's own.
 */
const STYLE = `
.rusty-options, .rusty-options-overlay {
  --_ro-background: var(--rusty-options-background, rgb(15 18 24 / 96%));
  --_ro-raised: var(--rusty-options-raised, #1f2631);
  --_ro-lit: var(--rusty-options-lit, #2a3444);
  --_ro-text: var(--rusty-options-text, #eef2f7);
  --_ro-muted: var(--rusty-options-muted, #a3afbf);
  --_ro-accent: var(--rusty-options-accent, #8ab8ff);
  --_ro-on-accent: var(--rusty-options-on-accent, #0d1420);
  --_ro-border: var(--rusty-options-border, #3b4759);
  --_ro-warning: var(--rusty-options-warning, #f2ba62);
  --_ro-radius: var(--rusty-options-radius, 0.35rem);
  --_ro-font: var(--rusty-options-font, 1rem/1.4 system-ui, sans-serif);
  --_ro-heading-font: var(--rusty-options-heading-font, 600 1.5rem/1.2 system-ui, sans-serif);
  --_ro-text-scale: var(--rusty-text-scale, 1);
  box-sizing: border-box;
  color: var(--_ro-text);
  font: var(--_ro-font);
}
.rusty-options-overlay {
  position: absolute; inset: 0; z-index: var(--rusty-options-layer, 1000); padding: 1rem;
  display: flex; align-items: center; justify-content: center;
  background: var(--rusty-options-backdrop, rgb(4 6 10 / 60%));
}
.rusty-options-overlay[hidden] { display: none; }
.rusty-options-overlay > .rusty-options { width: 100%; height: 100%; max-width: calc(64rem * var(--_ro-text-scale)); max-height: calc(44rem * var(--_ro-text-scale)); }
.rusty-options {
  position: relative; display: flex; flex-direction: column; min-height: 0; height: 100%;
  background: var(--_ro-background); border: 1px solid var(--_ro-border); border-radius: var(--_ro-radius);
  overflow: hidden; user-select: none; scrollbar-width: thin; scrollbar-color: var(--_ro-border) transparent;
}
.rusty-options *, .rusty-options *::before { box-sizing: border-box; }
.rusty-options > *, .rusty-options__title-text { font-size: calc(1em * var(--_ro-text-scale)); }
.rusty-options button {
  font: inherit; color: inherit; margin: 0; padding: 0.3rem 0.75rem; min-height: 2.1rem; cursor: pointer;
  background: var(--_ro-raised); border: 1px solid var(--_ro-border); border-radius: var(--_ro-radius);
}
.rusty-options :focus { outline: none; }
.rusty-options button:focus, .rusty-options [role=slider]:focus .rusty-options__track, .rusty-options input:focus {
  outline: 2px solid var(--_ro-accent); outline-offset: 2px;
}
html[data-rusty-input=pointer] .rusty-options button:focus, html[data-rusty-input=pointer] .rusty-options [role=slider]:focus .rusty-options__track { outline: none; }
html[data-rusty-input=pointer] .rusty-options button:hover { border-color: var(--_ro-accent); }
.rusty-options [aria-disabled=true] { opacity: 0.55; cursor: default; }
.rusty-options__head { display: flex; align-items: center; gap: 0.5rem 1.5rem; padding: 1rem 1.25rem 0; flex-wrap: wrap; }
.rusty-options__title { margin: 0; font: var(--_ro-heading-font); }
.rusty-options__tabs { display: flex; flex-wrap: wrap; gap: 0.25rem; }
.rusty-options .rusty-options__tab { background: transparent; border-color: transparent; color: var(--_ro-muted); padding: 0.4rem 1rem; }
.rusty-options .rusty-options__tab[aria-selected=true] { color: var(--_ro-on-accent); background: var(--_ro-accent); }
.rusty-options__body { display: flex; flex: 1; min-height: 0; margin-top: 0.9rem; border-top: 1px solid var(--_ro-border); }
.rusty-options__page { flex: 1; min-width: 0; overflow-y: auto; padding: 0.75rem 1.25rem 1.25rem; }
.rusty-options__about { width: calc(17rem * var(--_ro-text-scale)); padding: 1rem 1.25rem; border-left: 1px solid var(--_ro-border); overflow-y: auto; color: var(--_ro-muted); }
.rusty-options__about h3 { margin: 0 0 0.4rem; color: var(--_ro-text); font-size: 1.05em; }
.rusty-options__about p { margin: 0 0 0.6rem; font-size: 0.92em; }
.rusty-options__about .rusty-options__warning { color: var(--_ro-warning); }
.rusty-options--narrow .rusty-options__body { flex-direction: column; }
.rusty-options--narrow .rusty-options__about { width: auto; height: calc(6.5rem * var(--_ro-text-scale)); flex: none; border-left: 0; border-top: 1px solid var(--_ro-border); padding: 0.6rem 1.25rem; }
.rusty-options__group { margin: 0 0 1.1rem; }
.rusty-options__group > h3 { margin: 0.4rem 0 0.35rem; color: var(--_ro-muted); font-size: 0.85em; font-weight: 600; }
.rusty-options__row { display: flex; flex-wrap: wrap; align-items: center; gap: 0.2rem 0.75rem; padding: 0.3rem 0.6rem; min-height: 2.7rem; border-radius: var(--_ro-radius); }
.rusty-options__row[data-lit] { background: var(--_ro-lit); }
.rusty-options__label { flex: 1 1 calc(9rem * var(--_ro-text-scale)); min-width: 0; }
.rusty-options__control { flex: 0 0 auto; width: calc(23rem * var(--_ro-text-scale)); max-width: 100%; display: flex; align-items: center; gap: 0.6rem; }
.rusty-options__control--action { width: calc(24rem * var(--_ro-text-scale)); gap: 0.4rem; }
.rusty-options--narrow .rusty-options__control { width: calc(19rem * var(--_ro-text-scale)); }
.rusty-options--narrow .rusty-options__control--action { width: calc(22rem * var(--_ro-text-scale)); }
.rusty-options__note { flex: 1 0 100%; color: var(--_ro-warning); font-size: 0.88em; }
.rusty-options .rusty-options__reset { padding: 0.3rem 0.55rem; font-size: 0.88em; min-height: 0; width: calc(4rem * var(--_ro-text-scale)); flex: none; }
.rusty-options__reset[hidden] { display: block; visibility: hidden; }
.rusty-options__slider { flex: 1; min-width: 0; padding: 0.7rem 0.5rem; cursor: pointer; touch-action: none; }
.rusty-options__track { position: relative; display: block; height: 0.4rem; border-radius: 1rem; background: var(--_ro-border); }
.rusty-options__fill { position: absolute; left: 0; top: 0; height: 100%; border-radius: 1rem; background: var(--_ro-accent); }
.rusty-options__thumb { position: absolute; top: 50%; width: 1rem; height: 1rem; margin: -0.5rem 0 0 -0.5rem; border-radius: 50%; background: var(--_ro-text); }
.rusty-options .rusty-options__number { width: calc(5rem * var(--_ro-text-scale)); flex: none; padding: 0.3rem 0.4rem; text-align: right; font-variant-numeric: tabular-nums; background: transparent; border-color: transparent; }
.rusty-options :is(input:not([type]), input[type=text], select, textarea) {
  font: inherit; color: inherit; background: var(--_ro-raised); border: 1px solid var(--_ro-border); border-radius: var(--_ro-radius); min-height: 2.1rem; padding: 0.3rem 0.5rem; user-select: text;
}
.rusty-options input.rusty-options__number { border-color: var(--_ro-accent); }
.rusty-options .rusty-options__toggle { min-width: calc(5rem * var(--_ro-text-scale)); }
.rusty-options .rusty-options__toggle[aria-checked=true] { background: var(--_ro-accent); color: var(--_ro-on-accent); border-color: var(--_ro-accent); }
.rusty-options .rusty-options__choice { flex: 1; min-width: 0; text-align: left; display: flex; justify-content: space-between; gap: 0.5rem; }
.rusty-options__choice::after { content: '▾'; color: var(--_ro-muted); }
.rusty-options .rusty-options__slot { flex: 1 1 0; min-width: 0; line-height: 1.15; padding: 0.3rem 0.4rem; }
.rusty-options--keys-only .rusty-options__control--action > :nth-child(3) { display: none; }
.rusty-options .rusty-options__slot--empty { color: var(--_ro-muted); }
.rusty-options .rusty-options__slot--missing { color: var(--_ro-warning); border-color: var(--_ro-warning); }
.rusty-options .rusty-options__slot--listening { background: var(--_ro-accent); color: var(--_ro-on-accent); }
.rusty-options__columns { display: flex; justify-content: flex-end; gap: 0.4rem; padding: 0 0.6rem; color: var(--_ro-muted); font-size: 0.85em; }
.rusty-options__columns span { flex: 1 1 0; min-width: 0; text-align: center; }
.rusty-options__columns span:last-child { flex: none; width: calc(4rem * var(--_ro-text-scale)); }
.rusty-options__presets { display: flex; flex-wrap: wrap; gap: 0.4rem; align-items: center; padding: 0.3rem 0.6rem 0.8rem; }
.rusty-options__presets > span { flex: 1 1 calc(9rem * var(--_ro-text-scale)); }
.rusty-options__foot { display: flex; flex-wrap: wrap; align-items: center; gap: 0.5rem 0.75rem; padding: 0.7rem 1.25rem; border-top: 1px solid var(--_ro-border); }
.rusty-options__hints { display: flex; flex-wrap: wrap; gap: 0.3rem 1rem; flex: 1; color: var(--_ro-muted); font-size: 0.88em; }
.rusty-options__hints kbd { font: inherit; color: var(--_ro-text); border: 1px solid var(--_ro-border); border-radius: 0.25rem; padding: 0 0.35rem; }
.rusty-options__status { color: var(--_ro-muted); font-size: 0.88em; }
.rusty-options__status--error { color: var(--_ro-warning); }
.rusty-options__over { position: absolute; inset: 0; z-index: 1; }
.rusty-options__over--question { display: flex; align-items: center; justify-content: center; background: rgb(0 0 0 / 55%); }
.rusty-options__question { max-width: calc(28rem * var(--_ro-text-scale)); margin: 1rem; padding: 1.1rem 1.25rem; background: var(--_ro-raised); border: 1px solid var(--_ro-border); border-radius: var(--_ro-radius); }
.rusty-options__question p { margin: 0 0 1rem; }
.rusty-options__question div { display: flex; flex-wrap: wrap; gap: 0.5rem; }
.rusty-options__question button { background: var(--_ro-background); }
.rusty-options__list { position: absolute; overflow-y: auto; padding: 0.25rem; background: var(--_ro-raised); border: 1px solid var(--_ro-border); border-radius: var(--_ro-radius); }
.rusty-options .rusty-options__list button { display: block; width: 100%; text-align: left; background: transparent; border-color: transparent; }
.rusty-options .rusty-options__list button[aria-selected=true] { color: var(--_ro-accent); }
html:not([data-rusty-input=pointer]) .rusty-options .rusty-options__list button:focus, html[data-rusty-input=pointer] .rusty-options .rusty-options__list button:hover { background: var(--_ro-lit); outline: none; }
html[data-rusty-contrast=stronger] :is(.rusty-options, .rusty-options-overlay) {
  --_ro-background: #000; --_ro-raised: #101010; --_ro-lit: #00356b; --_ro-text: #fff; --_ro-muted: #e6e6e6;
  --_ro-accent: #ffd84a; --_ro-on-accent: #000; --_ro-border: #b8b8b8; --_ro-warning: #ffbe5c;
}
html[data-rusty-contrast=stronger] .rusty-options-overlay { background: rgb(0 0 0 / 85%); }
html[data-rusty-contrast=stronger] .rusty-options [aria-disabled=true] { opacity: 0.8; border-style: dashed; }
`;

const STYLE_ID = 'rusty-options-style';

export function installStyle(document: Document): void {
  if (document.getElementById(STYLE_ID)) return;
  const style = document.createElement('style');
  style.id = STYLE_ID;
  style.textContent = STYLE;
  // Before the game's own, which so has the last word.
  document.head.prepend(style);
}
