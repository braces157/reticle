import type { Rect } from './station';
import { toast } from './ui';

const MAX_PINS = 4;
const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

let lastPageScroll = 0;
window.addEventListener('scroll', () => (lastPageScroll = performance.now()), { passive: true });

/** Float a snapshot over the page. `rect` is in viewport pixels. */
export function pinSnapshot(view: HTMLCanvasElement, rect: Rect): void {
  const pins = document.querySelectorAll('.pin');
  if (pins.length >= MAX_PINS) pins[0].remove();

  const pin = document.createElement('div');
  pin.className = 'pin';
  pin.tabIndex = 0;
  pin.setAttribute('role', 'group');
  pin.setAttribute('aria-label', 'Pinned snip. Arrow keys move it, plus and minus zoom, Escape closes.');

  view.className = 'pin-view';
  view.setAttribute('aria-hidden', 'true');

  const close = document.createElement('button');
  close.type = 'button';
  close.className = 'pin-close';
  close.setAttribute('aria-label', 'Close pin');
  close.innerHTML = '<svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 4 8 8m0-8-8 8"/></svg>';
  pin.append(view, close);
  document.body.append(pin);

  let zoom = 1;
  let opacity = 1;
  let left = clamp(rect.x + 14, 8, Math.max(8, window.innerWidth - rect.w - 8));
  let top = clamp(rect.y - 14, 8, Math.max(8, window.innerHeight - rect.h - 8));

  const render = () => {
    pin.style.left = `${left}px`;
    pin.style.top = `${top}px`;
    pin.style.width = `${rect.w * zoom}px`;
    pin.style.height = `${rect.h * zoom}px`;
    view.style.opacity = String(opacity);
  };
  const setZoom = (next: number) => {
    zoom = clamp(next, 0.25, 4);
    render();
  };
  render();

  close.addEventListener('click', () => pin.remove());
  pin.addEventListener('dblclick', () => pin.remove());

  pin.addEventListener(
    'wheel',
    (e) => {
      // Let a page scroll that merely passes over the pin carry on.
      if (performance.now() - lastPageScroll < 300) return;
      e.preventDefault();
      const dir = (e.deltaY || e.deltaX) < 0 ? 1 : -1;
      if (e.shiftKey) {
        opacity = clamp(opacity + dir * 0.08, 0.2, 1);
        render();
      } else {
        setZoom(zoom * (1 + dir * 0.08));
      }
    },
    { passive: false },
  );

  pin.addEventListener('keydown', (e) => {
    const step = e.shiftKey ? 10 : 1;
    if (e.key === 'Escape') pin.remove();
    else if (e.key === '+' || e.key === '=') setZoom(zoom + 0.1);
    else if (e.key === '-') setZoom(zoom - 0.1);
    else if (e.key === '0') setZoom(1);
    else if (e.key === 'ArrowLeft') left -= step;
    else if (e.key === 'ArrowRight') left += step;
    else if (e.key === 'ArrowUp') top -= step;
    else if (e.key === 'ArrowDown') top += step;
    else return;
    e.preventDefault();
    render();
  });

  let grab: { x: number; y: number } | null = null;
  pin.addEventListener('pointerdown', (e) => {
    if ((e.target as HTMLElement).closest('button')) return;
    grab = { x: e.clientX - left, y: e.clientY - top };
    pin.setPointerCapture(e.pointerId);
  });
  pin.addEventListener('pointermove', (e) => {
    if (!grab) return;
    left = clamp(e.clientX - grab.x, 24 - rect.w * zoom, window.innerWidth - 24);
    top = clamp(e.clientY - grab.y, 0, window.innerHeight - 24);
    render();
  });
  const release = () => (grab = null);
  pin.addEventListener('pointerup', release);
  pin.addEventListener('pointercancel', release);

  toast('Pinned. Now scroll the page: it stays with you.');
}
