# Reticle Website Design System (`DESIGN.md`)

Direction: **stop a moving train and read it.** The hero is a night train that Reticle freezes so everything on it can be selected. Then one scroll scene shows the app in five everyday uses, and the page ends on one last snip. The train appears only in the hero.

Keep copy short: one line where one line will do.

## 1. Color (`src/styles/main.css` `:root`)
| Token | Value | Use |
| --- | --- | --- |
| `--night` | `#060B10` | Hero |
| `--dim` | `rgb(2 7 12 / .52)` | The freeze: laid over everything outside the selection |
| `--vermilion` | `#FF4D2E` | Accent only: selection, logo corner, current step, recording. Never a full background |
| `--obsidian` / `--well` / `--hairline` | `#1A1A1D` / `#111113` / white 8% | App surfaces, from the app redesign |
| `--ink` / `--soft` | `#111113` / `#5A5A61` | Text on light sections |

## 2. Type
Geist Variable for the page and Geist Mono Variable for code and recognizer output, both self-hosted through Fontsource. Replicas of app UI use Segoe UI, as the app does.

## 3. Behavior
- `src/lib/station.ts`: the WebGL2 hero scene. Motion blur, rain, and wet reflections follow the train's speed, so stopping it stops time. Draws a still frame when WebGL2 is missing.
- Art: `public/scene/station.webp` (empty platform) and `train.webp` (one car, blank signs) are AI-generated. Sign lettering is drawn in code so it stays sharp and selectable. `PLATE_EDGE`, `LED`, and `NOTE` in `station.ts` are measured from these files; remeasure them if the art changes.
- `src/lib/freeze.ts`: freeze and release (button, click, or Alt+O), then draw, move, resize, and nudge the selection. Translations are written by hand in `CARS`.
- `src/lib/pins.ts`: floats a snapshot of the selection (drag, scroll to zoom, Shift + scroll to fade, double-click or Esc to close).
- `src/lib/scene.ts`: the scroll scene. One desktop, one selection, five uses. Scrolling moves a camera over windows placed in world units (`.w` in `main.css`); `STEPS` holds what each step frames and where it sits on wide and phone screens. App UI stays at screen size. Scrolling is never blocked, and it runs backwards too.
- Scene art (`wallpaper`, `cooking`, `game` in `public/scene/`) is AI-generated with no text. All text on it is real HTML.
- `public/app/demo.html`: the app redesign (`outputs/Reticle-Design-Preview.html`) without its preview chrome. `src/lib/try.ts` opens it in a dialog. The site builds from the checked-in demo. To regenerate it from a local copy of the design, run `python scripts/build-demo.py path/to/Reticle-Design-Preview.html` from the website directory.
- `src/lib/last-snip.ts`: the closing selection draws itself on scroll and shows its real size.
- `prefers-reduced-motion` starts frozen. The visitor can still release the train.

## 4. Content rules
- Only describe what is in the released build. Label anything newer. The line under "Try it yourself" says it shows the next version: remove it when the redesign ships.
- The privacy table must match `src/prefetch.rs` and `src/providers/`. Recheck it when either changes.
