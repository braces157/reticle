import { copyText, showToast } from './utils';
import { captureHeroRegionCanvas, triggerHeroFreeze } from './heroBgFx';

export function initModalsAndLiveSnip(): void {
  const dlModal = document.getElementById('download-modal');
  const scModal = document.getElementById('shortcuts-modal');
  const mobBtn = document.getElementById('mobile-menu-btn');
  const mobMenu = document.getElementById('mobile-menu');

  const setOpen = (el: HTMLElement | null, open: boolean) => {
    if (!el) return;
    el.classList.toggle('is-open', open);
    el.setAttribute('aria-hidden', open ? 'false' : 'true');
  };

  const closeAll = () => {
    setOpen(dlModal, false);
    setOpen(scModal, false);
  };

  document.querySelectorAll('.open-dl-btn').forEach((b) =>
    b.addEventListener('click', () => {
      closeAll();
      setOpen(dlModal, true);
    }),
  );

  document.querySelectorAll('.open-sc-btn').forEach((b) =>
    b.addEventListener('click', () => {
      closeAll();
      setOpen(scModal, true);
    }),
  );

  document.querySelectorAll('.close-modal-btn').forEach((b) => b.addEventListener('click', closeAll));

  [dlModal, scModal].forEach((m) =>
    m?.addEventListener('click', (e) => {
      if (e.target === m) closeAll();
    }),
  );

  mobBtn?.addEventListener('click', () => {
    const open = mobMenu?.classList.toggle('hidden') === false;
    mobBtn.setAttribute('aria-expanded', String(open));
    document.getElementById('site-header')?.classList.toggle('is-scrolled', open || window.scrollY > 8);
  });
  mobMenu?.querySelectorAll('a').forEach((a) =>
    a.addEventListener('click', () => {
      mobMenu.classList.add('hidden');
      mobBtn?.setAttribute('aria-expanded', 'false');
    }),
  );

  document.getElementById('copy-cargo-btn')?.addEventListener('click', () => {
    void copyText('cargo build --release', 'Copied: cargo build --release');
  });

  document.getElementById('copy-exe-btn')?.addEventListener('click', () => {
    void copyText('.\\target\\release\\reticle.exe', 'Copied launch command');
  });

  document.getElementById('copy-config-btn')?.addEventListener('click', () => {
    const json = JSON.stringify(
      {
        hotkey: 'Ctrl+Shift+O',
        target_language: 'en',
        mode: 'byok',
        speculative_prefetch: true,
        ai_provider: { provider: 'gemini', api_key: 'YOUR_KEY', model: 'gemini-2.5-flash' },
      },
      null,
      2,
    );
    void copyText(json, 'Copied config.json template');
  });

  // Live "Snip This Page" crosshair mode (S key or button)
  const overlay = document.getElementById('live-snip-overlay');
  const box = document.getElementById('live-snip-box');
  const dims = document.getElementById('live-snip-dims');
  const hud = document.getElementById('live-snip-hud');
  const pinRegion = document.getElementById('live-snip-pin');
  const copyRegion = document.getElementById('live-snip-copy');
  const exitSnip = document.getElementById('live-snip-exit');

  let snipping = false;
  let dragging = false;
  let sx = 0;
  let sy = 0;
  let rect = { x: 0, y: 0, w: 0, h: 0 };

  const openSnip = () => {
    if (!overlay || !box || !hud) return;
    closeAll();
    triggerHeroFreeze(true);
    snipping = true;
    overlay.style.touchAction = 'none';
    overlay.classList.remove('hidden');
    box.classList.add('hidden');
    hud.classList.add('hidden');
  };

  const closeSnip = () => {
    snipping = false;
    dragging = false;
    overlay?.classList.add('hidden');
  };

  const spawnPinnedCard = () => {
    const w = Math.max(140, Math.min(460, Math.round(rect.w)));
    const h = Math.max(90, Math.min(340, Math.round(rect.h)));
    const card = document.createElement('div');
    card.className = 'live-pinned-card';
    card.style.left = `${Math.max(12, Math.min(window.innerWidth - w - 12, Math.round(rect.x)))}px`;
    card.style.top = `${Math.max(12, Math.min(window.innerHeight - h - 44, Math.round(rect.y) - 6))}px`;
    card.style.width = `${w}px`;

    // Compact dark Reticle pin titlebar
    const bar = document.createElement('div');
    bar.className =
      'screen px-3 py-1.5 flex items-center justify-between gap-2 text-[12px] border-b border-line';
    bar.innerHTML = `<span class="inline-flex items-center gap-1.5 font-medium"><span class="led-dot"></span>Pinned · ${Math.round(rect.w)}×${Math.round(rect.h)}</span><button type="button" class="text-muted hover:text-ink px-1 leading-none cursor-pointer" aria-label="Unpin">✕</button>`;

    const body = document.createElement('div');
    body.className = 'relative overflow-hidden bg-[#F1F2F4]';
    body.style.height = `${h}px`;

    const snap = captureHeroRegionCanvas({ x: rect.x, y: rect.y, w, h });
    if (snap) {
      snap.style.width = '100%';
      snap.style.height = '100%';
      snap.style.display = 'block';
      body.appendChild(snap);
    }

    card.appendChild(bar);
    card.appendChild(body);
    document.body.appendChild(card);

    bar.querySelector('button')?.addEventListener('click', (e) => {
      e.stopPropagation();
      card.remove();
    });

    // Drag to reposition anywhere on the viewport (mouse + touch)
    let dragActive = false;
    let startX = 0;
    let startY = 0;
    let origL = 0;
    let origT = 0;
    let zoom = 1;

    card.addEventListener('pointerdown', (e) => {
      if ((e.target as HTMLElement).closest('button')) return;
      dragActive = true;
      card.setPointerCapture(e.pointerId);
      startX = e.clientX;
      startY = e.clientY;
      origL = parseFloat(card.style.left) || 0;
      origT = parseFloat(card.style.top) || 0;
    });

    card.addEventListener('pointermove', (e) => {
      if (!dragActive) return;
      card.style.left = `${origL + (e.clientX - startX)}px`;
      card.style.top = `${origT + (e.clientY - startY)}px`;
    });

    const endDrag = () => {
      dragActive = false;
    };
    card.addEventListener('pointerup', endDrag);
    card.addEventListener('pointercancel', endDrag);

    // Scroll wheel to zoom the floating pin (just like real Reticle!)
    card.addEventListener(
      'wheel',
      (e) => {
        e.preventDefault();
        zoom = Math.max(0.65, Math.min(1.65, zoom + (e.deltaY < 0 ? 0.08 : -0.08)));
        card.style.transform = `scale(${zoom.toFixed(2)})`;
        card.style.transformOrigin = 'top left';
      },
      { passive: false },
    );

    closeSnip();
    showToast('Pinned on top — drag to move, scroll to zoom');
  };

  document.querySelectorAll('.open-snip-btn').forEach((b) => b.addEventListener('click', openSnip));
  exitSnip?.addEventListener('click', closeSnip);

  overlay?.addEventListener('pointerdown', (e) => {
    if ((e.target as HTMLElement).closest('button')) return;
    dragging = true;
    sx = e.clientX;
    sy = e.clientY;
    box?.classList.remove('hidden');
    hud?.classList.add('hidden');
  });

  overlay?.addEventListener('pointermove', (e) => {
    if (!dragging || !box || !dims) return;
    const x = Math.min(sx, e.clientX);
    const y = Math.min(sy, e.clientY);
    const w = Math.max(8, Math.abs(e.clientX - sx));
    const h = Math.max(8, Math.abs(e.clientY - sy));
    rect = { x, y, w, h };
    box.style.left = `${x}px`;
    box.style.top = `${y}px`;
    box.style.width = `${w}px`;
    box.style.height = `${h}px`;
    dims.textContent = `${Math.round(w)} × ${Math.round(h)} px`;
  });

  overlay?.addEventListener('pointerup', () => {
    if (!dragging || !hud) return;
    dragging = false;
    if (rect.w > 18 && rect.h > 18) {
      hud.classList.remove('hidden');
      hud.style.left = `${Math.min(window.innerWidth - 260, Math.max(16, rect.x))}px`;
      hud.style.top = `${Math.min(window.innerHeight - 60, rect.y + rect.h + 12)}px`;
    }
  });

  pinRegion?.addEventListener('click', spawnPinnedCard);

  copyRegion?.addEventListener('click', () => {
    void copyText(
      `Reticle Snip: x=${Math.round(rect.x)} y=${Math.round(rect.y)} w=${Math.round(rect.w)} h=${Math.round(rect.h)}`,
      `Captured ${Math.round(rect.w)}×${Math.round(rect.h)} px`,
    );
    closeSnip();
  });

  window.addEventListener('keydown', (e) => {
    const tag = (e.target as HTMLElement | null)?.tagName ?? '';
    if (e.key === 'Escape') {
      closeAll();
      if (snipping) closeSnip();
      return;
    }
    if (tag === 'INPUT' || tag === 'TEXTAREA') return;
    if (snipping && e.key.toLowerCase() === 'p' && rect.w > 18 && rect.h > 18) {
      e.preventDefault();
      spawnPinnedCard();
      return;
    }
    if (e.key === '?') {
      e.preventDefault();
      closeAll();
      setOpen(scModal, true);
    } else if (e.key.toLowerCase() === 's' && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      openSnip();
    }
  });
}
