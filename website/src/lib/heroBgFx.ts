import { prefersReducedMotion } from './utils';

type Rect = { x: number; y: number; w: number; h: number };

// Module-level hooks so modals.ts (live snip) can freeze on demand & crop the exact video frame.
let freezeController: {
  freeze: (withFlash?: boolean) => void;
  replay: () => void;
  isFrozen: () => boolean;
  captureRegion: (rect: Rect) => HTMLCanvasElement | null;
} | null = null;

export function triggerHeroFreeze(withFlash = true): void {
  freezeController?.freeze(withFlash);
}

export function captureHeroRegionCanvas(rect: Rect): HTMLCanvasElement | null {
  return freezeController?.captureRegion(rect) ?? null;
}

/**
 * Hero "Breaking the Lock" (Photorealistic Veo Video Player):
 * - Plays `/hero-freeze.mp4` (~5s) on load: blurred text trapped in frosted glass slabs,
 *   sliced by a coral scan line (~0.68s) that dispatches `reticle:scan` to sweep the
 *   headline beam in unison, followed by a slow-motion shatter releasing crisp 3D glyphs.
 * - At the frozen final frame (end of clip, ~5s) — or immediately when pressing S /
 *   clicking "Try a live snip" — calls `video.pause()`, fires the shutter flash, and
 *   dispatches `reticle:freeze` so the coral marquee locks around "unselectable.".
 * - Keeps gentle desktop mouse parallax and honors `prefers-reduced-motion`.
 */
