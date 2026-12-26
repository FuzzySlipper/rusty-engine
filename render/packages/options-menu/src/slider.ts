import { DIRECTION_EVENT, type Direction } from '@rusty-engine/screen-navigation';

import { rangeText } from './catalogue.js';
import { element, button, mark } from './dom.js';

export interface SliderRange {
  readonly min: number;
  readonly max: number;
  readonly step: number;
  readonly unit: string;
}

/** Steps this close together are one long press, which goes faster after a while. */
const ONE_PRESS_MS = 250;
const FASTER_AFTER = 10;
const FASTER = 4;

/** A slider and its number, which a press turns into a field to type in. */
export class Slider {
  readonly node = element('div', 'slider');
  readonly number = button('number', '', () => this.type(''));
  private readonly track = element('span', 'track');
  private readonly fill = element('span', 'fill');
  private readonly thumb = element('span', 'thumb');
  private range: SliderRange = { min: 0, max: 1, step: 1, unit: '' };
  private value = 0;
  private held = false;
  /** Whether the hand has changed the value since it took hold. */
  private moved = false;
  private field: HTMLInputElement | null = null;
  private steps = { count: 0, at: 0, direction: '' };

  /** `choose` gets each value on the way, with `done` false while the hand is still on it. */
  constructor(private readonly choose: (value: number, done: boolean) => void) {
    this.track.append(this.fill, this.thumb);
    this.node.append(this.track);
    this.node.tabIndex = 0;
    this.node.setAttribute('role', 'slider');
    this.number.tabIndex = -1;
    this.node.addEventListener('pointerdown', (event) => {
      if (event.button !== 0) return;
      event.preventDefault();
      this.node.focus({ preventScroll: true });
      this.held = true;
      this.moved = false;
      this.node.setPointerCapture(event.pointerId);
      this.follow(event);
    });
    this.node.addEventListener('pointermove', (event) => {
      if (this.held) this.follow(event);
    });
    for (const end of ['pointerup', 'pointercancel', 'lostpointercapture'] as const) {
      this.node.addEventListener(end, () => {
        if (!this.held) return;
        this.held = false;
        if (this.moved) this.choose(this.value, true);
      });
    }
    this.node.addEventListener(DIRECTION_EVENT, (event) => {
      const direction = (event as CustomEvent<Direction>).detail;
      if (direction !== 'left' && direction !== 'right') return;
      event.preventDefault();
      this.step(direction);
    });
    this.node.addEventListener('keydown', (event) => {
      if (event.key === 'Home' || event.key === 'End') this.put(event.key === 'Home' ? this.range.min : this.range.max, true);
      else if (event.key === 'Enter') this.type('');
      else if (/^[-\d]$/u.test(event.key)) this.type(event.key);
      else return;
      event.preventDefault();
    });
  }

  /** Whether the player is moving or typing it: what they do is newer than any answer. */
  get busy(): boolean {
    return this.held || this.field !== null;
  }

  show(range: SliderRange, value: number, label: string): void {
    this.range = range;
    this.node.setAttribute('aria-label', label);
    this.node.setAttribute('aria-valuemin', String(range.min));
    this.node.setAttribute('aria-valuemax', String(range.max));
    if (!this.busy) this.draw(value);
  }

  private draw(value: number): void {
    this.value = value;
    const { min, max, step, unit } = this.range;
    const share = max > min ? Math.min(1, Math.max(0, (value - min) / (max - min))) : 0;
    this.fill.style.width = `${share * 100}%`;
    this.thumb.style.left = `${share * 100}%`;
    const text = rangeText(value, step, unit);
    this.node.setAttribute('aria-valuenow', String(value));
    this.node.setAttribute('aria-valuetext', text);
    this.number.textContent = text;
  }

  /** The nearest step from the least value on; the greatest value too, where no step meets it. */
  private put(value: number, done: boolean): void {
    const { min, max, step } = this.range;
    const stepped = min + Math.round((value - min) / step) * step;
    const next = value >= max ? max : Math.min(max, Math.max(min, Number(stepped.toFixed(6))));
    if (next === this.value) return;
    this.draw(next);
    this.moved = true;
    this.choose(next, done);
  }

  private follow(event: PointerEvent): void {
    const box = this.track.getBoundingClientRect();
    if (box.width === 0) return;
    const share = Math.min(1, Math.max(0, (event.clientX - box.left) / box.width));
    this.put(this.range.min + share * (this.range.max - this.range.min), false);
  }

  private step(direction: 'left' | 'right'): void {
    const now = performance.now();
    const same = this.steps.direction === direction && now - this.steps.at < ONE_PRESS_MS;
    this.steps = { count: same ? this.steps.count + 1 : 0, at: now, direction };
    const by = this.range.step * (this.steps.count > FASTER_AFTER ? FASTER : 1);
    this.put(this.value + (direction === 'left' ? -by : by), true);
  }

  private type(first: string): void {
    if (this.field !== null || this.node.getAttribute('aria-disabled') === 'true') return;
    const field = element('input', 'number');
    this.field = field;
    field.type = 'text';
    field.inputMode = 'decimal';
    field.value = first === '' ? String(this.value) : first;
    mark(field, 'aria-label', this.node.getAttribute('aria-label'));
    this.number.replaceWith(field);
    const end = (take: boolean): void => {
      if (this.field === null) return;
      this.field = null;
      const typed = Number(field.value.trim().replace(',', '.'));
      const focused = document.activeElement === field;
      field.replaceWith(this.number);
      if (focused) this.node.focus({ preventScroll: true });
      if (take && field.value.trim() !== '' && Number.isFinite(typed)) this.put(typed, true);
    };
    field.addEventListener('blur', () => end(true));
    field.addEventListener('rusty-back', (event) => {
      event.preventDefault();
      end(false);
    });
    field.addEventListener('keydown', (event) => {
      if (event.key === 'Enter') {
        event.preventDefault();
        end(true);
      }
    });
    field.focus({ preventScroll: true });
    if (first === '') field.select();
  }
}
