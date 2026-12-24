export interface HwSliderOptions {
  root: HTMLElement;
  min: number;
  max: number;
  value: number;
  step?: number;
  unit?: string;
  onChange: (val: number) => void;
}

/**
 * SPEC-01 / Formula 2030 precision hardware slider:
 * Recessed channel, Leica vermilion fill bar, calibrated tick-mark ruler,
 * machined 3-ridge grip thumb, pointer capture, and full keyboard accessibility.
 */
export function mountHwSlider(opts: HwSliderOptions): { setValue: (v: number) => void } {
  const { root, min, max, step = 1, unit = '%', onChange } = opts;
  let current = opts.value;

  root.classList.add('hw-slider');
  root.setAttribute('role', 'slider');
  root.setAttribute('tabindex', '0');
  root.setAttribute('aria-valuemin', String(min));
  root.setAttribute('aria-valuemax', String(max));
  root.setAttribute('aria-valuenow', String(current));

  // Build calibrated tick-mark ruler (21 ticks: major every 5th = 0/25/50/75/100%)
  const ticksHtml = Array.from({ length: 21 }, (_, i) => {
    const major = i % 5 === 0;
    return `<span class="hw-tick ${major ? 'is-major' : ''}" data-tick="${i}"></span>`;
  }).join('');

  root.innerHTML = `
    <div class="hw-slider-track">
      <div class="hw-slider-fill"></div>
      <div class="hw-slider-thumb" aria-hidden="true">
        <span></span><span></span><span></span>
      </div>
    </div>
    <div class="hw-ruler" aria-hidden="true">${ticksHtml}</div>
  `;

  const track = root.querySelector<HTMLElement>('.hw-slider-track')!;
  const fill = root.querySelector<HTMLElement>('.hw-slider-fill')!;
  const thumb = root.querySelector<HTMLElement>('.hw-slider-thumb')!;
  const ticks = Array.from(root.querySelectorAll<HTMLElement>('.hw-tick'));

  const clampAndSnap = (raw: number) => {
    const snapped = Math.round(raw / step) * step;
    return Math.max(min, Math.min(max, snapped));
  };

  const render = (val: number, emit: boolean) => {
    current = clampAndSnap(val);
    const pct = ((current - min) / Math.max(1, max - min)) * 100;
    fill.style.width = `${pct.toFixed(2)}%`;
    thumb.style.left = `${pct.toFixed(2)}%`;
    root.setAttribute('aria-valuenow', String(current));
    root.setAttribute('aria-valuetext', `${current}${unit}`);

    const activeTick = Math.round((pct / 100) * 20);
    ticks.forEach((t, idx) => {
      t.classList.toggle('is-active', idx === activeTick);
      t.classList.toggle('is-passed', idx < activeTick);
    });

    if (emit) onChange(current);
  };

  const fromClientX = (clientX: number) => {
    const r = track.getBoundingClientRect();
    const ratio = Math.max(0, Math.min(1, (clientX - r.left) / Math.max(1, r.width)));
    render(min + ratio * (max - min), true);
  };

  let dragging = false;

  root.addEventListener('pointerdown', (e) => {
    dragging = true;
    root.classList.add('is-dragging');
    root.setPointerCapture(e.pointerId);
    fromClientX(e.clientX);
  });

  root.addEventListener('pointermove', (e) => {
    if (!dragging) return;
    fromClientX(e.clientX);
  });

  root.addEventListener('pointerup', () => {
    dragging = false;
    root.classList.remove('is-dragging');
  });

  root.addEventListener('keydown', (e) => {
    const big = (max - min) / 10;
    if (e.key === 'ArrowRight' || e.key === 'ArrowUp') {
      e.preventDefault();
      render(current + step * 3, true);
    } else if (e.key === 'ArrowLeft' || e.key === 'ArrowDown') {
      e.preventDefault();
      render(current - step * 3, true);
    } else if (e.key === 'PageUp') {
      e.preventDefault();
      render(current + big, true);
    } else if (e.key === 'PageDown') {
      e.preventDefault();
      render(current - big, true);
    } else if (e.key === 'Home') {
      e.preventDefault();
      render(min, true);
    } else if (e.key === 'End') {
      e.preventDefault();
      render(max, true);
    }
  });

  render(current, false);

  return {
    setValue: (v: number) => render(v, false),
  };
}
