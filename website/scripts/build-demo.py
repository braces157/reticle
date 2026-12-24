"""Rebuild public/app/demo.html from the app design preview.

Usage: python scripts/build-demo.py [path/to/Reticle-Design-Preview.html]

Keeps the preview's UI and behavior, and drops the parts around it: tabs, captions, the popup gallery, and the old screenshots.
"""
import re
import sys
from pathlib import Path

site = Path(__file__).resolve().parent.parent
source = Path(sys.argv[1]) if len(sys.argv) > 1 else site.parent / "outputs" / "Reticle-Design-Preview.html"
html = source.read_text(encoding="utf-8")


def swap(old: str, new: str) -> None:
    global html
    if old not in html:
        sys.exit(f"The preview changed. Update this script, could not find: {old[:90]}")
    html = html.replace(old, new, 1)


html = re.sub(r'<img hidden id="old\d+"[^>]*>\n', "", html)
swap("<title>Reticle · Redesign preview</title>", '<title>Reticle demo</title>\n<meta name="robots" content="noindex">')
swap("</style>", """
/* Website embed: only the desktop, filling the frame */
html, body { height: 100%; overflow: hidden; background: #14161c; }
body { padding: 0; }
.page { max-width: none; }
.top, .below, #popupNav, #gallery { display: none !important; }
#frame { box-shadow: none; }
</style>""")
swap("['popups','Popups'], ", "")
swap("view: 'popups', grip", "view: 'capture', grip")
# Notifications play, then hand back to the capture view.
swap("timer.onfinish=()=>{if(runningTimer!==timer)return;gs.expired=true;render()};", "timer.onfinish=()=>{if(runningTimer===timer)go('capture')};")
start = html.index("function overview(")
html = html[:start] + "function overview(){gs.item='';go('capture')}\n" + html[html.index("function popupChrome()"):]
swap("if(!isToast(gs.item))return overview();\n    gs.expired=true;return render()", "return overview();")
swap("return openPopup({save:'saved',copy:'copied',pin:'pinned'}[a]);", "return openPopup({save:'saved',copy:'copied',pin:'pinned'}[a],a!=='pin');")
swap("case 'stop': gs.seconds=state.elapsed; state.rec = 'saved'; break;", "case 'stop': gs.seconds=state.elapsed; state.rec='setup'; return openPopup(state.autoCopy?'movie':'file',true);")
swap("state.rec='setup';return openPopup('discarded');", "state.rec='setup';return openPopup('discarded',true);")
swap("if(e.key==='ArrowRight'||e.key==='ArrowLeft')return act(e.key==='ArrowRight'?'nextPopup':'previousPopup');", "return;")
html = html.replace("Preview only. No file was opened.", "Not available in this demo")
# File and image actions in the sample desktop do not touch the visitor's clipboard.
swap("copied:['Copied to clipboard'", "copied:['Image copy simulated'")
swap("movie:['Recording copied'", "movie:['Video copy simulated'")
swap("saved:['Screenshot saved'", "saved:['Image save simulated'")
swap("file:['Recording saved'", "file:['Video save simulated'")
swap("return openPopup(a.slice(8));", "return openPopup(a.slice(8), a !== 'preview-pinned');")
swap("if(a==='videoCopy')return openPopup('movie');", "if(a==='videoCopy')return openPopup('movie',true);")
swap("navigator.clipboard.writeText(text).then", "Promise.resolve().then(() => navigator.clipboard.writeText(text)).then")

# Account for DOM replacements when controls change the panel.
start = html.index("function render() {")
end = html.index("function draw() {", start)
html = html[:start] + """let draft = '';
ui.addEventListener('input', event => {
  if (event.target.matches('.composer input')) draft = event.target.value;
});
function render() {
  const active = document.activeElement;
  const inside = ui.contains(active);
  const action = active?.dataset?.a;
  const composing = active?.matches('.composer input');
  const selection = composing && [active.selectionStart, active.selectionEnd];
  draw();
  const box = ui.querySelector('.composer input');
  if (box) box.value = draft;
  if (!inside) return;
  if (state.view === 'popups' && gs.item !== 'pinned') {
    // Keep the tab sequence inside the demo without pausing the notification.
    ui.tabIndex = -1;
    ui.focus({preventScroll: true});
    return;
  }
  const same = action && [...ui.querySelectorAll('[data-a]')].find(el => el.dataset.a === action && !el.disabled);
  const next = same || box || ui.querySelector('button:not(:disabled)');
  next?.focus({preventScroll: true});
  if (selection && box) box.setSelectionRange(...selection);
}
""" + html[end:]
swap("if (state.view !== view) state.thread = [];", "if (state.view !== view) { state.thread = []; draft = ''; }")
swap("state.thread.push(turn);", "state.thread.push(turn);\n  draft = '';")
start = html.index("    if (state.thread.includes(turn)) { const typed = ")
html = html[:start] + "    if (state.thread.includes(turn)) render();" + html[html.index("\n", start):]
swap("render();\n</script>", """window.showReticle = view => {
  if (view !== 'pin') return go(view);
  go('capture'); act('pin');
};
render();
</script>""")

html = re.sub(r"(?m)^[ \t]+$", "", html)
(site / "public" / "app" / "demo.html").write_text(html, encoding="utf-8", newline="\n")
print(f"public/app/demo.html, {len(html) // 1024} KB")
