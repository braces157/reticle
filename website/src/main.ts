import {
  ArrowRight,
  Check,
  Copy,
  createIcons,
  Download,
  Menu,
  Terminal,
  Undo2,
  X,
} from 'lucide';
import { initBentoWidgets } from './lib/bentoWidgets';
import { initOcrLoupe } from './lib/dotMatrix';
import { initHeroBgFx } from './lib/heroBgFx';
import { initHeroScan } from './lib/heroScan';
import { initModalsAndLiveSnip } from './lib/modals';
import { initSandbox } from './lib/sandbox';
import { initSplitLab } from './lib/splitLab';
import { initScrollReveals } from './lib/utils';

createIcons({
  icons: {
    ArrowRight,
    Check,
    Copy,
    Download,
    Menu,
    Terminal,
    Undo2,
    X,
  },
});

function initHeader(): void {
  const header = document.getElementById('site-header');
  const progress = document.getElementById('scroll-progress');
  if (!header) return;
  let raf = 0;
  const update = () => {
    raf = 0;
    header.classList.toggle('is-scrolled', window.scrollY > 8);
    if (progress) {
      const max = Math.max(1, document.documentElement.scrollHeight - window.innerHeight);
      const pct = Math.min(1, Math.max(0, window.scrollY / max));
      progress.style.transform = `scaleX(${pct.toFixed(4)})`;
    }
  };
  update();
  window.addEventListener(
    'scroll',
    () => {
      if (!raf) raf = requestAnimationFrame(update);
    },
    { passive: true },
  );
}

initHeader();
initHeroBgFx();
initHeroScan();
initSandbox();
initSplitLab();
initOcrLoupe();
initBentoWidgets();
initModalsAndLiveSnip();
initScrollReveals();
