use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Id, Stroke, Style,
    TextStyle, Visuals,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;

// v2 Obsidian + Windows 11 Snipping Tool precision palette (4px grid)
pub const RADIUS_SM: u8 = 6;
pub const RADIUS_MD: u8 = 8;
pub const RADIUS_LG: u8 = 12;

pub const BG_WINDOW: Color32 = Color32::from_rgb(11, 11, 14); // #0B0B0E --obs
pub const BG_HEADER: Color32 = Color32::from_rgb(11, 11, 14); // #0B0B0E seamless header
pub const BG_CARD: Color32 = Color32::from_rgb(19, 19, 23); // #131317 --s1 sub/code surface
pub const BG_FOOTER: Color32 = Color32::from_rgb(11, 11, 14); // #0B0B0E seamless footer
pub const BG_SEGMENT_TRACK: Color32 = Color32::from_rgb(26, 26, 31); // #1A1A1F --s2
pub const BG_PILL: Color32 = Color32::from_rgb(26, 26, 31); // #1A1A1F --s2 buttons & chips
pub const BG_PILL_HOVER: Color32 = Color32::from_rgb(36, 36, 44); // hover lift
pub const BG_PILL_ACTIVE: Color32 = Color32::from_rgb(42, 42, 49); // #2A2A31 active segment
pub const BG_OVERLAY_BAR: Color32 = Color32::from_rgba_premultiplied(20, 20, 25, 235); // rgba(22,22,27,.92)
pub const BG_OVERLAY_BTN_ON: Color32 = Color32::from_rgba_premultiplied(18, 18, 18, 18); // rgba(255,255,255,.07)
pub const BG_OVERLAY_BTN_HOVER: Color32 = Color32::from_rgba_premultiplied(15, 15, 15, 15);

// Crisp 1px architectural hairlines
pub const BORDER_HAIRLINE: Color32 = Color32::from_rgba_premultiplied(18, 18, 18, 18); // --line (.07)
pub const BORDER_SUBTLE: Color32 = Color32::from_rgba_premultiplied(31, 31, 31, 31); // --line2 (.12)
pub const BORDER_HIGHLIGHT: Color32 = Color32::from_rgba_premultiplied(52, 52, 52, 52);

// Editorial ink contrast ladder
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(244, 244, 245); // #F4F4F5 --ink
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(228, 228, 231); // #E4E4E7 button labels
pub const TEXT_TERTIARY: Color32 = Color32::from_rgb(161, 161, 170); // #A1A1AA --mut
pub const TEXT_MUTED: Color32 = Color32::from_rgb(113, 113, 124); // #71717A --dim
pub const TEXT_DISABLED: Color32 = Color32::from_rgb(63, 63, 70); // #3F3F46 disabled icons / gutter

// Inverted-ink primary CTA (#FFFFFF fill / #0B0B0E ink)
pub const CTA_FILL: Color32 = Color32::from_rgb(255, 255, 255);
pub const CTA_FILL_HOVER: Color32 = Color32::from_rgb(236, 236, 240);
pub const CTA_FILL_ACTIVE: Color32 = Color32::from_rgb(218, 218, 224);
pub const CTA_INK: Color32 = Color32::from_rgb(11, 11, 14);

// Single optical accent (Leica Vermilion — focal indicator, selection, and active state)
pub const ACCENT_PICK: Color32 = Color32::from_rgb(255, 77, 46); // #FF4D2E --ver
pub const ACCENT_TINT: Color32 = Color32::from_rgba_premultiplied(31, 9, 6, 31); // --verT (.12)
pub const ACCENT_INLINE_CODE: Color32 = Color32::from_rgb(255, 184, 168); // #FFB8A8
pub const SHIMMER_BAR: Color32 = Color32::from_rgb(255, 77, 46);

// Quiet semantic status signals
pub const OK_EMERALD: Color32 = Color32::from_rgb(34, 197, 94); // #22C55E live dot & shield
pub const OK_EMERALD_BG: Color32 = Color32::from_rgb(14, 34, 26);
pub const OK_EMERALD_BORDER: Color32 = Color32::from_rgb(28, 76, 56);

