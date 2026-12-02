import { copyText } from './utils';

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
    snipping = true;
    overlay.classList.remove('hidden');
    box.classList.add('hidden');
    hud.classList.add('hidden');
  };

  const closeSnip = () => {
    snipping = false;
    dragging = false;
    overlay?.classList.add('hidden');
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
      hud.style.left = `${Math.min(window.innerWidth - 200, Math.max(16, rect.x))}px`;
      hud.style.top = `${Math.min(window.innerHeight - 60, rect.y + rect.h + 12)}px`;
    }
  });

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
