import type { Rect } from './station';
import { copyText } from './ui';

/**
 * The scroll scene: one desktop, one selection, five uses. Scrolling moves a camera over the desktop
 * while the selection glides to the next thing. Windows live in world units; app UI stays at screen size.
 */
interface View {
  /** Largest share of the stage the focus may fill. */
  fit: [number, number];
  /** Where the middle of the focus sits on the stage. */
  at: [number, number];
}
interface Step {
  focus: Rect;
  wide: View;
  phone: View;
  /** Selection visibility, and how much the rest of the desktop is dimmed. */
  frame: number;
  dim: number;
  /** View of the full demo that matches this step. */
  demo: string;
}
interface Pose {
  x: number;
  y: number;
  scale: number;
  sel: Rect;
}

const STEPS: Step[] = [
  { focus: { x: 58, y: 150, w: 470, h: 306 }, wide: { fit: [0.33, 0.42], at: [0.51, 0.42] }, phone: { fit: [0.84, 0.26], at: [0.5, 0.24] }, frame: 1, dim: 1, demo: 'text' },
  { focus: { x: 1488, y: 638, w: 624, h: 166 }, wide: { fit: [0.44, 0.3], at: [0.62, 0.46] }, phone: { fit: [0.92, 0.26], at: [0.5, 0.26] }, frame: 1, dim: 1, demo: 'translate' },
  { focus: { x: 568, y: 902, w: 384, h: 546 }, wide: { fit: [0.34, 0.7], at: [0.64, 0.45] }, phone: { fit: [0.8, 0.46], at: [0.5, 0.3] }, frame: 1, dim: 1, demo: 'capture' },
  { focus: { x: 1240, y: 960, w: 1060, h: 640 }, wide: { fit: [0.52, 0.74], at: [0.6, 0.5] }, phone: { fit: [1.75, 0.6], at: [0.1, 0.34] }, frame: 0, dim: 0, demo: 'pin' },
  { focus: { x: 1240, y: 196, w: 1120, h: 630 }, wide: { fit: [0.6, 0.68], at: [0.65, 0.5] }, phone: { fit: [0.94, 0.5], at: [0.5, 0.34] }, frame: 1, dim: 0, demo: 'record' },
];
const LAST = STEPS.length - 1;
const RECEIPT = 2;

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
const mix = (a: number, b: number, t: number) => a + (b - a) * t;
const ease = (t: number) => t * t * (3 - 2 * t);

