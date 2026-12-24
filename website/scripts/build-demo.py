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
swap("render();\n</script>", """window.showReticle = view => {
  if (view !== 'pin') return go(view);
  go('capture'); act('pin');
};
render();
</script>""")

html = re.sub(r"(?m)^[ \t]+$", "", html)
(site / "public" / "app" / "demo.html").write_text(html, encoding="utf-8", newline="\n")
print(f"public/app/demo.html, {len(html) // 1024} KB")
