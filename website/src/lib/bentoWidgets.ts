import { mountHwSlider } from './hwSlider';

export function initBentoWidgets(): void {
  initFloatingPinWidget();
}

/** Draggable floating pin over a fake editor, with opacity and zoom sliders. */
function initFloatingPinWidget(): void {
  const arena = document.getElementById('pin-demo-arena');
  const card = document.getElementById('pin-demo-card');
  const opacityRoot = document.getElementById('pin-demo-opacity');
  const opacityLabel = document.getElementById('pin-demo-opacity-val');
  const zoomRoot = document.getElementById('pin-demo-zoom');
  const zoomLabel = document.getElementById('pin-demo-zoom-val');
  if (!arena || !card) return;

  let dragging = false;
  let ox = 0;
  let oy = 0;

  card.addEventListener('pointerdown', (e) => {
    dragging = true;
    const r = card.getBoundingClientRect();
    ox = e.clientX - r.left;
    oy = e.clientY - r.top;
    card.setPointerCapture(e.pointerId);
  });

  card.addEventListener('pointermove', (e) => {
    if (!dragging) return;
    const ar = arena.getBoundingClientRect();
    const cr = card.getBoundingClientRect();
    const x = Math.max(8, Math.min(ar.width - cr.width - 8, e.clientX - ar.left - ox));
    const y = Math.max(8, Math.min(ar.height - cr.height - 8, e.clientY - ar.top - oy));
    card.style.left = `${x}px`;
    card.style.top = `${y}px`;
  });

  card.addEventListener('pointerup', () => {
    dragging = false;
  });

  if (opacityRoot) {
    mountHwSlider({
      root: opacityRoot,
      min: 25,
      max: 100,
      value: 92,
      unit: '%',
      onChange: (v) => {
        card.style.opacity = `${v / 100}`;
        if (opacityLabel) opacityLabel.textContent = `${v}%`;
      },
    });
  }

  if (zoomRoot) {
    mountHwSlider({
      root: zoomRoot,
      min: 75,
      max: 125,
      value: 100,
      unit: '%',
      onChange: (z) => {
        card.style.transform = `scale(${z / 100})`;
        if (zoomLabel) zoomLabel.textContent = `${z}%`;
      },
    });
  }
}
