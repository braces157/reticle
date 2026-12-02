import { mountHwSlider } from './hwSlider';
import { copyText } from './utils';

type ModeId = 'annotate' | 'pin' | 'ocr' | 'explain';
type ToolId = 'snip' | 'rect' | 'arrow' | 'mosaic';

interface ModePreset {
  box: { x: number; y: number; w: number; h: number };
  badge: string;
  timing: string;
  title: string;
  body: string;
  tool: ToolId;
}

const PRESETS: Record<ModeId, ModePreset> = {
  annotate: {
    box: { x: 4, y: 8, w: 45, h: 41 },
    badge: 'Annotate & copy',
    timing: 'Instant · Offline',
    title: 'Ready to paste',
    body: 'Draw boxes (1), arrows (2), or permanent mosaic blur (5) right on the frozen screen.\nPress Enter or Ctrl+C to copy straight to your clipboard.',
    tool: 'arrow',
  },
  pin: {
    box: { x: 52, y: 8, w: 44, h: 41 },
    badge: 'Floating pin',
    timing: 'Always on top',
    title: 'Pinned above your apps',
    body: 'Drag the pinned card anywhere here and slide its opacity (25–100%).\nOn Windows: Scroll to zoom in or out, Shift+Scroll to fade it softly.',
    tool: 'snip',
  },
  ocr: {
    box: { x: 52, y: 54, w: 44, h: 38 },
    badge: 'Offline text copy',
    timing: '100% on your PC',
    title: 'Copied from dark screen',
    body: '東京・渋谷 夜間モード\n画像や動画からそのまま文字をコピー\n\nRecognized on your PC. No internet or account required.',
    tool: 'snip',
  },
  explain: {
    box: { x: 4, y: 54, w: 45, h: 38 },
    badge: 'AI explain (optional)',
    timing: 'Your own API key',
    title: 'Plain-English explanation',
    body: 'This error happens because `frame` is still being read while another line tries to modify it.\n\nFix: Finish reading `frame` first, or clone the small slice before editing.',
    tool: 'snip',
  },
};

interface Stroke {
  tool: ToolId;
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  color: string;
}

