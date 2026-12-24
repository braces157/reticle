import { pinSnapshot } from './pins';
import { Station, type Line, type Rect } from './station';
import { copyText, toast } from './ui';

type Action = 'text' | 'translate';

interface Target {
  key: string;
  rect: Rect;
}

const MIN = 24;
const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

const grow = (r: Rect, by: number): Rect => ({ x: r.x - by, y: r.y - by, w: r.w + by * 2, h: r.h + by * 2 });
const layout = (w: number) => (w < 700 ? { edge: 0.8, train: 0.35, anchor: 0.5 } : { edge: 0.87, train: 0.45, anchor: 0.4 });

/** The hero: stop the train, select any part of the frozen picture, then read, translate, or pin it. */
export async function initFreeze(): Promise<void> {
  const hero = document.getElementById('hero');
  const canvas = document.querySelector<HTMLCanvasElement>('#scene');
  const heading = document.getElementById('headline');
  const toggle = document.getElementById('toggle');
  const toggleLabel = document.getElementById('toggle-label');
  const hint = document.getElementById('hint');
  const sel = document.getElementById('sel');
  const size = document.getElementById('sel-size');
  const bar = document.getElementById('bar');
  const pop = document.getElementById('pop');
  const popTitle = document.getElementById('pop-title');
  const popBody = document.getElementById('pop-body');
  const popNote = document.getElementById('pop-note');
  const popSource = document.getElementById('pop-source');
  const popCopy = document.getElementById('pop-copy');
  if (!hero || !canvas || !heading || !toggle || !toggleLabel || !hint || !sel || !size || !bar || !pop || !popTitle || !popBody || !popNote || !popSource || !popCopy) return;

  let rect: Rect = { x: 0, y: 0, w: 0, h: 0 };
  let snapped: string | null = null;
  let stops = 0;
  let popText = '';

  const rectOf = (el: Element, pad = 0): Rect => {
    const h = hero.getBoundingClientRect();
    const r = el.getBoundingClientRect();
    return { x: r.left - h.left - pad, y: r.top - h.top - pad, w: r.width + pad * 2, h: r.height + pad * 2 };
  };

  const place = () => {
    const W = hero.clientWidth;
    const H = hero.clientHeight;
    sel.style.transform = `translate(${rect.x}px, ${rect.y}px)`;
    sel.style.width = `${rect.w}px`;
    sel.style.height = `${rect.h}px`;
    size.textContent = `${Math.round(rect.w)} × ${Math.round(rect.h)}`;
    size.classList.toggle('is-inside', rect.y < 40);

    const bw = bar.offsetWidth;
    const bh = bar.offsetHeight;
    const below = rect.y + rect.h + 12;
    const barY = below + bh < H - 8 ? below : Math.max(8, rect.y + rect.h - bh - 12);
    bar.style.transform = `translate(${clamp(rect.x + rect.w - bw, 8, W - bw - 8)}px, ${barY}px)`;

    if (!pop.hidden) {
      const pw = pop.offsetWidth;
      const ph = pop.offsetHeight;
      // Dock right, then below, then above, so the panel stays clear of the headline.
      let px = rect.x + rect.w + 12;
      let py = rect.y;
      if (px + pw > W - 8) {
        px = clamp(rect.x + rect.w - pw, 8, W - pw - 8);
        py = barY + bh + 8;
        if (py + ph > H - 8 && rect.y - ph - 12 > 8) py = rect.y - ph - 12;
      }
      pop.style.transform = `translate(${px}px, ${clamp(py, 8, Math.max(8, H - ph - 8))}px)`;
    }
  };

  const setRect = (next: Rect, animate = false) => {
    hero.classList.toggle('is-gliding', animate);
    const w = clamp(next.w, MIN, hero.clientWidth);
    const h = clamp(next.h, MIN, hero.clientHeight);
    rect = { w, h, x: clamp(next.x, 0, hero.clientWidth - w), y: clamp(next.y, 0, hero.clientHeight - h) };
    place();
  };

  const closePop = () => {
    pop.hidden = true;
  };

  /** Things a click or W can select: each sign on the train, and the headline. */
  const targets = (): Target[] => [
    ...station.signs().map((sign, i) => ({ key: `sign-${i}`, rect: grow(sign.rect, 14) })),
    { key: 'headline', rect: rectOf(heading, 8) },
  ];

  const snapTo = (target: Target | undefined, animate = true) => {
    if (!target) return;
    snapped = target.key;
    closePop();
    setRect(target.rect, animate);
  };

  /** The LED panel the train stopped at. */
  const mainSign = () => {
    const middle = hero.clientWidth * layout(hero.clientWidth).anchor;
    const off = (t: Target) => Math.abs(t.rect.x + t.rect.w / 2 - middle);
    return targets().filter((t) => t.key !== 'headline').sort((a, b) => off(a) - off(b))[0];
  };

  /** A line counts when its middle, and at least half its width, is inside the selection. */
  const linesInside = (): Line[] => {
    const headline = Array.from(heading.querySelectorAll('span')).map((el) => ({
      text: el.textContent ?? '',
      english: null,
      rect: rectOf(el),
    }));
    const row = (l: Line) => Math.round((l.rect.y + l.rect.h / 2) / 12);
    return [...station.signs().flatMap((sign) => sign.lines), ...headline]
      .filter(({ rect: r }) => {
        const mid = r.y + r.h / 2;
        const overlap = Math.min(r.x + r.w, rect.x + rect.w) - Math.max(r.x, rect.x);
        return mid > rect.y && mid < rect.y + rect.h && overlap > r.w * 0.5;
      })
      .sort((a, b) => row(a) - row(b) || a.rect.x - b.rect.x);
  };

  const open = (action: Action, reveal = true) => {
    const lines = linesInside();
    const foreign = lines.filter((l) => l.english);
    let shown: string[];
    if (action === 'text') {
      popTitle.textContent = 'Extracted text';
      popNote.textContent = lines.length === 1 ? '1 line' : `${lines.length} lines`;
      shown = lines.map((l) => l.text);
    } else {
      popTitle.textContent = 'Translate';
      popNote.textContent = foreign.length ? 'Japanese to English' : '';
      shown = foreign.map((l) => l.english ?? '');
    }
    popText = shown.join('\n');
    popSource.hidden = action === 'text' || foreign.length === 0;
    popSource.textContent = foreign.map((l) => l.text).join(' ');
    pop.classList.toggle('is-translation', !popSource.hidden);
    popCopy.parentElement!.hidden = shown.length === 0;
    popBody.classList.toggle('is-empty', shown.length === 0);
    if (shown.length === 0) {
      shown = [
        lines.length === 0
          ? 'No text in this selection. Try one of the signs on the train.'
          : 'This is already in English. Try a sign on the train.',
      ];
    }
    popBody.replaceChildren(
      ...shown.map((text) => {
        const p = document.createElement('p');
        p.textContent = text;
        return p;
      }),
    );
    pop.hidden = false;
    place();
    if (reveal) pop.scrollIntoView({ block: 'nearest' });
  };

  /** The headline is page text, so add it to snapshots that include it. */
  const paintHeadline = (picture: HTMLCanvasElement) => {
    const ctx = picture.getContext('2d');
    if (!ctx) return;
    const k = picture.width / rect.w;
    const css = getComputedStyle(heading);
    ctx.setTransform(k, 0, 0, k, -rect.x * k, -rect.y * k);
    ctx.font = `${css.fontWeight} ${css.fontSize} ${css.fontFamily}`;
    if ('letterSpacing' in ctx) ctx.letterSpacing = css.letterSpacing;
    ctx.fillStyle = '#fff';
    ctx.textBaseline = 'middle';
    heading.querySelectorAll('span').forEach((el) => {
      const r = rectOf(el);
      ctx.fillText(el.textContent ?? '', r.x, r.y + r.h / 2);
    });
  };

  const snapshot = () => {
    const picture = station.snapshot(rect);
    paintHeadline(picture);
    return picture;
  };

  const copyImage = () => {
    if (!('ClipboardItem' in window) || !navigator.clipboard) {
      toast('This browser can’t copy images.');
      return;
    }
    const picture = snapshot();
    const png = new Promise<Blob>((resolve, reject) =>
      picture.toBlob((b) => (b ? resolve(b) : reject(new Error('No image'))), 'image/png'),
    );
    navigator.clipboard.write([new ClipboardItem({ 'image/png': png })]).then(
      () => toast('Image copied. Paste it anywhere.'),
      () => toast('Your browser blocked the clipboard.'),
    );
  };

  const run = (action: string | undefined) => {
    if (action === 'pin') {
      closePop();
      const h = hero.getBoundingClientRect();
      pinSnapshot(snapshot(), { ...rect, x: h.left + rect.x, y: h.top + rect.y });
    } else if (action === 'copy') {
      copyImage();
    } else if (action === 'text' || action === 'translate') {
      open(action);
    }
  };

  bar.querySelectorAll<HTMLButtonElement>('[data-action]').forEach((b) =>
    b.addEventListener('click', () => run(b.dataset.action)),
  );
  document.getElementById('pop-close')?.addEventListener('click', () => {
    closePop();
    sel.focus({ preventScroll: true });
  });
  popCopy.addEventListener('click', () => void copyText(popText, 'Copied to your clipboard'));

  const freeze = (seconds: number) => {
    if (hero.dataset.state !== 'running') return;
    hero.dataset.state = 'stopping';
    station.stop(stops++, seconds);
  };
  const letGo = () => {
    if (hero.dataset.state !== 'frozen' || !station.canMove) return;
    closePop();
    hero.dataset.state = 'running';
    toggleLabel.textContent = 'Freeze it';
    hint.textContent = 'Too fast to read.';
    station.resume();
  };
  const onStill = () => {
    hero.dataset.state = 'frozen';
    toggleLabel.textContent = 'Let it go';
    hint.textContent = matchMedia('(pointer: coarse)').matches
      ? 'Tap a sign.'
      : 'Click a sign, or drag anywhere.';
    station.shutter();
    snapTo(mainSign(), false);
    // Show the payoff once, without waiting to be asked.
    if (stops === 1) window.setTimeout(() => hero.dataset.state === 'frozen' && snapped && pop.hidden && open('translate', false), 700);
  };
  toggle.addEventListener('click', () => (hero.dataset.state === 'frozen' ? letGo() : freeze(0.5)));
  window.addEventListener('keydown', (e) => {
    if (!e.altKey || e.code !== 'KeyO' || e.repeat || hero.getBoundingClientRect().bottom < 200) return;
    e.preventDefault();
    if (hero.dataset.state === 'frozen') letGo();
    else freeze(0.5);
  });

  let drag: { mode: string; sx: number; sy: number; from: Rect; moved: boolean } | null = null;
  const point = (e: PointerEvent) => {
    const h = hero.getBoundingClientRect();
    return { x: e.clientX - h.left, y: e.clientY - h.top };
  };

  hero.addEventListener('pointerdown', (e) => {
    const t = e.target as HTMLElement;
    if (e.button !== 0 || t.closest('a, button, #bar, #pop')) return;
    if (hero.dataset.state !== 'frozen') {
      freeze(0.5);
      return;
    }
    const p = point(e);
    const mode = t.dataset.handle ?? (t.closest('#sel') ? 'move' : 'draw');
    drag = { mode, sx: p.x, sy: p.y, from: { ...rect }, moved: false };
    hero.setPointerCapture(e.pointerId);
  });

  hero.addEventListener('pointermove', (e) => {
    if (!drag) return;
    const p = point(e);
    const dx = p.x - drag.sx;
    const dy = p.y - drag.sy;
    if (!drag.moved) {
      if (Math.hypot(dx, dy) < 5) return;
      drag.moved = true;
      snapped = null;
      closePop();
      hero.classList.add('is-drawing');
    }
    const f = drag.from;
    if (drag.mode === 'move') {
      setRect({ ...f, x: f.x + dx, y: f.y + dy });
    } else if (drag.mode === 'draw') {
      setRect({ x: Math.min(drag.sx, p.x), y: Math.min(drag.sy, p.y), w: Math.abs(dx), h: Math.abs(dy) });
    } else {
      let { x, y, w, h } = f;
      if (drag.mode.includes('e')) w = Math.max(MIN, f.w + dx);
      if (drag.mode.includes('s')) h = Math.max(MIN, f.h + dy);
      if (drag.mode.includes('w')) {
        w = Math.max(MIN, f.w - dx);
        x = f.x + f.w - w;
      }
      if (drag.mode.includes('n')) {
        h = Math.max(MIN, f.h - dy);
        y = f.y + f.h - h;
      }
      setRect({ x, y, w, h });
    }
  });

  hero.addEventListener('pointerup', (e) => {
    if (drag && !drag.moved) {
      const p = point(e);
      snapTo(targets().find(({ rect: r }) => p.x > r.x && p.x < r.x + r.w && p.y > r.y && p.y < r.y + r.h));
    }
    drag = null;
    hero.classList.remove('is-drawing');
  });
  hero.addEventListener('pointercancel', () => {
    drag = null;
    hero.classList.remove('is-drawing');
  });

  hero.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && !pop.hidden) {
      closePop();
      sel.focus({ preventScroll: true });
      return;
    }
    if (e.target !== sel || e.ctrlKey || e.metaKey || e.altKey) return;
    const step = e.shiftKey ? 10 : 1;
    const nudge: Record<string, [number, number]> = {
      ArrowLeft: [-step, 0],
      ArrowRight: [step, 0],
      ArrowUp: [0, -step],
      ArrowDown: [0, step],
    };
    const key = e.key.toLowerCase();
    if (nudge[e.key]) {
      snapped = null;
      closePop();
      setRect({ ...rect, x: rect.x + nudge[e.key][0], y: rect.y + nudge[e.key][1] });
    } else if (key === 'w') {
      const all = targets();
      snapTo(all[(all.findIndex((t) => t.key === snapped) + 1) % all.length]);
    } else if (key === 'o') run('text');
    else if (key === 't') run('translate');
    else if (key === 'p') run('pin');
    else if (key === 'enter') run('copy');
    else return;
    e.preventDefault();
  });

  const station = await Station.create(canvas, { layout, onStill });
  hero.dataset.state = 'running';
  let known = '';
  new ResizeObserver(() => {
    const now = `${hero.clientWidth} ${hero.clientHeight}`;
    if (now === known) return;
    known = now;
    station.resize();
    if (hero.dataset.state !== 'frozen') return;
    if (snapped) snapTo(targets().find((t) => t.key === snapped) ?? mainSign(), false);
    else setRect(rect);
  }).observe(hero);

  if (matchMedia('(prefers-reduced-motion: reduce)').matches || !station.canMove) {
    toggle.hidden = !station.canMove;
    freeze(0);
  } else {
    // Let the train rush by long enough to be unreadable, then stop it once unprompted.
    window.setTimeout(() => freeze(0.6), 2600);
  }
}
