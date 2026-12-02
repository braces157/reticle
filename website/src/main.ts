import './styles/main.css';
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
  if (!header) return;
  const update = () => header.classList.toggle('is-scrolled', window.scrollY > 8);
  update();
  window.addEventListener('scroll', update, { passive: true });
}

function initHeroBackground(): void {
  const img = document.getElementById('hero-bg-img');
  const hero = document.getElementById('top');
  if (!img || !hero || window.matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  if (!window.matchMedia('(pointer: fine)').matches) return;
  let raf = 0;
  hero.addEventListener('pointermove', (e) => {
    if (raf) return;
    raf = requestAnimationFrame(() => {
      raf = 0;
      const nx = e.clientX / window.innerWidth - 0.5;
      const ny = e.clientY / window.innerHeight - 0.5;
      img.style.setProperty('--px', `${(-nx * 18).toFixed(1)}px`);
      img.style.setProperty('--py', `${(-ny * 12).toFixed(1)}px`);
    });
  });
  hero.addEventListener('pointerleave', () => {
    img.style.setProperty('--px', '0px');
    img.style.setProperty('--py', '0px');
  });
}

initHeader();
initHeroBackground();
initHeroScan();
initSandbox();
initSplitLab();
initOcrLoupe();
initBentoWidgets();
initModalsAndLiveSnip();
initScrollReveals();
