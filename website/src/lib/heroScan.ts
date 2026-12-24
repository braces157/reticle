import { copyText, prefersReducedMotion } from './utils';

/**
 * Headline marquee ("unselectable.") synchronized with "Breaking the Lock":
 * - Starts blurred/ghosted while text is locked inside the frosted glass slabs.
 * - On `reticle:scan` (~0.68s, as the coral scan beam crosses the glass), sweeps
 *   the coral scanline 0% -> 100%, unlocking the word into crisp solid ink.
 * - On `reticle:freeze` (~5s end-of-clip or immediately on pressing S), locks
 *   the coral marquee outline + corner handles around "unselectable." (and
 *   completes the scan sweep if triggered early).
 * - Pointer hover lets the user scrub the scanline interactively and
 *   returns smoothly to its current settled state on leave.
 */
export function initHeroScan(): void {
  const marquee = document.getElementById('hero-ocr-word');
  const statusEl = document.getElementById('hero-word-status');
  if (!marquee) return;

  const reduced = prefersReducedMotion();
  let value = reduced ? 100 : 0;
  let target = reduced ? 100 : 0;
  let velocity = 0;
  const stiffness = 240;
  const damping = 26;

  let hovering = false;
  let frozen = reduced;
  let scanned = reduced;
  let rafId = 0;
  let lastTime = 0;

  const render = () => {
    marquee.style.setProperty('--scan-x', `${value.toFixed(2)}%`);
  };

  const tick = (now: number) => {
    const dt = lastTime ? Math.min(Math.max((now - lastTime) / 1000, 1 / 240), 1 / 24) : 1 / 60;
    lastTime = now;

    const force = (target - value) * stiffness;
    const damp = -velocity * damping;
    velocity += (force + damp) * dt;
    value += velocity * dt;

    const settled = Math.abs(target - value) < 0.08 && Math.abs(velocity) < 0.08;
    if (settled) {
      value = target;
      velocity = 0;
    }
    render();

    if (!settled) {
      rafId = requestAnimationFrame(tick);
    } else {
      rafId = 0;
      lastTime = 0;
      if (!hovering && (frozen || scanned) && value >= 99.5) {
        marquee.classList.remove('is-scanning');
      }
    }
  };

  const kick = () => {
    if (!rafId) {
      lastTime = performance.now();
      rafId = requestAnimationFrame(tick);
    }
  };

  window.addEventListener('reticle:scan', () => {
    scanned = true;
    if (reduced || hovering) return;
    marquee.classList.add('is-scanning');
    target = 100;
    kick();
  });

  window.addEventListener('reticle:freeze', (e) => {
    const isFrozen = Boolean((e as CustomEvent<{ frozen?: boolean }>).detail?.frozen);
    frozen = isFrozen;
    marquee.classList.toggle('is-frozen', isFrozen);
    if (isFrozen) {
      scanned = true;
      target = 100;
      if (reduced) {
        value = 100;
        render();
        marquee.classList.remove('is-scanning');
      } else if (value < 99.5) {
        marquee.classList.add('is-scanning');
        kick();
      } else {
        marquee.classList.remove('is-scanning');
      }
    } else {
      scanned = false;
      marquee.classList.remove('is-scanning');
      value = 0;
      target = 0;
      velocity = 0;
      render();
    }
  });

  marquee.addEventListener('pointerenter', () => {
    hovering = true;
    marquee.classList.add('is-frozen', 'is-scanning');
  });

  marquee.addEventListener('pointermove', (e) => {
    const r = marquee.getBoundingClientRect();
    const pct = Math.max(4, Math.min(100, ((e.clientX - r.left) / Math.max(1, r.width)) * 100));
    target = pct;
    if (reduced) {
      value = pct;
      render();
    } else {
      kick();
    }
  });

  marquee.addEventListener('pointerleave', () => {
    hovering = false;
    target = frozen || scanned ? 100 : 0;
    if (reduced) {
      value = target;
      render();
      marquee.classList.remove('is-scanning');
    } else {
      kick();
    }
  });

  marquee.addEventListener('click', () => {
    target = 100;
    marquee.classList.add('is-frozen');
    kick();
    void copyText('unselectable.', 'Copied "unselectable." to clipboard');
    if (statusEl) {
      statusEl.textContent = 'Copied ✓';
      window.setTimeout(() => {
        statusEl.textContent = 'Copy selection';
      }, 1500);
    }
  });

  if (reduced) {
    marquee.classList.add('is-frozen');
  }
  render();
}
