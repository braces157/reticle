use super::widgets;
use super::*;

pub(super) fn detect_code_language(markdown: &str) -> Option<(&'static str, Color32)> {
    for line in markdown.lines() {
        let trimmed = line.trim();
        if let Some(fence) = trimmed.strip_prefix("```") {
            let lang = fence.trim().to_ascii_lowercase();
            let hit = match lang.as_str() {
                "rs" | "rust" => Some(("Rust", Color32::from_rgb(222, 165, 132))),
                "py" | "python" => Some(("Python", Color32::from_rgb(53, 114, 165))),
                "ts" | "tsx" | "typescript" => {
                    Some(("TypeScript", Color32::from_rgb(49, 120, 198)))
                }
                "js" | "jsx" | "javascript" => {
                    Some(("JavaScript", Color32::from_rgb(241, 224, 90)))
                }
                "go" | "golang" => Some(("Go", Color32::from_rgb(0, 173, 216))),
                "json" => Some(("JSON", Color32::from_rgb(56, 189, 248))),
                "sql" => Some(("SQL", Color32::from_rgb(227, 140, 0))),
                "sh" | "bash" | "zsh" | "ps1" | "powershell" => {
                    Some(("Shell", Color32::from_rgb(137, 224, 81)))
                }
                "c" | "cpp" | "c++" => Some(("C++", Color32::from_rgb(243, 75, 125))),
                "java" => Some(("Java", Color32::from_rgb(176, 114, 25))),
                "cs" | "csharp" => Some(("C#", Color32::from_rgb(23, 134, 0))),
                "html" | "xml" => Some(("HTML", Color32::from_rgb(227, 76, 38))),
                "css" | "scss" => Some(("CSS", Color32::from_rgb(86, 61, 124))),
                "yaml" | "yml" => Some(("YAML", Color32::from_rgb(203, 23, 30))),
                "toml" => Some(("TOML", Color32::from_rgb(156, 66, 33))),
                _ => None,
            };
            if hit.is_some() {
                return hit;
            }
        }
    }
    None
}

enum Line<'a> {
    Empty,
    Rule,
    Fence(&'a str),
    Heading(&'a str),
    Bullet(&'a str),
    Ordered { marker: &'a str, text: &'a str },
    Quote(&'a str),
    Text(&'a str),
}

fn classify(line: &str) -> Line<'_> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        Line::Empty
    } else if matches!(trimmed, "---" | "***" | "___") {
        Line::Rule
    } else if let Some(lang) = trimmed.strip_prefix("```") {
        Line::Fence(lang.trim())
    } else if let Some(title) = trimmed
        .strip_prefix("### ")
        .or_else(|| trimmed.strip_prefix("## "))
        .or_else(|| trimmed.strip_prefix("# "))
    {
        Line::Heading(title.trim())
    } else if let Some(item) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
    {
        Line::Bullet(item)
    } else if let Some((marker, text)) = split_ordered_list(trimmed) {
        Line::Ordered { marker, text }
    } else if let Some(quote) = trimmed
        .strip_prefix("> ")
        .or_else(|| trimmed.strip_prefix(">"))
    {
        Line::Quote(quote.trim_start())
    } else {
        Line::Text(trimmed)
    }
}

fn split_ordered_list(line: &str) -> Option<(&str, &str)> {
    let dot = line.find(". ")?;
    if dot == 0 || dot > 3 {
        return None;
    }
    let digits = &line[..dot];
    if digits.bytes().all(|b| b.is_ascii_digit()) {
        Some((&line[..=dot], line[dot + 2..].trim_start()))
    } else {
        None
    }
}

pub(super) fn render_v2_markdown(ui: &mut egui::Ui, md: &str) {
    let content_w = ui.available_width().max(80.0);
    let mut lines = md.lines().peekable();
    let mut first = true;
    while let Some(raw) = lines.next() {
        let block = classify(raw);
        let gap = match block {
            Line::Empty => continue,
            Line::Rule => 12.0,
            Line::Fence(_) => 12.0,
            Line::Heading(_) => 14.0,
            Line::Bullet(_) | Line::Ordered { .. } => 8.0,
            Line::Quote(_) => 10.0,
            Line::Text(_) => 12.0,
        };
        if !first {
            ui.add_space(gap);
        }
        first = false;
        match block {
            Line::Empty => {}
            Line::Rule => {
                widgets::draw_divider(ui, widgets::DIVIDER);
            }
            Line::Fence(lang) => {
                let mut code = String::new();
                for (i, line) in lines.by_ref().enumerate() {
                    if line.trim_start().starts_with("```") {
                        break;
                    }
                    if i > 0 {
                        code.push('\n');
                    }
                    code.push_str(line);
                }
                render_code(ui, lang, &code, content_w);
            }
            Line::Heading(title) => {
                wrapped_text(ui, title, content_w, 14.5, theme::TEXT_PRIMARY, 22.0);
            }
            Line::Bullet(item) => {
                render_bullet(ui, item, content_w);
                while let Some(Line::Bullet(next)) = lines.peek().map(|s| classify(s)) {
                    ui.add_space(6.0);
                    render_bullet(ui, next, content_w);
                    lines.next();
                }
            }
            Line::Ordered { marker, text } => {
                render_ordered_item(ui, marker, text, content_w);
                while let Some(Line::Ordered { marker, text }) = lines.peek().map(|s| classify(s)) {
                    ui.add_space(6.0);
                    render_ordered_item(ui, marker, text, content_w);
                    lines.next();
                }
            }
            Line::Quote(text) => {
                let mut quote = std::borrow::Cow::Borrowed(text);
                while let Some(Line::Quote(next)) = lines.peek().map(|s| classify(s)) {
                    quote.to_mut().push('\n');
                    quote.to_mut().push_str(next);
                    lines.next();
                }
                render_quote(ui, &quote, content_w);
            }
            Line::Text(text) => {
                let mut para = std::borrow::Cow::Borrowed(text);
                while let Some(Line::Text(next)) = lines.peek().map(|s| classify(s)) {
                    para.to_mut().push(' ');
                    para.to_mut().push_str(next);
                    lines.next();
                }
                let job = build_inline_md_job(&para, content_w, widgets::BODY_TEXT);
                ui.add(egui::Label::new(job).wrap().selectable(true));
            }
        }
    }
}

fn render_code(ui: &mut egui::Ui, lang: &str, code: &str, content_w: f32) {
    Frame::new()
        .fill(theme::BG_CARD)
        .stroke(Stroke::new(1.0, widgets::WELL_BORDER))
        .corner_radius(CornerRadius::same(widgets::RADIUS_PANEL_BTN))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            let code_w = (content_w - 26.0).max(60.0);
            ui.set_min_width(code_w);
            ui.set_max_width(code_w);
            if !lang.is_empty() {
                ui.label(
                    RichText::new(lang)
                        .font(FontId::monospace(11.0))
                        .color(widgets::META_TEXT),
                );
                ui.add_space(6.0);
            }
            let job = ocr_highlight::build_code_block_layout_job(code, code_w);
            ui.add(egui::Label::new(job).wrap().selectable(true));
        });
}

