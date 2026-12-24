use super::is_cjk_char;
use std::borrow::Cow;

#[derive(Debug, Clone)]
pub(super) struct OcrWordBox {
    pub(super) text: String,
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) width: f32,
    pub(super) height: f32,
}

impl OcrWordBox {
    fn center_y(&self) -> f32 {
        self.y + self.height * 0.5
    }
}

#[derive(Default)]
struct Row {
    cy_sum: f32,
    h_sum: f32,
    words: Vec<OcrWordBox>,
}

impl Row {
    fn center_y(&self) -> f32 {
        self.cy_sum / self.words.len() as f32
    }

    fn distance(&self, y: f32) -> Option<f32> {
        let height = self.h_sum / self.words.len() as f32;
        let distance = (y - self.center_y()).abs();
        (distance <= (height * 0.52).max(6.0)).then_some(distance)
    }

    fn append_to(mut self, out: &mut String) {
        self.words.sort_by(|a, b| a.x.total_cmp(&b.x));
        let mut previous: Option<&OcrWordBox> = None;
        for word in &self.words {
            let token = fix_slashed_zero_artifacts(word.text.trim());
            let Some(first) = token.chars().next() else {
                continue;
            };
            if let Some(prev) = previous {
                let gap = word.x - (prev.x + prev.width);
                let height = prev.height.max(word.height).max(10.0);
                if !same_token(out, first, gap, height) {
                    out.push(' ');
                }
            } else if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&token);
            previous = Some(word);
        }
    }
}

// Windows OCR can split horizontal rows into columns. Group by vertical centers first.
pub(super) fn reconstruct_lines_from_words(mut words: Vec<OcrWordBox>) -> String {
    words.sort_by(|a, b| {
        a.center_y()
            .total_cmp(&b.center_y())
            .then_with(|| a.x.total_cmp(&b.x))
    });
    let mut rows: Vec<Row> = Vec::new();
    for word in words {
        let y = word.center_y();
        let nearest = rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| Some((i, row.distance(y)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let row = match nearest {
            Some((i, _)) => &mut rows[i],
            None => rows.push_mut(Row::default()),
        };
        row.cy_sum += y;
        row.h_sum += word.height;
        row.words.push(word);
    }
    rows.sort_by(|a, b| a.center_y().total_cmp(&b.center_y()));
    let mut out = String::new();
    for row in rows {
        row.append_to(&mut out);
    }
    out
}

fn same_token(line: &str, next: char, gap: f32, height: f32) -> bool {
    let Some(prev) = line.chars().next_back() else {
        return false;
    };
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    (is_cjk_char(prev) && is_cjk_char(next))
        || (prev == ':' && next == ':')
        || (gap <= height * 0.55 && line.ends_with("::") && ident(next))
        || (gap <= height * 0.50
            && ((prev == '.' && next.is_ascii_lowercase()) || (next == '.' && ident(prev))))
        || (gap <= height * 0.24
            && (matches!(prev, '.' | ':' | '_' | '/' | '(' | '[')
                || matches!(next, '.' | ':' | '_' | ')' | ']' | ',' | ';')))
        || (gap <= height * 0.14 && prev.is_ascii_uppercase() && next.is_ascii_uppercase())
}

// Monospace slashed zero can look like Ø. Only repair it in numeric contexts.
pub(super) fn fix_slashed_zero_artifacts(tok: &str) -> Cow<'_, str> {
    if !tok.contains(['Ø', 'ø']) {
        return Cow::Borrowed(tok);
    }
    let mut out = String::with_capacity(tok.len());
    let mut chars = tok.chars().peekable();
    let mut prev = None;
    while let Some(ch) = chars.next() {
        let numeric = matches!(prev, Some('0'..='9' | '=' | '-' | '(' | ':' | ','))
            || matches!(chars.peek(), Some('0'..='9' | ')' | ',' | ';' | '%'));
        out.push(if matches!(ch, 'Ø' | 'ø') && numeric {
            '0'
        } else {
            ch
        });
        prev = Some(ch);
    }
    Cow::Owned(out)
}
