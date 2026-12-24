/** The closing selection draws itself when it scrolls into view, and shows its real size. */
export function initLastSnip(): void {
  const frame = document.getElementById('last-snip');
  const size = frame?.querySelector('.sel-size');
  if (!frame || !size) return;
  new ResizeObserver(() => (size.textContent = `${frame.offsetWidth} × ${frame.offsetHeight}`)).observe(frame);
  if (matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  frame.classList.add('is-waiting');
  const seen = new IntersectionObserver(
    ([e]) => {
      if (!e.isIntersecting) return;
      seen.disconnect();
      frame.classList.remove('is-waiting');
    },
    { threshold: 0.35 },
  );
  // Watch the parent: the frame itself is collapsed while it waits.
  seen.observe(frame.parentElement ?? frame);
}