pub const WARN_ICON_BG: Color32 = Color32::from_rgb(36, 27, 14);
pub const WARN_BANNER_BG: Color32 = Color32::from_rgb(26, 20, 12);
pub const WARN_BANNER_BORDER: Color32 = Color32::from_rgb(66, 48, 20);
pub const WARN_BANNER_TEXT: Color32 = Color32::from_rgb(232, 208, 168);
pub const WARN_TEXT: Color32 = Color32::from_rgb(234, 170, 42); // #EAAA2A
pub const CLOSE_HOVER_BG: Color32 = Color32::from_rgb(220, 62, 66); // #DC3E42

pub const CLEAR_COLOR_RGBA: [f32; 4] = [11.0 / 255.0, 11.0 / 255.0, 14.0 / 255.0, 1.0];

fn windows_fonts_dir() -> PathBuf {
    std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("Fonts")
}

fn load_font_if_exists(fonts: &mut FontDefinitions, name: &str, path: &Path) -> bool {
    if path.exists()
        && let Ok(bytes) = std::fs::read(path)
    {
        fonts
            .font_data
            .insert(name.to_owned(), Arc::new(FontData::from_owned(bytes)));
        return true;
    }
    false
}

const SCRIPT_THAI: u8 = 1 << 0;
const SCRIPT_INDIC: u8 = 1 << 1;
const SCRIPT_CJK: u8 = 1 << 2;
const SCRIPT_JP: u8 = 1 << 3;
const SCRIPT_KR: u8 = 1 << 4;
const SCRIPT_SYMBOL: u8 = 1 << 5;

fn required_script_mask(text: &str) -> u8 {
    let mut mask = 0u8;
    for ch in text.chars() {
        let cp = ch as u32;
        if cp < 0x0590 {
            continue;
        }
        match cp {
            0x0E00..=0x0E7F => mask |= SCRIPT_THAI,
            0x0900..=0x0D7F => mask |= SCRIPT_INDIC,
            0x3040..=0x30FF => mask |= SCRIPT_JP,
            0xAC00..=0xD7AF | 0x1100..=0x11FF => mask |= SCRIPT_KR,
            0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3000..=0x303F | 0xFF00..=0xFFEF => {
                mask |= SCRIPT_CJK;
            }
            0x2600..=0x27BF | 0x1F000..=0x1FAFF => mask |= SCRIPT_SYMBOL,
            _ => {}
        }
    }
    mask
}

fn build_font_definitions(script_mask: u8) -> FontDefinitions {
    let mut fonts = FontDefinitions::empty();
    let mut proportional_chain = Vec::new();
    let mut mono_chain = Vec::new();
    let fonts_dir = windows_fonts_dir();

    if load_font_if_exists(&mut fonts, "segoe_ui_var", &fonts_dir.join("SegUIVar.ttf")) {
        proportional_chain.push("segoe_ui_var".to_owned());
    }
    if load_font_if_exists(&mut fonts, "segoe_ui", &fonts_dir.join("segoeui.ttf")) {
        proportional_chain.push("segoe_ui".to_owned());
    }
    if proportional_chain.is_empty()
        && load_font_if_exists(&mut fonts, "arial", &fonts_dir.join("arial.ttf"))
    {
        proportional_chain.push("arial".to_owned());
    }
    if load_font_if_exists(&mut fonts, "cascadia_code", &fonts_dir.join("CascadiaCode.ttf")) {
        mono_chain.push("cascadia_code".to_owned());
    }
    if load_font_if_exists(&mut fonts, "cascadia_mono", &fonts_dir.join("CascadiaMono.ttf")) {
        mono_chain.push("cascadia_mono".to_owned());
    } else if load_font_if_exists(&mut fonts, "consolas", &fonts_dir.join("consola.ttf")) {
        mono_chain.push("consolas".to_owned());
    } else if !proportional_chain.is_empty() {
        mono_chain.push(proportional_chain[0].clone());
    }

    let optional_scripts = [
        (SCRIPT_THAI, "leelawadee", "LeelawUI.ttf"),
        (SCRIPT_INDIC, "nirmala", "Nirmala.ttc"),
        (SCRIPT_CJK, "msyh", "msyh.ttc"),
        (SCRIPT_JP, "yugothic", "YuGothR.ttc"),
        (SCRIPT_KR, "malgun", "malgun.ttf"),
        (SCRIPT_SYMBOL, "segoe_sym", "seguisym.ttf"),
    ];
    for (bit, name, file) in optional_scripts {
        if (script_mask & bit) != 0
            && load_font_if_exists(&mut fonts, name, &fonts_dir.join(file))
        {
            proportional_chain.push(name.to_owned());
            mono_chain.push(name.to_owned());
        }
    }

    fonts.families.insert(FontFamily::Proportional, proportional_chain);
    fonts.families.insert(FontFamily::Monospace, mono_chain);
    fonts
}

