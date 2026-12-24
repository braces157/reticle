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
    Fence,
    Heading(&'a str),
    Bullet(&'a str),
    Text(&'a str),
}

fn classify(line: &str) -> Line<'_> {
    let line = line.trim();
    if line.is_empty() {
        Line::Empty
    } else if line.starts_with("```") {
        Line::Fence
    } else if let Some(title) = line
        .strip_prefix("### ")
        .or_else(|| line.strip_prefix("## "))
        .or_else(|| line.strip_prefix("# "))
    {
        Line::Heading(title.trim())
    } else if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
        Line::Bullet(item)
    } else {
        Line::Text(line)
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
            Line::Fence => 16.0,
            Line::Heading(_) => 12.0,
            Line::Bullet(_) => 8.0,
            Line::Text(_) => 4.0,
        };
        if !first {
            ui.add_space(gap);
        }
        first = false;
        match block {
            Line::Empty => {}
            Line::Fence => {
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
                render_code(ui, &code, content_w);
            }
            Line::Heading(title) => wrapped_text(ui, title, content_w, 15.0, Color32::WHITE, 24.0),
            Line::Bullet(item) => {
                render_bullet(ui, item, content_w);
                while let Some(Line::Bullet(item)) = lines.peek().map(|s| classify(s)) {
                    ui.add_space(4.0);
                    render_bullet(ui, item, content_w);
                    lines.next();
                }
            }
            Line::Text(text) => {
                let mut para = std::borrow::Cow::Borrowed(text);
                while let Some(Line::Text(next)) = lines.peek().map(|s| classify(s)) {
                    para.to_mut().push(' ');
                    para.to_mut().push_str(next);
                    lines.next();
                }
                let job = build_inline_md_job(&para, content_w);
                ui.add(egui::Label::new(job).wrap().selectable(true));
            }
        }
    }
}

fn render_code(ui: &mut egui::Ui, code: &str, content_w: f32) {
    Frame::new()
        .fill(theme::BG_CARD)
        .corner_radius(CornerRadius::same(theme::RADIUS_MD))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            let code_w = (content_w - 24.0).max(60.0);
            ui.set_min_width(code_w);
            ui.set_max_width(code_w);
            let job = ocr_highlight::build_code_block_layout_job(code, code_w);
            ui.add(egui::Label::new(job).wrap().selectable(true));
        });
}

fn render_bullet(ui: &mut egui::Ui, item_text: &str, content_w: f32) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (dot_rect, _) = ui.allocate_exact_size(Vec2::new(16.0, 22.0), Sense::hover());
        ui.painter().circle_filled(
            Pos2::new(dot_rect.left() + 4.5, dot_rect.top() + 11.5),
            2.5,
            theme::ACCENT_PICK,
        );
        let text_w = (content_w - 16.0).max(60.0);
        ui.allocate_ui_with_layout(
            Vec2::new(text_w, 0.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.set_max_width(text_w);
                let job = build_inline_md_job(item_text, text_w);
                ui.add(egui::Label::new(job).wrap().selectable(true));
            },
        );
    });
}

fn build_inline_md_job(text: &str, max_width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = max_width;
    job.text.reserve(text.len());

    let base_fmt = TextFormat {
        font_id: FontId::proportional(13.5),
        color: Color32::from_rgb(212, 212, 216),
        line_height: Some(22.0),
        ..Default::default()
    };
    let bold_fmt = TextFormat {
        font_id: FontId::proportional(13.5),
        color: Color32::WHITE,
        line_height: Some(22.0),
        ..Default::default()
    };
    let code_fmt = TextFormat {
        font_id: FontId::monospace(12.0),
        color: theme::ACCENT_INLINE_CODE,
        background: theme::ACCENT_TINT,
        ..Default::default()
    };

    let mut rest = text;
    while !rest.is_empty() {
        let next_tick = rest.find('`');
        let next_bold = rest.find("**");

        let pick_code = match (next_tick, next_bold) {
            (Some(t), Some(b)) => t < b,
            (Some(_), None) => true,
            _ => false,
        };

        if pick_code {
            let idx = next_tick.unwrap();
            if idx > 0 {
                job.append(&rest[..idx], 0.0, base_fmt.clone());
            }
            let after = &rest[idx + 1..];
            if let Some(end) = after.find('`') {
                let code = &after[..end];
                job.append(&format!(" {code} "), 0.0, code_fmt.clone());
                rest = &after[end + 1..];
                continue;
            }
            job.append("`", 0.0, base_fmt.clone());
            rest = after;
        } else if let Some(idx) = next_bold {
            if idx > 0 {
                job.append(&rest[..idx], 0.0, base_fmt.clone());
            }
            let after = &rest[idx + 2..];
            if let Some(end) = after.find("**") {
                job.append(&after[..end], 0.0, bold_fmt.clone());
                rest = &after[end + 2..];
                continue;
            }
            job.append("**", 0.0, base_fmt.clone());
            rest = after;
        } else {
            job.append(rest, 0.0, base_fmt.clone());
            break;
        }
    }

    job
}
