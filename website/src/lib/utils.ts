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

/** Zero-overhead native IntersectionObserver reveals + footprint bar growth. */
export function initScrollReveals(): void {
  const els = document.querySelectorAll<HTMLElement>('.fade-in');
  const bars = document.querySelectorAll<HTMLElement>('.bench-bar');

  if (prefersReducedMotion()) {
    els.forEach((el) => el.classList.add('is-shown'));
    bars.forEach((b) => {
      b.style.width = b.dataset.width ?? '50%';
    });
    return;
  }

  const io = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        const target = entry.target as HTMLElement;
        if (target.classList.contains('fade-in')) {
          target.classList.add('is-shown');
        }
        if (target.classList.contains('bench-bar')) {
          target.style.width = target.dataset.width ?? '50%';
        }
        io.unobserve(target);
      }
    },
    { threshold: 0.12 },
  );

  els.forEach((el) => io.observe(el));
  bars.forEach((b) => io.observe(b));
}
