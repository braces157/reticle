import { copyText, prefersReducedMotion } from './utils';

/**
 * Frame-rate-independent spring-driven optical X-Ray headline ("unselectable.").
 * Sweeps smoothly at 120 FPS, scrubs directly with pointer hover, and pauses off-screen.
 */
export function initHeroScan(): void {
  const marquee = document.getElementById('hero-ocr-word');
  const statusEl = document.getElementById('hero-word-status');
  if (!marquee) return;

  let value = 64;
  let target = 64;
  let velocity = 0;
  const stiffness = 260;
  const damping = 26;

  const reduced = prefersReducedMotion();
  let hovering = false;
  let visible = true;
  let phase = 0;
  let rafId = 0;
  let lastTime = 0;

  const render = () => {
    marquee.style.setProperty('--scan-x', `${value.toFixed(2)}%`);
  };

  const tick = (now: number) => {
    if (!visible) {
      rafId = 0;
      lastTime = 0;
      return;
    }
    const dt = lastTime ? Math.min(Math.max((now - lastTime) / 1000, 1 / 240), 1 / 24) : 1 / 60;
    lastTime = now;

    if (!hovering && !reduced) {
      phase += dt * 1.1;
      target = 52 + Math.sin(phase) * 40;
    }

    const force = (target - value) * stiffness;
    const damp = -velocity * damping;
    velocity += (force + damp) * dt;
    value += velocity * dt;

    const settled = Math.abs(target - value) < 0.05 && Math.abs(velocity) < 0.05;
    if (settled) {
      value = target;
      velocity = 0;
    }
    render();

    if ((!hovering && !reduced) || !settled) {
      rafId = requestAnimationFrame(tick);
    } else {
      rafId = 0;
      lastTime = 0;
    }
  };

  const kick = () => {
    if (visible && !rafId) {
      lastTime = performance.now();
      rafId = requestAnimationFrame(tick);
    }
  };

  const io = new IntersectionObserver(
    (entries) => {
      visible = entries.some((e) => e.isIntersecting);
      if (visible && !reduced) kick();
    },
    { threshold: 0.01 },
  );
  io.observe(marquee);

  marquee.addEventListener('pointerenter', () => {
    hovering = true;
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
    if (!reduced) kick();
  });

  marquee.addEventListener('click', () => {
    target = 100;
    kick();
    void copyText('unselectable.', 'Copied "unselectable." to clipboard');
    if (statusEl) {
      statusEl.textContent = 'Copied ✓';
      window.setTimeout(() => {
        statusEl.textContent = 'Copy selection';
      }, 1500);
    }
  });

  render();
  if (!reduced) kick();
}
