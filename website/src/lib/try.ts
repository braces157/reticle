type DemoWindow = Window & { showReticle?: (view: string) => void };

/** Left edge to show first, as a share of the demo's width. */
const FOCUS: Record<string, number> = { text: 0.45, ask: 0.45, explain: 0.45, translate: 0.18, pin: 0.2 };

/** The full interactive demo, in a dialog. Returns a function that opens it on a given view. */
export function initTry(): (view: string) => void {
  const box = document.querySelector<HTMLDialogElement>('#try');
  const frame = document.querySelector<HTMLIFrameElement>('#try-frame');
  if (!box || !frame) return () => {};
  let wanted = 'capture';
  const show = () => {
    (frame.contentWindow as DemoWindow | null)?.showReticle?.(wanted);
    // On phones the desktop is wider than the screen, so start where the action is.
    const pane = frame.parentElement;
    if (pane) {
      pane.scrollLeft = frame.clientWidth * (FOCUS[wanted] ?? 0.05);
      pane.scrollTop = 0;
    }
  };

  document.getElementById('try-close')?.addEventListener('click', () => box.close());
  // A click on the backdrop lands on the dialog itself.
  box.addEventListener('click', (e) => e.target === box && box.close());
  frame.addEventListener('load', show);

  return (view) => {
    wanted = view;
    box.showModal();
    if (frame.getAttribute('src')) show();
    else frame.src = './app/demo.html';
  };
}
