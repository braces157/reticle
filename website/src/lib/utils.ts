export function prefersReducedMotion(): boolean {
  return window.matchMedia('(prefers-reduced-motion: reduce)').matches;
}

let toastTimer = 0;

export function showToast(msg: string): void {
  const el = document.getElementById('toast');
  const txt = document.getElementById('toast-msg');
  if (!el || !txt) return;
  txt.textContent = msg;
  el.classList.add('is-visible');
  window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => el.classList.remove('is-visible'), 2200);
}

export async function copyText(text: string, label = 'Copied to clipboard'): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    document.execCommand('copy');
    ta.remove();
  }
  showToast(label);
}

/** Zero-overhead native IntersectionObserver reveals, staggered bars, & counters. */
export function initScrollReveals(): void {
  const els = document.querySelectorAll<HTMLElement>('.fade-in, .stagger-grid');
  const bars = document.querySelectorAll<HTMLElement>('.bench-bar');
  const counters = document.querySelectorAll<HTMLElement>('[data-count-to]');

  if (prefersReducedMotion()) {
    els.forEach((el) => el.classList.add('is-shown'));
    bars.forEach((b) => {
      b.style.width = b.dataset.width ?? '50%';
    });
    counters.forEach((c) => {
      c.textContent = c.dataset.countTo ?? c.textContent;
    });
    return;
  }

  const animateCounter = (el: HTMLElement) => {
    const raw = el.dataset.countTo ?? '';
    const end = parseFloat(raw);
    if (!Number.isFinite(end)) return;
    const decimals = raw.includes('.') ? raw.split('.')[1].length : 0;
    const duration = 900;
    const start = performance.now();
    const step = (now: number) => {
      const t = Math.min(1, (now - start) / duration);
      const eased = 1 - Math.pow(1 - t, 3);
      el.textContent = (end * eased).toFixed(decimals);
      if (t < 1) requestAnimationFrame(step);
      else el.textContent = raw;
    };
    requestAnimationFrame(step);
  };

  let barIndex = 0;
  const io = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        const target = entry.target as HTMLElement;
        if (target.classList.contains('fade-in') || target.classList.contains('stagger-grid')) {
          target.classList.add('is-shown');
        }
        if (target.classList.contains('bench-bar')) {
          const delay = barIndex++ * 130;
          target.style.transitionDelay = `${delay}ms`;
          target.style.width = target.dataset.width ?? '50%';
        }
        if (target.hasAttribute('data-count-to')) {
          animateCounter(target);
        }
        io.unobserve(target);
      }
    },
    { threshold: 0.12 },
  );

  els.forEach((el) => io.observe(el));
  bars.forEach((b) => io.observe(b));
  counters.forEach((c) => io.observe(c));
}
