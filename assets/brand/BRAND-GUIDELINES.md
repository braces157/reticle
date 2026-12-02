# Reticle — Logo Guidelines

A compact usage reference for the **Reticle** identity (`Snipped Aperture`).

## 1. The Logo
- **Idea:** A precision screen frame with a circular optical aperture whose top-right quadrant is cleanly snipped free and floated outward along 45° — capturing Reticle's core workflow of framing, snipping, and pinning.
- **Versions:**
  - `assets/brand/masters/reticle-symbol-color.svg` (light surfaces) · `reticle-symbol-dark.svg` (dark surfaces, irradiation-thinned by 5%)
  - `assets/brand/masters/reticle-horizontal-color.svg` · `reticle-horizontal-dark.svg` (primary lockup)
  - `assets/brand/masters/reticle-stacked-color.svg` · `reticle-stacked-dark.svg` (vertical lockup)
  - `assets/brand/masters/reticle-wordmark-black.svg` · `reticle-wordmark-white.svg` (wordmark only)
  - `assets/brand/masters/reticle-symbol-small-dark.svg` · `reticle-symbol-small-light.svg` (16–32 px optical cut with widened 26u gap)
  - `assets/brand/masters/reticle-app-icon.svg` (Obsidian tile app icon; also synced to `assets/logo.svg`, `assets/logo.png`, and `website/public/favicon.svg`)
  - `assets/brand/variants/` (one-colour black/white/vermilion SVGs, PNGs, `favicon.ico`, Apple/Android web icons, `site.webmanifest`)

## 2. Clear Space
Keep a clear zone of **`1 × u`** around all sides of the mark, where **`u`** is the width of the horizontal/vertical snip gap (20 units on the 256×256 canvas — roughly 1/10 of the symbol's visual width). For app icons, keep the symbol optically sized at **65%** of the rounded-square tile.

## 3. Minimum Size
| Version | Screen | Print |
|---|---|---|
| Horizontal lockup | 112 px wide | 28 mm wide |
| Stacked lockup | 64 px wide | 18 mm wide |
| Symbol only | 16 px (use `-small` / `-favicon` cut below 32 px) | 6 mm |

## 4. Colour Palette
| Name | HEX | RGB | CMYK (approx.) | Pantone (approx.) | Role |
|---|---|---|---|---|---|
| **Obsidian** | `#060607` | `6, 6, 7` | `75, 68, 66, 88` | Black 6 C | Dark canvas & app-icon tile |
| **Graphite Ink** | `#111113` | `17, 17, 19` | `72, 66, 64, 82` | Black 7 C | Light-mode base frame & wordmark |
| **Optical Ink** | `#F5F5F7` | `245, 245, 247` | `2, 2, 1, 0` | Cool Gray 1 C | Dark-mode base frame & wordmark |
| **Leica Vermilion** | `#FF4D2E` | `255, 77, 46` | `0, 82, 86, 0` | 172 C | Single optical accent — lifted top-right quadrant only |

*Pantone and CMYK equivalents are approximations; proof against a physical swatch book before print production.*

**Approved logo / background pairs:**
- Full colour light (`#111113` + `#FF4D2E`) on white / light neutral surfaces (`#FFFFFF`–`#F2F0E8`)
- Full colour dark (`#F5F5F7` + `#FF4D2E`, irradiation-thinned) on Obsidian (`#060607`–`#121215`)
- One-colour white (`#FFFFFF`, irradiation-thinned) on `#060607`, `#FF4D2E`, or calm dark photography
- One-colour black (`#000000`) on light surfaces, monochrome print, laser etching, or terminal/CLI docs

## 5. Typography
- **Wordmark:** Custom geometric grotesque paths constructed from pure lines and circular arcs — never recreate the lockup by typing `RETICLE` in a stock font.
- **UI & Marketing:** `Inter` / `Geist` (display & UI, `-0.035em` display tracking) · `JetBrains Mono` / `Geist Mono` (technical & telemetry, `tabular-nums`). Both are open-source (SIL Open Font License).

## 6. Don'ts
- Don't stretch, skew, or rotate the symbol (the snipped quadrant always lifts toward the **top-right**).
- Don't recolour the base frame to vermilion or swap the vermilion accent to another quadrant.
- Don't add drop shadows, outer glows, bevels, or gradients to the mark.
- Don't alter the spacing or scale between the symbol and wordmark inside lockups.
- Don't place the light-mode mark on dark backgrounds without switching to the `-dark` / `-white` irradiation-thinned file.

## 7. Handover & Production Notes
- All SVG masters use clean flat vector paths with zero `<text>`, zero filters, zero masks, and zero embedded rasters (`svg_audit.py`: 99–100/100).
- The `RETICLE` wordmark `R` uses `fill-rule="evenodd"`; all other contours are single simple closed paths.
- Formal trademark clearance and reverse-image checks are recommended before public release.
