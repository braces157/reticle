<div align="center">
  <img src="assets/logo.png" alt="Reticle Logo" width="128" height="128" />
  <h1>Reticle</h1>
  <p><strong>Screenshots, screen recording, offline OCR, and AI tools for Windows.</strong></p>

  <p>
    <a href="https://github.com/braces157/reticle/releases/latest">
      <img src="https://img.shields.io/github/v/release/braces157/reticle?style=flat&color=ff4d2e&label=release" alt="Latest Release" />
    </a>
    <a href="https://github.com/braces157/reticle/actions/workflows/ci.yml">
      <img src="https://github.com/braces157/reticle/actions/workflows/ci.yml/badge.svg" alt="CI" />
    </a>
    <img src="https://img.shields.io/badge/platform-Windows%2010%2F11-0a0a0a?style=flat" alt="Windows 10/11" />
    <img src="https://img.shields.io/badge/rust-2024-0a0a0a?style=flat" alt="Rust 2024" />
    <a href="LICENSE">
      <img src="https://img.shields.io/badge/license-MIT-0a0a0a?style=flat" alt="MIT License" />
    </a>
  </p>

  <p>
    <a href="https://braces157.github.io/reticle/"><strong>Try the interactive demo</strong></a> ·
    <a href="https://github.com/braces157/reticle/releases/latest"><strong>Download Reticle for Windows (.exe)</strong></a>
  </p>

  <br />
  <img src="assets/screenshots/snip-overlay.png" alt="Reticle capture overlay with the annotation tools on the left and actions below the selected code" width="880" />
</div>

---

Reticle runs in the Windows system tray. Press **Alt+O** to freeze the desktop and select an area. Press **Enter** to copy it, or use the toolbar below the selection to save, pin, capture a scrolling page, extract text, translate, ask a question, or explain code.