fn render_bullet(ui: &mut egui::Ui, item_text: &str, content_w: f32) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (dot_rect, _) = ui.allocate_exact_size(Vec2::new(16.0, 21.6), Sense::hover());
        ui.painter().circle_filled(
            Pos2::new(dot_rect.left() + 4.5, dot_rect.top() + 11.2),
            2.2,
            theme::TEXT_TERTIARY,
        );
        let text_w = (content_w - 16.0).max(60.0);
        ui.allocate_ui_with_layout(
            Vec2::new(text_w, 0.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.set_max_width(text_w);
                let job = build_inline_md_job(item_text, text_w, widgets::BODY_TEXT);
                ui.add(egui::Label::new(job).wrap().selectable(true));
            },
        );
    });
}

fn render_ordered_item(ui: &mut egui::Ui, marker: &str, item_text: &str, content_w: f32) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let marker_w = 22.0;
        let (marker_rect, _) = ui.allocate_exact_size(Vec2::new(marker_w, 21.6), Sense::hover());
        let galley = ui.painter().layout_no_wrap(
            marker.to_string(),
            FontId::monospace(12.0),
            widgets::META_TEXT,
        );
        ui.painter().galley(
            Pos2::new(
                marker_rect.right() - galley.size().x - 6.0,
                marker_rect.top() + 3.5,
            ),
            galley,
            widgets::META_TEXT,
        );
        let text_w = (content_w - marker_w).max(60.0);
        ui.allocate_ui_with_layout(
            Vec2::new(text_w, 0.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.set_max_width(text_w);
                let job = build_inline_md_job(item_text, text_w, widgets::BODY_TEXT);
                ui.add(egui::Label::new(job).wrap().selectable(true));
            },
        );
    });
}