/// Loads only lean Latin + Monospace Windows system fonts at startup (~3.4 MB instead of 53.7 MB).
/// Non-Latin CJK/Thai/Indic/symbol fonts load lazily via `ensure_script_fonts_for_text`.
fn install_windows_fonts(ctx: &egui::Context) {
    let id = Id::unique("reticle_loaded_script_fonts_mask");
    ctx.data_mut(|d| d.insert_temp(id, 0u8));
    ctx.set_fonts(build_font_definitions(0));
}

/// Lazily loads only the Windows system fallback font files needed to render scripts in `text`.
pub fn ensure_script_fonts_for_text(ctx: &egui::Context, text: &str) {
    let needed = required_script_mask(text);
    if needed == 0 {
        return;
    }
    let id = Id::unique("reticle_loaded_script_fonts_mask");
    let loaded = ctx.data_mut(|d| d.get_temp::<u8>(id).unwrap_or(0));
    let next = loaded | needed;
    if next != loaded {
        ctx.data_mut(|d| d.insert_temp(id, next));
        ctx.set_fonts(build_font_definitions(next));
    }
}

pub fn apply_theme(ctx: &egui::Context) {
    install_windows_fonts(ctx);

    let mut visuals = Visuals::dark();
    visuals.window_fill = BG_WINDOW;
    visuals.panel_fill = BG_WINDOW;
    visuals.extreme_bg_color = BG_FOOTER;
    visuals.faint_bg_color = BG_PILL;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    // Neutral shadcn/macOS graphite highlight with crisp Optical Ink selected text.
    // Note: egui paints selected text using `selection.stroke.color`, so it must never be Stroke::NONE.
    visuals.selection.bg_fill = Color32::from_rgb(56, 56, 68);
    visuals.selection.stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.window_stroke = Stroke::new(1.0, BORDER_HAIRLINE);
    visuals.popup_shadow = egui::Shadow {
        offset: [0, 10],
        blur: 28,
        spread: 0,
        color: Color32::from_black_alpha(190),
    };

    visuals.widgets.noninteractive.bg_fill = BG_WINDOW;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER_HAIRLINE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(RADIUS_SM);

    visuals.widgets.inactive.bg_fill = BG_PILL;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER_HAIRLINE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(RADIUS_SM);

    visuals.widgets.hovered.bg_fill = BG_PILL_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, BORDER_SUBTLE);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(RADIUS_SM);

    visuals.widgets.active.bg_fill = BG_PILL_ACTIVE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, BORDER_HIGHLIGHT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.active.corner_radius = CornerRadius::same(RADIUS_SM);

    visuals.widgets.open.bg_fill = BG_PILL_HOVER;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, BORDER_SUBTLE);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.open.corner_radius = CornerRadius::same(RADIUS_SM);

    let mut style = Style {
        visuals,
        ..Style::default()
    };
    style.text_styles.insert(
        TextStyle::Body,
        FontId::new(13.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(12.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(11.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(12.0, FontFamily::Monospace),
    );
    style.spacing.item_spacing = egui::vec2(6.0, 6.0);
    style.spacing.button_padding = egui::vec2(8.0, 4.0);
    style.spacing.scroll = egui::style::ScrollStyle {
        floating: true,
        bar_width: 4.5,
        floating_width: 2.5,
        floating_allocated_width: 0.0,
        handle_min_length: 24.0,
        bar_inner_margin: 3.0,
        bar_outer_margin: 3.0,
        foreground_color: false,
        ..egui::style::ScrollStyle::floating()
    };

    ctx.set_theme(egui::Theme::Dark);
    ctx.set_style_of(egui::Theme::Dark, style);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_text_is_opaque_and_contrasts_with_selection_bg() {
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let sel = ctx.global_style().visuals.selection;
        assert_eq!(sel.stroke.color.a(), 255, "selected text color must be opaque");
        assert!(
            sel.stroke.color.r() > 200 && sel.stroke.color.g() > 200 && sel.stroke.color.b() > 200,
            "selected text must remain bright Optical Ink"
        );
        assert!(
            sel.bg_fill.r() < 100 && sel.bg_fill.g() < 100 && sel.bg_fill.b() < 110,
            "selection highlight must stay dark enough for high contrast"
        );
    }
}
