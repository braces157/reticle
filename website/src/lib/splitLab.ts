import { copyText, prefersReducedMotion } from './utils';

interface SplitItem {
  title: string;
  badge: string;
  leftMeta: string;
  rightMeta: string;
  leftHtml: string;
  rightCode: string;
}

type SplitKey = 'markdown' | 'join' | 'json' | 'code';

const SPLIT_DATA: Record<SplitKey, SplitItem> = {
  markdown: {
    title: 'Markdown',
    badge: 'Markdown table',
    leftMeta: 'Table in a screenshot',
    rightMeta: 'Pastes cleanly into docs, GitHub, and Notion',
    leftHtml: `
      <div class="w-full font-sans text-[#141418]">
        <div class="text-sm font-semibold mb-3">Quarterly latency</div>
        <table class="w-full text-left text-sm border-collapse">
          <thead>
            <tr class="border-b-2 border-black/20 font-semibold">
              <th class="py-2 pr-4">Region</th>
              <th class="py-2 pr-4 text-right">P50</th>
              <th class="py-2 text-right">P99</th>
            </tr>
          </thead>
          <tbody class="divide-y divide-black/10 tabular">
            <tr><td class="py-2 pr-4">US-West-2</td><td class="py-2 pr-4 text-right">12.4 ms</td><td class="py-2 text-right">21.8 ms</td></tr>
            <tr><td class="py-2 pr-4">EU-Central</td><td class="py-2 pr-4 text-right">14.1 ms</td><td class="py-2 text-right">24.3 ms</td></tr>
            <tr><td class="py-2 pr-4">AP-Northeast</td><td class="py-2 pr-4 text-right">13.0 ms</td><td class="py-2 text-right">22.1 ms</td></tr>
          </tbody>
        </table>
      </div>`,
    rightCode: `| Region       |     P50 |     P99 |
| ------------ | ------: | ------: |
| US-West-2    | 12.4 ms | 21.8 ms |
| EU-Central   | 14.1 ms | 24.3 ms |
| AP-Northeast | 13.0 ms | 22.1 ms |`,
  },
  join: {
    title: 'One line',
    badge: 'Joined into one line',
    leftMeta: 'Command wrapped across lines',
    rightMeta: 'Ready for your terminal or chat',
    leftHtml: `
      <div class="w-full font-mono text-[13px] leading-relaxed text-[#141418] bg-black/[0.04] border border-black/10 rounded-lg p-4">
        <div>cargo build --release \\</div>
        <div>&nbsp;&nbsp;--target x86_64-pc-windows-msvc \\</div>
        <div>&nbsp;&nbsp;--features offline-ocr</div>
      </div>`,
    rightCode: `cargo build --release --target x86_64-pc-windows-msvc --features offline-ocr`,
  },
  json: {
    title: 'JSON',
    badge: 'Structured JSON',
    leftMeta: 'Scanned receipt',
    rightMeta: 'Keys and numbers detected automatically',
    leftHtml: `
      <div class="w-full max-w-xs font-mono text-[13px] leading-relaxed text-[#141418] bg-white border border-black/10 rounded-lg p-4 shadow-sm">
        <div class="flex justify-between"><span>Invoice</span><span>INV-8841</span></div>
        <div class="flex justify-between"><span>Item</span><span>Aspheric Prism</span></div>
        <div class="flex justify-between"><span>Qty</span><span>12</span></div>
        <div class="flex justify-between font-bold border-t border-black/15 mt-2 pt-2"><span>Total USD</span><span>1740.00</span></div>
      </div>`,
    rightCode: `{
  "invoice": "INV-8841",
  "item": "Aspheric Prism",
  "qty": 12,
  "total_usd": 1740.0
}`,
  },
  code: {
    title: 'Code',
    badge: 'TypeScript',
    leftMeta: 'Frame from a paused video',
    rightMeta: 'Indentation kept, recognized offline',
    leftHtml: `
      <div class="w-full font-mono text-[13px] leading-relaxed text-[#E8E8EA] bg-[#1E1F24] rounded-lg p-4">
        <div><span class="text-[#C792EA]">export async function</span> copyOcr(</div>
        <div>&nbsp;&nbsp;rgba: Uint8Array, scale = 2</div>
        <div>): Promise&lt;string&gt; {</div>
        <div>&nbsp;&nbsp;<span class="text-[#C792EA]">return await</span> runLocalOcr(rgba, scale);</div>
        <div>}</div>
      </div>`,
    rightCode: `export async function copyOcr(
  rgba: Uint8Array,
  scale = 2,
): Promise<string> {
  return await runLocalOcr(rgba, scale);
}`,
  },
};

/** Screenshot -> clipboard comparison: format tabs, a quick scan sweep, and copy. */
export function initSplitLab(): void {
  const modeBtns = Array.from(document.querySelectorAll<HTMLButtonElement>('.split-mode-btn'));
  const leftVisual = document.getElementById('split-left-visual');
  const rightCode = document.getElementById('split-right-code');
  const leftMeta = document.getElementById('split-left-meta');
  const rightMeta = document.getElementById('split-right-meta');
  const rightBadge = document.getElementById('split-right-badge');
  const sweep = document.getElementById('split-sweep');
  if (!leftVisual || !rightCode) return;

  const reduced = prefersReducedMotion();
  let activeKey: SplitKey = 'markdown';

  const render = (key: SplitKey, animate: boolean) => {
    activeKey = key;
    const item = SPLIT_DATA[key];
    leftVisual.innerHTML = item.leftHtml;
    rightCode.textContent = item.rightCode;
    if (leftMeta) leftMeta.textContent = item.leftMeta;
    if (rightMeta) rightMeta.textContent = item.rightMeta;
    if (rightBadge) rightBadge.textContent = item.badge;

    modeBtns.forEach((b) => {
      const on = b.dataset.split === key;
      b.classList.toggle('seg-active', on);
      b.classList.toggle('text-muted', !on);
      b.classList.toggle('hover:text-ink', !on);
      b.setAttribute('aria-selected', String(on));
    });

    if (animate && !reduced) {
      rightCode.classList.remove('is-typing');
      sweep?.classList.remove('is-running');
      void rightCode.offsetWidth;
      rightCode.classList.add('is-typing');
      sweep?.classList.add('is-running');
    }
  };

  modeBtns.forEach((btn) =>
    btn.addEventListener('click', () => {
      const key = btn.dataset.split as SplitKey | undefined;
      if (key && key in SPLIT_DATA) render(key, true);
    }),
  );

  document.getElementById('split-copy-btn')?.addEventListener('click', () => {
    void copyText(SPLIT_DATA[activeKey].rightCode, 'Copied formatted text');
  });

  render('markdown', false);
}
