# Reticle Website Design System (`DESIGN.md`)

Direction: **light drafting-paper page, dark product screens.** The page reads like a clean spec sheet; every live demo sits inside a dark "screen" window so it looks like the real Reticle overlay.

## 1. Tokens (`src/styles/main.css` `@theme`)
| Token | Page (light) | Inside `.screen` (dark) |
| --- | --- | --- |
| `canvas` | `#F1F2F4` | `#0A0B0D` |
| `surface` | `#FFFFFF` | `#121317` |
| `surface-2` | `#E5E7EB` | `#1A1B20` |
| `line` / `line-strong` | ink at 10% / 20% | white at 8% / 18% |
| `ink` | `#0C0D10` | `#F4F4F6` |
| `muted` | `#555A66` (AA on canvas) | `#A2A4AE` |
| `accent` | `#FF4D2E` (graphics, large type) | same |
| `accent-ink` | `#C8341A` (small accent text) | `#FF6A4D` |

Add `class="screen"` to any element to flip every utility inside it (`text-ink`, `bg-surface`, `btn-primary`, `seg-active`, `keycap`...) to the dark palette. No separate dark classes needed.

Annotation palette (matches `src/snip/annotate.rs`): `#EF4444`, `#F59E0B`, `#22C55E`, `#38BDF8`, `#FAFAFA`.

## 2. Typography
- Geist (UI and display) + Geist Mono (code samples only).
- Hero `.display` and section `.h2` use tight tracking (-0.04 to -0.05em). Body copy uses `.prose-body` (17px, max 60ch). Small text 13–15px. Nothing under 13px.

## 3. Page structure
Hero (headline + live sandbox) → Copy text (screenshot vs clipboard) → Pins → Offline OCR → Shortcuts → Footprint (dark band) → Pricing → Closing CTA.

## 4. Motion
- Native scroll only. Canvases pause offscreen via `IntersectionObserver`.
- Transitions 140–520ms on `cubic-bezier(0.22, 1, 0.36, 1)`, explicit properties only.
- Everything honors `prefers-reduced-motion: reduce`.