**New in [v0.3.1](https://github.com/braces157/reticle/releases/tag/v0.3.1)** — Reticle now uses the display’s SDR white level and tone maps HDR highlights in screenshots and recordings. This update also fixes shortcut editing, keeps Settings controls accessible on smaller screens, and lets you retry failed Explain follow-ups without losing the conversation.

To upgrade, quit Reticle from the tray, replace `reticle.exe`, and launch the new copy. Your settings stay in your Windows profile. To check the download, run `Get-FileHash .\reticle.exe -Algorithm SHA256` in PowerShell and compare it with `SHA256SUMS.txt` on the release page.

## Capture and record

- **Capture** — Press `Tab` before selecting to cycle through Area, Window, Full Screen, and All Displays. Drag the handles to adjust a selection. Use the tools beside it to draw, highlight, pixelate, or add text.
- **Record** — Press `Alt+Shift+R`, choose an area, window, or display, then select **Start recording**. The sliders button opens quality, frame rate, cursor, and automatic copy options. Use the microphone and speaker buttons to control audio.
- **Pause or finish** — The floating controls show elapsed time. Choose **Stop** or press `Alt+Shift+R` again to save the MP4. Hover over the notification to open the video or reveal it in Explorer.

<p align="center">
  <img src="assets/screenshots/record-paused.png" alt="Paused recording with resume, system audio, microphone, stop and discard controls" width="352" />
</p>

By default, screenshots go to `%USERPROFILE%\Pictures\SnipTool` and recordings go to `%USERPROFILE%\Videos\Reticle`. Right-click the tray icon and choose **Open Screenshots** or **Open Recordings** to find them.

## Scrolling capture

Press **Alt+O**, select the part of a page or window that scrolls, then press `S` or choose **Scroll**. Reticle scrolls it for you, stitches the views into one tall image, and copies it when it reaches the end. To stop early and keep what you have, press `Esc` or choose **Stop**. **Cancel** discards it. Hover over the notification to save a PNG.

While it runs, the rest of the screen dims, the selection is outlined, and a panel beside it previews the image as it grows.

- **Scroll speed follows the selection.** A small area advances about a third of its height per step, so consecutive views still overlap enough to line up. A tall one advances up to 60%, so a full screen does not crawl. Reticle also measures how far each app really moves, then adjusts the next step. After an overshoot it takes smaller steps and does not retry the failed size straight away.
- **Your mouse stays free.** Reticle sends the scroll straight to the window under the selection, and pauses only while you move the pointer over it. An app that ignores this gets real wheel input instead; then the pointer has to stay on the selection, and the panel says so.
- **Select only what scrolls.** Sticky headers and footers appear once, the scrollbar is left out, and a small floating button (back to top, chat) appears once at the bottom. A fixed sidebar inside the selection repeats down the image, and a wallpaper behind the content repeats too. A video that fills the selection cuts the capture short.
- **It only scrolls up and down.** A reader that flips whole pages instead of scrolling cannot be stitched, and rows that are all exactly identical can come out with extra copies at the bottom.
- **Limits:** 30,000 px tall or 48 megapixels, whichever comes first. Windows does not let Reticle scroll apps that run as administrator, and a scrolling capture cannot carry annotations.

## Work with a selection

<table>
  <tr>
    <td width="50%" valign="top">
      <strong>Text</strong><br />
      <img src="assets/screenshots/ocr-popover.png" alt="Extracted code with line numbers, Join lines, Raw and Formatted controls" width="448" />
    </td>
    <td width="50%" valign="top">
      <strong>Translate</strong><br />
      <img src="assets/screenshots/translate-panel.png" alt="English translation above the French source and a language swap button" width="448" />
    </td>
  </tr>
</table>

- **Text** opens an editable result. Switch between **Raw** and **Formatted**, or use **Join lines** to remove line breaks. Windows OCR runs locally by default.
- **Translate** shows the translation above the original. Pick another target language to translate again. When both texts are available, the swap button exchanges them for viewing and copying without changing your preferred language.
- **Ask** uses the selected image as context. You can also open **Quick Ask** with `Alt+A` and attach a recent snip or clipboard content.
- **Explain** supports follow-up questions. Previous answers stay visible while the next one streams.
- **Pin** keeps a crop above other windows. Right-click the pin for copy, save, text extraction, translation, and code explanation actions.

## Settings

Right-click the tray icon, choose **Settings**, then select **Save** to apply changes.

| Page | What you can change |
| --- | --- |
| General | Start with Windows, Print Screen behavior, screenshot folder, and automatic copying of recordings |
| Shortcuts | Select a shortcut and press the new keys. Use `Esc` to cancel or `Backspace` to clear an optional shortcut. |
| AI and translation | Target language, provider, API key, model, and early translation requests |
| Advanced | Enable a configured SSH tunnel or open `config.json` |

**Ask and Explain** need an API key. Choose Gemini, OpenAI, or OpenRouter and enter your key. OpenRouter also needs a model ID such as `provider/model`. Changing providers clears the key field for the new provider. Saving replaces the previous provider configuration.

**Privacy** — Free translation uses an online service. With **Prepare answers early** enabled, Reticle can send recognized text for free translation as soon as a selection settles. Turn this off to wait until you choose Translate. Local OCR can still run in the background. When using your own AI provider, Reticle prepares the image locally and waits for you to choose an action before making an AI request.

## Keyboard Shortcuts

| Context | Shortcut | Action |
| :--- | :--- | :--- |
| Global | `Alt+O` (configurable) | Start normal interactive snip overlay |
| Global | `PrintScreen` (configurable, `quick_copy_hotkey`) | Quick copy a selection |
| Global | `Alt+A` | Open Quick Ask |
| Global | `Alt+Shift+R` | Open recording setup or stop an active recording |
| Snip Overlay (Idle) | `Tab` / `Shift+Tab` | Cycle capture mode (Area / Window / Full Screen / All Displays) |
| Snip Overlay (Idle) | `A` / `W` / `F` | Jump directly to Area / Window / Full Screen (`Enter` confirms) |
| Snip Overlay | `R` | Switch to recording setup |
| Recording setup | `Enter` / `R` | Start recording the selected target |
| Snip Overlay | `1`–`6` | Toggle Rect, Arrow, Pen, Highlighter, Mosaic, Text |
| Snip Overlay | `Arrow` / `Shift+Arrow` | Nudge selection `1px` / `10px` |
| Snip Overlay | `Enter` / `Ctrl+C` | Copy annotated image to clipboard |
| Snip Overlay | `Ctrl+S` | Save a PNG to the configured folder |
| Snip Overlay | `P` | Pin floating screenshot on top |
| Snip Overlay | `S` | Scrolling capture of the selection |
| Scrolling capture | `Esc` | Stop and keep what was captured |
| Snip Overlay | `O` | Extract text and open the editor |
| Snip Overlay | `T` / `E` | Translate / Explain code |
| Snip Overlay | `Q` | Ask about the selection |
| Quick Ask | `Enter` / `Shift+Enter` | Send / insert a new line |
| Quick Ask | `Esc` | Stop the current answer or close the panel |
| Snip Overlay | `Ctrl+Z` / `Ctrl+Y` | Undo / Redo annotation |
| Snip Overlay | `Esc` / Right-click | Exit tool, clear selection, or cancel |
| Pinned Window | `Ctrl+C` / `Ctrl+S` | Copy image / save PNG |
| Pinned Window | `O` / `T` | Extract text / translate |
| Pinned Window | `Scroll` / `Shift+Scroll` | Zoom (`25%–400%`) / Opacity (`20%–100%`) |
| Pinned Window | `0` / `Esc` / Double-click | Reset view / Close pin |

## Configuration file

Reticle uses `%APPDATA%\reticle\config.json`. If that file is missing, Reticle checks `%APPDATA%\snip-translate\config.json` for an existing installation. After editing the file, choose **Reload config** from the tray menu.

The following example keeps free translation and local OCR, with the default keyboard shortcuts and recording options.

```json
{
  "hotkey": "Alt+O",
  "quick_copy_hotkey": "PrintScreen",
  "quick_translate_hotkey": null,
  "quick_ask_hotkey": "Alt+A",
  "record_hotkey": "Alt+Shift+R",
  "record": {
    "quality": "share",
    "fps": 30,
    "system_audio": true,
    "mic": false,
    "countdown_secs": 0,
    "auto_copy": true,
    "capture_cursor": true,
    "save_dir": null
  },
  "override_print_screen": true,
  "save_dir": null,
  "target_language": "en",
  "mode": "free",
  "speculative_prefetch": true,
  "auto_start": false,
  "proxy": null,
  "ai_provider": {
    "provider": "openai",
    "api_key": "",
    "model": "gpt-4o-mini",
    "base_url": null
  }
}
```

- For AI-assisted OCR and image translation, set `"mode": "byok"` and configure a key. For a custom OpenAI-compatible endpoint, set `ai_provider.provider` to `"openai"` and provide its `base_url` and model.
- The **Native** recording quality is stored as `"quality": "full"`. Set `record.save_dir` to change the recording folder independently of the screenshot folder.
- To route requests through a proxy, set `proxy` to a URL such as `socks5h://127.0.0.1:1080`. For an SSH tunnel, configure `"ssh_tunnel": { "enabled": false, "host": "user@host", "port": 22, "identity_file": "~/.ssh/id_ed25519", "local_port": 1080 }` and enable it in **Advanced**.
- Keep `config.json` private. It contains your API key if you saved one.

## Real Image Test Suite

Reticle ships with checked-in PNG screenshot fixtures under [`tests/fixtures/`](tests/fixtures/) and runs real end-to-end OCR and annotation compositing tests against them on every `cargo test`:

| Fixture | What It Verifies |
| :--- | :--- |
| [`dark_ui_code_card.png`](tests/fixtures/dark_ui_code_card.png) | Dark-mode `#0A0A0A` interface, prose, and blue-on-dark monospace code pill OCR + annotation/mosaic PNG roundtrip |
| [`light_doc_checklist.png`](tests/fixtures/light_doc_checklist.png) | Light-mode multi-line document OCR completeness |
| [`dark_ui_cjk_card.png`](tests/fixtures/dark_ui_cjk_card.png) | Dark-mode multilingual CJK + Latin media card OCR (validates CJK glyphs when Windows CJK OCR pack is installed) |

<details>
<summary>Preview real PNG test fixtures</summary>

<p>
  <img src="tests/fixtures/dark_ui_code_card.png" alt="Dark UI Code Card Fixture" width="420" />
  <img src="tests/fixtures/light_doc_checklist.png" alt="Light Document Checklist Fixture" width="420" />
</p>
<p>
  <img src="tests/fixtures/dark_ui_cjk_card.png" alt="Dark UI CJK Card Fixture" width="360" />
</p>

</details>

## Building & Testing

Requires Rust (stable, 2024 edition) on Windows 10/11:

```powershell
# Run full unit & real PNG image test suite
cargo test

# Lint with strict warnings
cargo clippy --all-targets -- -D warnings

# Build optimized single-binary release executable
cargo build --release
# Output: target\release\reticle.exe
```

Build the [interactive website](https://braces157.github.io/reticle/) from [`website/`](website/). The app demo is checked in, so the build needs no local preview files.

```powershell
cd website
npm ci
npm run build
```

## Architecture

- [`src/capture/`](src/capture/) — Multi-monitor Win32 `BitBlt` virtual desktop capture, cropping, PNG export, and downscaled vision JPEG encoding
- [`src/snip/`](src/snip/) — DWM-cloaked full-screen overlay, floating HUD toolbar, annotation model, and CPU rasterizer
- [`src/pin/`](src/pin/) — Deferred-viewport always-on-top pinned screenshot windows
- [`src/record/`](src/record/) — Screen and audio capture, encoding, recording controls, and file recovery
- [`src/ocr/`](src/ocr/) — Direct-RGBA parallel `Windows.Media.Ocr` pipeline (`2x–4x` upscaling, concurrent dark-mode dual-pass comparison, Otsu fallback)
- [`src/prefetch.rs`](src/prefetch.rs) — Debounced selection-settle speculative prefetcher, live-stream subscriber joining, and instant per-region cache
- [`src/providers/`](src/providers/) — Free translation fallback chain, SSE streaming parser, and BYOK Gemini / OpenAI-compatible vision client
- [`src/ui/`](src/ui/) — Native `egui` result panels, Settings, notifications, system tray, and global hotkeys
- [`website/`](website/) — Interactive Vite + TypeScript product site

## License

[MIT](LICENSE)
