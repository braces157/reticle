pub(crate) fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF
    )
}

fn common_cjk_punct(ch: char) -> bool {
    matches!(
        ch,
        '：' | '，'
            | '。'
            | '！'
            | '？'
            | '；'
            | '、'
            | '（'
            | '）'
            | '「'
            | '」'
            | '『'
            | '』'
            | '【'
            | '】'
    )
}

pub(crate) fn is_cjk_punct(ch: char) -> bool {
    common_cjk_punct(ch) || matches!(ch, '《' | '》')
}

fn is_fullwidth_cjk_punct(ch: char) -> bool {
    common_cjk_punct(ch) || matches!(ch, '．' | '—' | '〔' | '〕')
}

pub fn score_ocr_text(text: &str) -> usize {
    let mut ascii_alpha = 0usize;
    let mut non_ascii_alpha = 0usize;
    let mut cjk_alpha = 0usize;
    let mut adjacent_cjk = false;
    let mut fullwidth_punct = 0usize;
    let mut digits = 0usize;
    let mut prev_was_cjk = false;

    for ch in text.chars() {
        if is_cjk_char(ch) {
            cjk_alpha += 1;
            non_ascii_alpha += 1;
            if prev_was_cjk {
                adjacent_cjk = true;
            }
            prev_was_cjk = true;
        } else {
            if ch.is_alphabetic() {
                if ch.is_ascii() {
                    ascii_alpha += 1;
                } else {
                    non_ascii_alpha += 1;
                }
            } else if ch.is_ascii_digit() {
                digits += 1;
            } else if is_fullwidth_cjk_punct(ch) {
                fullwidth_punct += 1;
            }
            if !ch.is_whitespace() {
                prev_was_cjk = false;
            }
        }
    }

    let total_alpha = ascii_alpha + non_ascii_alpha;
    if total_alpha == 0 && digits == 0 {
        return 0;
    }

    // Genuine CJK/multilingual content has either adjacent CJK clusters (even across Windows OCR
    // single spaces) or meaningful CJK density, rather than 1-3 stray glyphs in 98% ASCII code.
    let genuine_cjk = cjk_alpha >= 2 && (adjacent_cjk || cjk_alpha * 10 >= total_alpha);
    let latin_dominant = ascii_alpha >= 12 && ascii_alpha * 10 >= total_alpha * 8;

    let mut score: isize = (ascii_alpha as isize) * 2 + (digits as isize);

    let non_cjk_non_ascii = non_ascii_alpha.saturating_sub(cjk_alpha);
    score += (non_cjk_non_ascii as isize) * 5;

    if genuine_cjk && !latin_dominant {
        score += (cjk_alpha as isize) * 6;
    } else if genuine_cjk {
        score += (cjk_alpha as isize) * 5;
    } else if latin_dominant {
        // Isolated stray CJK glyphs (like `还`, `的`) inside English/code are hallucinations.
        score -= (cjk_alpha as isize) * 10;
    } else {
        score += (cjk_alpha as isize) * 4;
    }

    // Fullwidth CJK punctuation (`：`, `）`, `．`, `「`) inside Latin-dominant text is strong noise.
    if latin_dominant && !genuine_cjk {
        score -= (fullwidth_punct as isize) * 12;
    }

    let mut single_ascii_run = 0usize;
    for tok in text.split_whitespace() {
        let bytes = tok.as_bytes();
        if bytes.len() >= 3
            && bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            score += 2;
            single_ascii_run = 0;
        } else if matches!(bytes, [c] if c.is_ascii_alphanumeric() || *c == b'/') {
            single_ascii_run += 1;
            if single_ascii_run >= 2 {
                score -= 5;
            }
        } else {
            single_ascii_run = 0;
        }
    }

    score.max(0) as usize
}

#[test]
fn punctuation_penalties_are_distinct_from_spacing_rules() {
    for ch in ['．', '—', '〔', '〕'] {
        assert!(is_fullwidth_cjk_punct(ch) && !is_cjk_punct(ch));
    }
    for ch in ['《', '》'] {
        assert!(is_cjk_punct(ch) && !is_fullwidth_cjk_punct(ch));
    }
}