fn render_quote(ui: &mut egui::Ui, text: &str, content_w: f32) {
    let text_w = (content_w - 14.0).max(60.0);
    let inner = ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (bar_slot, _) = ui.allocate_exact_size(Vec2::new(14.0, 1.0), Sense::hover());
        let out = ui.allocate_ui_with_layout(
            Vec2::new(text_w, 0.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.set_max_width(text_w);
                let job = build_inline_md_job(text, text_w, theme::TEXT_TERTIARY);
                ui.add(egui::Label::new(job).wrap().selectable(true));
            },
        );
        let h = out.response.rect.height().max(20.0);
        let bar = Rect::from_min_size(
            Pos2::new(bar_slot.left() + 2.0, out.response.rect.top() + 2.0),
            Vec2::new(2.0, (h - 4.0).max(12.0)),
        );
        ui.painter()
            .rect_filled(bar, CornerRadius::same(1), Color32::from_rgb(75, 75, 82));
    });
    let _ = inner;
}

fn build_inline_md_job(text: &str, max_width: f32, base_color: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = max_width;
    job.text.reserve(text.len());

    let base_fmt = TextFormat {
        font_id: FontId::proportional(13.5),
        color: base_color,
        line_height: Some(21.6),
        ..Default::default()
    };
    let bold_fmt = TextFormat {
        font_id: FontId::proportional(13.5),
        color: Color32::WHITE,
        line_height: Some(21.6),
        ..Default::default()
    };
    let italic_fmt = TextFormat {
        font_id: FontId::proportional(13.5),
        color: base_color,
        italics: true,
        line_height: Some(21.6),
        ..Default::default()
    };
    let code_fmt = TextFormat {
        font_id: FontId::monospace(12.0),
        color: widgets::INLINE_CODE_FG,
        background: widgets::INLINE_CODE_BG,
        line_height: Some(21.6),
        ..Default::default()
    };

    let mut rest = text;
    while !rest.is_empty() {
        let next_tick = rest.find('`');
        let next_bold = rest.find("**");
        let next_italic = find_emphasis_star(rest, true);

        let earliest = [
            next_tick.map(|i| (i, 0u8)),
            next_bold.map(|i| (i, 1u8)),
            next_italic.map(|i| (i, 2u8)),
        ]
        .into_iter()
        .flatten()
        .min_by_key(|&(i, kind)| (i, kind));

        match earliest {
            Some((idx, 0)) => {
                if idx > 0 {
                    job.append(&rest[..idx], 0.0, base_fmt.clone());
                }
                let after = &rest[idx + 1..];
                if let Some(end) = after.find('`') {
                    let code = &after[..end];
                    job.append(&format!(" {code} "), 0.0, code_fmt.clone());
                    rest = &after[end + 1..];
                } else {
                    job.append("`", 0.0, base_fmt.clone());
                    rest = after;
                }
            }
            Some((idx, 1)) => {
                if idx > 0 {
                    job.append(&rest[..idx], 0.0, base_fmt.clone());
                }
                let after = &rest[idx + 2..];
                if let Some(end) = after.find("**") {
                    job.append(&after[..end], 0.0, bold_fmt.clone());
                    rest = &after[end + 2..];
                } else {
                    job.append("**", 0.0, base_fmt.clone());
                    rest = after;
                }
            }
            Some((idx, 2)) => {
                if idx > 0 {
                    job.append(&rest[..idx], 0.0, base_fmt.clone());
                }
                let after = &rest[idx + 1..];
                if let Some(end) = find_emphasis_star(after, false)
                    && end > 0
                {
                    job.append(&after[..end], 0.0, italic_fmt.clone());
                    rest = &after[end + 1..];
                } else {
                    job.append("*", 0.0, base_fmt.clone());
                    rest = after;
                }
            }
            _ => {
                job.append(rest, 0.0, base_fmt.clone());
                break;
            }
        }
    }

    job
}

fn find_emphasis_star(s: &str, opening: bool) -> Option<usize> {
    s.match_indices('*').find_map(|(i, _)| {
        let left = s[..i].chars().next_back();
        let right = s[i + 1..].chars().next();
        let (inside, outside) = if opening {
            (right, left)
        } else {
            (left, right)
        };
        (inside.is_some_and(|c| !c.is_whitespace() && c != '*')
            && outside.is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '*'))
        .then_some(i)
    })
}

#[test]
fn emphasis_preserves_arithmetic_and_intraword_stars() {
    let job = build_inline_md_job(
        "Compute 2 * 3 * 4 and a*b*c. (*exhaustive*)",
        400.,
        Color32::WHITE,
    );
    assert_eq!(job.text, "Compute 2 * 3 * 4 and a*b*c. (exhaustive)");
    let italic = job.sections.iter().find(|s| s.format.italics).unwrap();
    assert_eq!(
        &job.text[italic.byte_range.start.0..italic.byte_range.end.0],
        "exhaustive"
    );
}