export function initSandbox(): void {
  const stage = document.getElementById('sb-stage');
  const boxEl = document.getElementById('sb-box');
  const sweepEl = document.getElementById('sb-ocr-sweep');
  const guideH = document.getElementById('sb-guide-h');
  const guideV = document.getElementById('sb-guide-v');
  const loupe = document.getElementById('sb-loupe');
  const canvas = document.getElementById('sb-canvas') as HTMLCanvasElement | null;
  const modeBtns = Array.from(document.querySelectorAll<HTMLButtonElement>('.sb-mode-btn'));
  const toolBtns = Array.from(document.querySelectorAll<HTMLButtonElement>('.sb-tool-btn'));
  const swatches = Array.from(document.querySelectorAll<HTMLButtonElement>('.sb-swatch'));
  const undoBtn = document.getElementById('sb-undo');
  const copyBtn = document.getElementById('sb-copy');
  const outBadge = document.getElementById('sb-out-badge');
  const outTime = document.getElementById('sb-out-time');
  const outTitle = document.getElementById('sb-out-title');
  const outBody = document.getElementById('sb-out-body');
  const pinEl = document.getElementById('sb-pin');
  const pinSliderRoot = document.getElementById('sb-pin-opacity');
  const pinVal = document.getElementById('sb-pin-val');

  if (!stage || !boxEl || !canvas) return;
  const ctx = canvas.getContext('2d');
  if (!ctx) return;

  const blurLayer = document.createElement('div');
  blurLayer.className = 'pointer-events-none absolute inset-0 z-[24] overflow-hidden';
  stage.insertBefore(blurLayer, canvas);

  let tool: ToolId = 'arrow';
  let color = '#EF4444';
  let strokes: Stroke[] = [];
  let box = { ...PRESETS.annotate.box };
  let currentText = PRESETS.annotate.body;

  const resize = () => {
    const r = stage.getBoundingClientRect();
    canvas.width = Math.max(1, Math.floor(r.width));
    canvas.height = Math.max(1, Math.floor(r.height));
    drawStrokes();
  };

  const renderBox = () => {
    boxEl.style.left = `${box.x}%`;
    boxEl.style.top = `${box.y}%`;
    boxEl.style.width = `${box.w}%`;
    boxEl.style.height = `${box.h}%`;
  };

  const drawStrokes = (live?: Stroke) => {
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    blurLayer.replaceChildren();
    const list = live ? [...strokes, live] : strokes;
    for (let i = 0; i < list.length; i++) {
      const s = list[i];
      if (s.tool === 'rect') {
        ctx.strokeStyle = s.color;
        ctx.lineWidth = 2;
        ctx.strokeRect(s.x1, s.y1, s.x2 - s.x1, s.y2 - s.y1);
      } else if (s.tool === 'arrow') {
        ctx.strokeStyle = s.color;
        ctx.fillStyle = s.color;
        ctx.lineWidth = 2.5;
        ctx.beginPath();
        ctx.moveTo(s.x1, s.y1);
        ctx.lineTo(s.x2, s.y2);
        ctx.stroke();
        const a = Math.atan2(s.y2 - s.y1, s.x2 - s.x1);
        const h = 10;
        ctx.beginPath();
        ctx.moveTo(s.x2, s.y2);
        ctx.lineTo(s.x2 - h * Math.cos(a - 0.44), s.y2 - h * Math.sin(a - 0.44));
        ctx.lineTo(s.x2 - h * Math.cos(a + 0.44), s.y2 - h * Math.sin(a + 0.44));
        ctx.closePath();
        ctx.fill();
      } else if (s.tool === 'mosaic') {
        const x0 = Math.min(s.x1, s.x2);
        const y0 = Math.min(s.y1, s.y2);
        const w = Math.abs(s.x2 - s.x1);
        const h = Math.abs(s.y2 - s.y1);
        if (w < 2 || h < 2) continue;
        const isLive = Boolean(live && i === list.length - 1);
        const patch = document.createElement('div');
        patch.style.position = 'absolute';
        patch.style.left = `${x0}px`;
        patch.style.top = `${y0}px`;
        patch.style.width = `${w}px`;
        patch.style.height = `${h}px`;
        patch.style.borderRadius = '4px';
        patch.style.backdropFilter = 'blur(11px) saturate(0.85)';
        patch.style.setProperty('-webkit-backdrop-filter', 'blur(11px) saturate(0.85)');
        patch.style.background = 'rgba(255, 255, 255, 0.03)';
        patch.style.boxShadow = isLive
          ? 'inset 0 0 0 1px rgba(255, 255, 255, 0.45)'
          : 'inset 0 0 0 1px rgba(255, 255, 255, 0.08)';
        blurLayer.appendChild(patch);
      }
    }
  };

  const setTool = (next: ToolId) => {
    tool = next;
    toolBtns.forEach((b) => {
      const on = b.dataset.tool === next;
      b.classList.toggle('seg-active', on);
      b.classList.toggle('text-muted', !on);
      b.classList.toggle('hover:text-ink', !on);
    });
  };

  let activeMode: ModeId = 'annotate';

  const fitBoxToPresetCard = (id: ModeId) => {
    const card = stage.querySelector<HTMLElement>(`[data-sb-card="${id}"]`);
    const sr = stage.getBoundingClientRect();
    if (card && sr.width > 0 && sr.height > 0) {
      const pad = 4;
      box = {
        x: ((card.offsetLeft - pad) / sr.width) * 100,
        y: ((card.offsetTop - pad) / sr.height) * 100,
        w: ((card.offsetWidth + pad * 2) / sr.width) * 100,
        h: ((card.offsetHeight + pad * 2) / sr.height) * 100,
      };
    } else {
      box = { ...PRESETS[id].box };
    }
    renderBox();
  };

  const setMode = (id: ModeId) => {
    activeMode = id;
    const p = PRESETS[id];
    fitBoxToPresetCard(id);
    strokes = [];
    drawStrokes();
    setTool(p.tool);

    modeBtns.forEach((b) => {
      const on = b.dataset.mode === id;
      b.classList.toggle('seg-active', on);
      b.classList.toggle('text-muted', !on);
      b.classList.toggle('hover:text-ink', !on);
    });

    if (outBadge) outBadge.textContent = p.badge;
    if (outTime) outTime.textContent = p.timing;
    if (outTitle) outTitle.textContent = p.title;
    if (outBody) outBody.textContent = p.body;
    currentText = p.body;

    pinEl?.classList.toggle('hidden', id !== 'pin');
    sweepEl?.classList.toggle('hidden', id !== 'ocr');
  };

  modeBtns.forEach((b) => b.addEventListener('click', () => setMode((b.dataset.mode ?? 'annotate') as ModeId)));
  toolBtns.forEach((b) => b.addEventListener('click', () => setTool((b.dataset.tool ?? 'snip') as ToolId)));

  swatches.forEach((sw) => {
    sw.addEventListener('click', () => {
      color = sw.dataset.color ?? '#EF4444';
      swatches.forEach((s) => s.classList.remove('ring-2', 'ring-white'));
      sw.classList.add('ring-2', 'ring-white');
    });
  });

  undoBtn?.addEventListener('click', () => {
    strokes.pop();
    drawStrokes();
  });

  copyBtn?.addEventListener('click', () => void copyText(currentText, 'Output copied'));

  // Draggable Floating Pin inside stage
  if (pinEl) {
    let pinDrag = false;
    let ox = 0;
    let oy = 0;
    pinEl.addEventListener('pointerdown', (e) => {
      if ((e.target as HTMLElement).closest('.hw-slider')) return;
      pinDrag = true;
      const r = pinEl.getBoundingClientRect();
      ox = e.clientX - r.left;
      oy = e.clientY - r.top;
      pinEl.setPointerCapture(e.pointerId);
      e.stopPropagation();
    });
    pinEl.addEventListener('pointermove', (e) => {
      if (!pinDrag) return;
      const sr = stage.getBoundingClientRect();
      const x = Math.max(8, Math.min(sr.width - pinEl.offsetWidth - 8, e.clientX - sr.left - ox));
      const y = Math.max(8, Math.min(sr.height - pinEl.offsetHeight - 8, e.clientY - sr.top - oy));
      pinEl.style.left = `${x}px`;
      pinEl.style.top = `${y}px`;
      pinEl.style.right = 'auto';
      pinEl.style.bottom = 'auto';
    });
    pinEl.addEventListener('pointerup', () => {
      pinDrag = false;
    });
  }

  if (pinSliderRoot && pinEl && pinVal) {
    mountHwSlider({
      root: pinSliderRoot,
      min: 25,
      max: 100,
      value: 90,
      unit: '%',
      onChange: (v) => {
        pinEl.style.opacity = `${v / 100}`;
        pinVal.textContent = `${v}%`;
      },
    });
  }

  // Stage pointer snip / draw
  let dragging = false;
  let sx = 0;
  let sy = 0;

  stage.addEventListener('pointerdown', (e) => {
    if ((e.target as HTMLElement).closest('button, input, #sb-pin')) return;
    const r = stage.getBoundingClientRect();
    sx = e.clientX - r.left;
    sy = e.clientY - r.top;
    dragging = true;
    stage.classList.add('is-dragging');
    stage.setPointerCapture(e.pointerId);
  });

  stage.addEventListener('pointermove', (e) => {
    const r = stage.getBoundingClientRect();
    const x = Math.max(0, Math.min(r.width, e.clientX - r.left));
    const y = Math.max(0, Math.min(r.height, e.clientY - r.top));

    if (guideH) guideH.style.transform = `translate3d(0, ${y.toFixed(1)}px, 0)`;
    if (guideV) guideV.style.transform = `translate3d(${x.toFixed(1)}px, 0, 0)`;
    if (loupe) {
      loupe.style.opacity = '1';
      loupe.style.transform = `translate3d(${Math.min(r.width - 125, x + 12).toFixed(0)}px, ${Math.max(8, y - 28).toFixed(0)}px, 0)`;
      loupe.textContent = `${Math.round(x)}, ${Math.round(y)}`;
    }

    if (!dragging) return;
    if (tool !== 'snip') {
      drawStrokes({ tool, x1: sx, y1: sy, x2: x, y2: y, color });
    } else {
      const x0 = Math.min(sx, x);
      const y0 = Math.min(sy, y);
      box = {
        x: (x0 / r.width) * 100,
        y: (y0 / r.height) * 100,
        w: (Math.max(24, Math.abs(x - sx)) / r.width) * 100,
        h: (Math.max(24, Math.abs(y - sy)) / r.height) * 100,
      };
      renderBox();
    }
  });

  stage.addEventListener('pointerup', (e) => {
    if (!dragging) return;
    dragging = false;
    stage.classList.remove('is-dragging');
    const r = stage.getBoundingClientRect();
    const x = Math.max(0, Math.min(r.width, e.clientX - r.left));
    const y = Math.max(0, Math.min(r.height, e.clientY - r.top));

    if (tool !== 'snip' && Math.hypot(x - sx, y - sy) > 5) {
      strokes.push({ tool, x1: sx, y1: sy, x2: x, y2: y, color });
      drawStrokes();
    } else if (tool === 'snip') {
      if (outTitle) outTitle.textContent = `Selection (${Math.round((box.w / 100) * r.width)}×${Math.round((box.h / 100) * r.height)} px)`;
      if (outTime) outTime.textContent = 'Ready to copy or pin';
    }
  });

  stage.addEventListener('pointerleave', () => {
    if (loupe) loupe.style.opacity = '0';
  });

  resize();
  window.addEventListener('resize', () => {
    resize();
    fitBoxToPresetCard(activeMode);
  });
  setMode('annotate');
}
