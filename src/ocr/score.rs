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
    let mut ascii = 0usize;
    let mut other_letters = 0usize;
    let mut cjk = 0usize;
    let mut adjacent_cjk = false;
    let mut fullwidth_punct = 0usize;
    let mut digits = 0usize;
    let mut prev_was_cjk = false;

    // Windows OCR may insert spaces even between adjacent CJK characters.
    for ch in text.chars().filter(|ch| !ch.is_whitespace()) {
        let current_cjk = is_cjk_char(ch);
        if current_cjk {
            cjk += 1;
            adjacent_cjk |= prev_was_cjk;
        } else if ch.is_ascii_alphabetic() {
            ascii += 1;
        } else if ch.is_ascii_digit() {
            digits += 1;
        } else if ch.is_alphabetic() {
            other_letters += 1;
        } else if is_fullwidth_cjk_punct(ch) {
            fullwidth_punct += 1;
        }
        prev_was_cjk = current_cjk;
    }

    let letters = ascii + other_letters + cjk;
    if letters == 0 && digits == 0 {
        return 0;
    }

    // CJK recognizers sometimes insert isolated glyphs and punctuation into Latin code.
    let genuine_cjk = cjk >= 2 && (adjacent_cjk || cjk * 10 >= letters);
    let latin_dominant = ascii >= 12 && ascii * 10 >= letters * 8;
    let cjk_score = match (genuine_cjk, latin_dominant) {
        (true, false) => 6 * cjk as isize,
        (true, true) => 5 * cjk as isize,
        (false, true) => -10 * cjk as isize - 12 * fullwidth_punct as isize,
        (false, false) => 4 * cjk as isize,
    };
    let base = (2 * ascii + digits + 5 * other_letters) as isize;
    (base + cjk_score + token_score(text)).max(0) as usize
}

fn token_score(text: &str) -> isize {
    let mut score = 0;
    let mut previous_single = false;
    for tok in text.split_whitespace() {
        let bytes = tok.as_bytes();
        let single = matches!(bytes, [c] if c.is_ascii_alphanumeric() || *c == b'/');
        if single && previous_single {
            score -= 5;
        } else if bytes.len() >= 3
            && bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            score += 2;
        }
        previous_single = single;
    }
    score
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