export function initHeroBgFx(): void {
  const hero = document.getElementById('top');
  const bgWrap = hero?.querySelector<HTMLElement>('.hero-bg');
  const stage = document.getElementById('hero-bg-stage');
  const video = document.getElementById('hero-freeze-video') as HTMLVideoElement | null;
  const dimEl = document.getElementById('hero-freeze-dim');
  const flashEl = document.getElementById('hero-shutter-flash');
  const replayBtn = document.getElementById('hero-replay-freeze');
  const labelEl = document.getElementById('hero-freeze-label');

  if (!hero || !bgWrap || !stage) return;

  const reduced = prefersReducedMotion();
  const finePointer = window.matchMedia('(pointer: fine)').matches;

  // Fallback image for cropping if video hasn't decoded a frame yet or reduced motion is active
  const fallbackImg = new Image();
  fallbackImg.decoding = 'async';
  fallbackImg.src = reduced ? './hero-freeze-poster.webp' : './hero-bg.webp';

  let visible = true;
  let rafId = 0;
  let lastNow = performance.now();

  let targetNx = 0;
  let targetNy = 0;
  let curNx = 0;
  let curNy = 0;

  const SCAN_TRIGGER_TIME = 0.72;

  let frozen = false;
  let scanFired = false;
  let scanRafId = 0;
  let safetyTimer: number | null = null;

  const clearSafetyTimer = () => {
    if (safetyTimer !== null) {
      window.clearTimeout(safetyTimer);
      safetyTimer = null;
    }
  };

  const stopScanWatch = () => {
    if (scanRafId) {
      cancelAnimationFrame(scanRafId);
      scanRafId = 0;
    }
  };

  const watchScanCue = () => {
    if (!video || scanFired || frozen) {
      scanRafId = 0;
      return;
    }
    // Guard against stale pre-seek currentTime (e.g. 4.96s -> 0s on Replay)
    if (!video.seeking && video.currentTime >= SCAN_TRIGGER_TIME && video.currentTime < 2.5) {
      scanFired = true;
      scanRafId = 0;
      window.dispatchEvent(new CustomEvent('reticle:scan'));
      return;
    }
    scanRafId = requestAnimationFrame(watchScanCue);
  };

  const startScanWatch = () => {
    if (!video || reduced || scanFired || frozen || scanRafId) return;
    scanRafId = requestAnimationFrame(watchScanCue);
  };

  const fireShutterFlash = () => {
    if (!flashEl || reduced) return;
    flashEl.classList.remove('is-flashing');
    void flashEl.offsetWidth;
    flashEl.classList.add('is-flashing');
  };

  const performFreeze = (withFlash = true) => {
    clearSafetyTimer();
    stopScanWatch();
    if (frozen) return;
    frozen = true;
    if (video && !video.paused) {
      video.pause();
    }
    if (withFlash) fireShutterFlash();
    dimEl?.classList.add('is-frozen');
    if (labelEl) {
      labelEl.innerHTML = 'Frozen mid-air. Press <kbd class="keycap mx-0.5">S</kbd> to snip &amp; pin it.';
    }
    window.dispatchEvent(new CustomEvent('reticle:freeze', { detail: { frozen: true } }));
  };

  const startPlayback = () => {
    if (!video || reduced) {
      performFreeze(false);
      return;
    }
    clearSafetyTimer();
    stopScanWatch();
    frozen = false;
    scanFired = false;
    dimEl?.classList.remove('is-frozen');
    if (labelEl) {
      labelEl.textContent = 'In motion…';
    }
    window.dispatchEvent(new CustomEvent('reticle:freeze', { detail: { frozen: false } }));

    try {
      video.currentTime = 0;
    } catch {
      // Ignore seek error before metadata loads
    }

    const playPromise = video.play();
    if (playPromise && typeof playPromise.catch === 'function') {
      playPromise.catch(() => {
        // Autoplay blocked (e.g. battery saver): show crisp frozen state cleanly
        performFreeze(false);
      });
    }

    startScanWatch();

    // Safety fallback if video stalls or network is slow (clip is ~4.96s)
    safetyTimer = window.setTimeout(() => {
      if (!frozen) performFreeze(true);
    }, 7000);
  };

  const captureRegion = (rect: Rect): HTMLCanvasElement | null => {
    const bgRect = bgWrap.getBoundingClientRect();
    const out = document.createElement('canvas');
    const outDpr = Math.min(window.devicePixelRatio || 1, 2);
    const w = Math.max(1, Math.round(rect.w));
    const h = Math.max(1, Math.round(rect.h));
    out.width = Math.round(w * outDpr);
    out.height = Math.round(h * outDpr);
    const octx = out.getContext('2d');
    if (!octx) return null;

    octx.setTransform(outDpr, 0, 0, outDpr, 0, 0);
    octx.fillStyle = '#F1F2F4';
    octx.fillRect(0, 0, w, h);

    // Pick the live paused video frame when ready, else fallback studio image
    const hasVideoFrame = Boolean(video && !reduced && video.readyState >= 2 && video.videoWidth > 0);
    const source: CanvasImageSource | null = hasVideoFrame
      ? video
      : fallbackImg.complete && fallbackImg.naturalWidth > 0
        ? fallbackImg
        : null;
    const srcW = hasVideoFrame && video ? video.videoWidth : fallbackImg.naturalWidth;
    const srcH = hasVideoFrame && video ? video.videoHeight : fallbackImg.naturalHeight;

    if (source && srcW > 0 && srcH > 0) {
      // Mirror CSS: stage inset -24px, object-fit: cover, object-position: center 54%, scale(1.035)
      const boxW = bgRect.width + 48;
      const boxH = bgRect.height + 48;
      const sc = Math.max(boxW / srcW, boxH / srcH);
      const dw = srcW * sc;
      const dh = srcH * sc;
      const dx = -24 + (boxW - dw) * 0.5;
      const dy = -24 + (boxH - dh) * 0.54;
      const cx = bgRect.width / 2;
      const cy = bgRect.height / 2;
      const k = 1.035;

      octx.save();
      octx.filter = 'brightness(1.04) contrast(1.02)';
      octx.drawImage(
        source,
        bgRect.left + cx + (dx - cx) * k - rect.x,
        bgRect.top + cy + (dy - cy) * k - rect.y,
        dw * k,
        dh * k,
      );
      octx.restore();
    }

    return out;
  };

  freezeController = {
    freeze: performFreeze,
    replay: startPlayback,
    isFrozen: () => frozen,
    captureRegion,
  };

  const kick = () => {
    if (visible && !rafId) {
      lastNow = performance.now();
      rafId = requestAnimationFrame(frame);
    }
  };

  const frame = (now: number) => {
    if (!visible) {
      rafId = 0;
      return;
    }
    const dt = Math.min(Math.max((now - lastNow) / 1000, 1 / 240), 1 / 20);
    lastNow = now;

    const ease = 1 - Math.exp(-7.5 * dt);
    curNx += (targetNx - curNx) * ease;
    curNy += (targetNy - curNy) * ease;
    stage.style.transform = `perspective(1200px) translate3d(${(-curNx * 18).toFixed(2)}px, ${(-curNy * 12).toFixed(2)}px, 0) rotateY(${(curNx * 1.8).toFixed(2)}deg) rotateX(${(-curNy * 1.4).toFixed(2)}deg) scale(1.035)`;

    const settling = Math.abs(targetNx - curNx) > 0.0005 || Math.abs(targetNy - curNy) > 0.0005;
    rafId = settling ? requestAnimationFrame(frame) : 0;
  };

  if (finePointer && !reduced) {
    hero.addEventListener('pointermove', (e) => {
      targetNx = e.clientX / Math.max(1, window.innerWidth) - 0.5;
      targetNy = e.clientY / Math.max(1, window.innerHeight) - 0.5;
      kick();
    });
    hero.addEventListener('pointerleave', () => {
      targetNx = 0;
      targetNy = 0;
      kick();
    });
  }

  if (video && !reduced) {
    const markReady = () => video.classList.add('is-ready');
    if (video.readyState >= 2) markReady();
    video.addEventListener('loadeddata', markReady);
    video.addEventListener('playing', () => {
      markReady();
      startScanWatch();
    });
    video.addEventListener('ended', () => performFreeze(true));
  }

  replayBtn?.addEventListener('click', () => {
    if (!reduced) startPlayback();
  });

  const io = new IntersectionObserver(
    (entries) => {
      visible = entries.some((e) => e.isIntersecting);
      if (visible) kick();
    },
    { threshold: 0.01 },
  );
  io.observe(bgWrap);

  if (reduced) {
    performFreeze(false);
  } else {
    startPlayback();
  }
}