export function initScene(openDemo: (view: string) => void): void {
  const root = document.getElementById('scenes');
  const stage = root?.querySelector<HTMLElement>('.stage');
  const world = root?.querySelector<HTMLElement>('.world');
  const paper = root?.querySelector<HTMLElement>('.paper');
  const sel = root?.querySelector<HTMLElement>('.shot');
  const size = sel?.querySelector<HTMLElement>('.sel-size');
  const pin = root?.querySelector<HTMLElement>('.held');
  const receipt = root?.querySelector<HTMLElement>('.receipt');
  if (!root || !stage || !world || !paper || !sel || !size || !pin || !receipt) return;

  const uis = Array.from(root.querySelectorAll<HTMLElement>('[data-ui]'));
  const captions = Array.from(root.querySelectorAll<HTMLElement>('.caption'));
  const jumps = Array.from(root.querySelectorAll<HTMLButtonElement>('[data-jump]'));
  const calm = matchMedia('(prefers-reduced-motion: reduce)');

  // The pin is a copy of the marked-up receipt.
  const copy = receipt.cloneNode(true) as HTMLElement;
  pin.append(copy);

  let W = 0;
  let H = 0;
  let phone = false;
  let at = 0;
  let step = -1;
  let raf = 0;
  let last = 0;
  let visible = false;

  const target = () => {
    const r = root.getBoundingClientRect();
    const raw = clamp(-r.top / (r.height - H), 0, 1) * LAST;
    return calm.matches ? Math.round(raw) : raw;
  };

  const pose = (i: number): Pose => {
    const { focus: f, wide, phone: narrow } = STEPS[i];
    const v = phone ? narrow : wide;
    const scale = Math.min((v.fit[0] * W) / f.w, (v.fit[1] * H) / f.h, 1.9);
    return { x: f.x + f.w / 2, y: f.y + f.h / 2, scale, sel: f };
  };

  /** Pin spot on the stage for a step. */
  const pinSpot = (i: number, cam: (r: Rect) => Rect): { x: number; y: number; w: number } => {
    if (i <= RECEIPT) {
      const r = cam(STEPS[RECEIPT].focus);
      return { x: r.x, y: r.y, w: r.w };
    }
    if (phone) return i === 3 ? { x: W * 0.02, y: H * 0.12, w: W * 0.31 } : { x: W * 0.66, y: H * 0.44, w: W * 0.28 };
    const w = Math.min(W * 0.21, H * 0.4);
    return i === 3 ? { x: Math.min(W * 0.81, W - w * 0.8 - 20), y: H * 0.5 - w * 0.62, w: w * 0.8 } : { x: W - w * 0.78 - 28, y: H - w * 1.16 - 26, w: w * 0.78 };
  };

  const setStep = (next: number) => {
    if (next === step) return;
    step = next;
    root.dataset.step = String(step);
    captions.forEach((c, i) => c.classList.toggle('is-on', i === step));
    jumps.forEach((b, i) => b.setAttribute('aria-current', String(i === step)));
    if (step === LAST) startClock();
    else stopClock();
  };

  const draw = () => {
    const i = Math.min(LAST - 1, Math.floor(at));
    const f = at - i;
    const t = ease(clamp((f - 0.28) / 0.44, 0, 1));
    const a = pose(i);
    const b = pose(i + 1);
    const va = phone ? STEPS[i].phone : STEPS[i].wide;
    const vb = phone ? STEPS[i + 1].phone : STEPS[i + 1].wide;
    // Pull back a little mid-move so the desktop reads as one place.
    const scale = Math.exp(mix(Math.log(a.scale), Math.log(b.scale), t)) * (1 - 0.2 * Math.sin(Math.PI * t));
    const ox = mix(va.at[0], vb.at[0], t) * W - mix(a.x, b.x, t) * scale;
    const oy = mix(va.at[1], vb.at[1], t) * H - mix(a.y, b.y, t) * scale;
    const cam = (r: Rect): Rect => ({ x: ox + r.x * scale, y: oy + r.y * scale, w: r.w * scale, h: r.h * scale });

    world.style.transform = `translate(${ox}px, ${oy}px) scale(${scale})`;
    paper.style.transform = `translate(${-mix(a.x, b.x, t) * 0.03}px, ${-mix(a.y, b.y, t) * 0.03}px)`;

    const s = cam({
      x: mix(a.sel.x, b.sel.x, t),
      y: mix(a.sel.y, b.sel.y, t),
      w: mix(a.sel.w, b.sel.w, t),
      h: mix(a.sel.h, b.sel.h, t),
    });
    sel.style.transform = `translate(${s.x}px, ${s.y}px)`;
    sel.style.width = `${s.w}px`;
    sel.style.height = `${s.h}px`;
    sel.style.opacity = String(mix(STEPS[i].frame, STEPS[i + 1].frame, t));
    sel.style.setProperty('--shade', String(mix(STEPS[i].dim, STEPS[i + 1].dim, t)));
    size.textContent = `${Math.round(s.w)} × ${Math.round(s.h)}`;

    const from = pinSpot(i, cam);
    const to = pinSpot(i + 1, cam);
    const w = mix(from.w, to.w, t);
    pin.style.visibility = at > RECEIPT + 0.28 ? 'visible' : 'hidden';
    pin.style.transform = `translate(${mix(from.x, to.x, t)}px, ${mix(from.y, to.y, t)}px) scale(${w / STEPS[RECEIPT].focus.w})`;

    setStep(Math.round(at));
    const settled = Math.abs(at - step) < 0.27;
    root.classList.toggle('is-settled', settled);
    if (settled) placeUi(s);
  };

  /** Put the app's bars and panels around the selection, the way the app does. */
  const placeUi = (s: Rect) => {
    const mine = uis.filter((el) => Number(el.dataset.for) === step);
    let below = s.y + s.h + 14;
    for (const el of mine) {
      const w = el.offsetWidth;
      const h = el.offsetHeight;
      let x = s.x + s.w / 2 - w / 2;
      let y = below;
      if (el.dataset.ui === 'rail') {
        x = s.x - w - 14;
        y = s.y + s.h / 2 - h / 2;
      } else if (el.dataset.ui === 'top') {
        y = s.y - h - 14;
      } else if (el.dataset.ui === 'panel') {
        const beside = s.x + s.w + 16;
        if (beside + w < W - 16) {
          x = beside;
          y = s.y;
        } else {
          x = s.x + s.w - w;
        }
      } else {
        below += h + 10;
      }
      el.style.transform = `translate(${clamp(x, 8, W - w - 8)}px, ${clamp(y, 8, H - h - 8)}px)`;
    }
  };

  const tick = (now: number) => {
    raf = 0;
    const dt = clamp((now - last) / 1000, 0, 0.05);
    last = now;
    const goal = target();
    at = calm.matches ? goal : at + (goal - at) * (1 - Math.exp(-dt * 10));
    if (Math.abs(goal - at) < 0.0006) at = goal;
    draw();
    if (visible && at !== goal) raf = requestAnimationFrame(tick);
  };
  const wake = () => {
    if (raf || !visible) return;
    last = performance.now();
    raf = requestAnimationFrame(tick);
  };

  /* Recording clock */
  const time = root.querySelector<HTMLElement>('.rec-time');
  const pause = root.querySelector<HTMLButtonElement>('[data-rec="pause"]');
  const saved = root.querySelector<HTMLElement>('.rec-saved');
  let clock = 0;
  let restart = 0;
  let seconds = 0;
  const stamp = () => `${String(Math.floor(seconds / 60)).padStart(2, '0')}:${String(seconds % 60).padStart(2, '0')}`;
  const showTime = () => time && (time.textContent = stamp());
  const setPaused = (on: boolean) => {
    root.classList.toggle('is-paused', on);
    pause?.setAttribute('aria-label', on ? 'Resume' : 'Pause');
  };
  function startClock(): void {
    stopClock();
    seconds = 0;
    showTime();
    clock = window.setInterval(() => {
      if (root!.matches('.is-paused, .is-saved')) return;
      seconds += 1;
      showTime();
    }, 1000);
  }
  function stopClock(): void {
    window.clearInterval(clock);
    window.clearTimeout(restart);
    setPaused(false);
    root!.classList.remove('is-saved');
  }
  pause?.addEventListener('click', () => setPaused(!root.classList.contains('is-paused')));
  root.querySelector('[data-rec="stop"]')?.addEventListener('click', () => {
    window.clearTimeout(restart);
    if (saved) saved.textContent = `${stamp()} · no file created`;
    root.classList.add('is-saved');
    restart = window.setTimeout(() => {
      if (step === LAST) startClock();
    }, 3200);
  });

  /* Controls */
  jumps.forEach((b, i) =>
    b.addEventListener('click', () => {
      const top = root.getBoundingClientRect().top + window.scrollY;
      window.scrollTo({ top: top + ((root.offsetHeight - H) * i) / LAST, behavior: calm.matches ? 'auto' : 'smooth' });
    }),
  );
  root.querySelectorAll<HTMLElement>('[data-copy-from]').forEach((b) =>
    b.addEventListener('click', () => {
      const lines = Array.from(root.querySelectorAll<HTMLElement>(`${b.dataset.copyFrom} > *`));
      void copyText(lines.map((l) => l.textContent).join('\n'), 'Copied to your clipboard');
    }),
  );
  root.querySelectorAll('[data-try]').forEach((b) => b.addEventListener('click', () => openDemo(STEPS[Math.max(0, step)].demo)));

  const measure = () => {
    W = stage.clientWidth;
    H = stage.clientHeight;
    phone = W <= 1000;
    at = target();
    draw();
  };
  new ResizeObserver(measure).observe(stage);
  new IntersectionObserver(([e]) => {
    visible = e.isIntersecting;
    root.classList.toggle('is-visible', visible);
    wake();
  }).observe(root);
  window.addEventListener('scroll', wake, { passive: true });
  measure();
}
