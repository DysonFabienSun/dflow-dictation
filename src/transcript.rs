pub fn clean_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ")
        .chars()
        .filter(|&c| c == '\n' || !c.is_control())
        .collect()
}

pub fn end_with_period(text: &str) -> String {
    let trimmed = text.trim_end();
    if trimmed.is_empty() {
        return text.into();
    }
    let last = trimmed
        .trim_end_matches([
            '"', '\'', '”', '’', ')', ']', '}', '」', '』', '）', '》', '】',
        ])
        .chars()
        .next_back();
    if matches!(
        last,
        Some('.' | '!' | '?' | '…' | ';' | ':' | '。' | '！' | '？' | '；' | '：')
    ) {
        return text.into();
    }
    let mark = if last.is_some_and(is_cjk) { '。' } else { '.' };
    format!("{trimmed}{mark}{}", &text[trimmed.len()..])
}

pub(super) fn needs_space(left: Option<char>, right: Option<char>) -> bool {
    let (Some(left), Some(right)) = (left, right) else {
        return false;
    };
    !(left.is_whitespace()
        || right.is_whitespace()
        || matches!(
            left,
            '(' | '['
                | '{'
                | '‘'
                | '“'
                | '（'
                | '［'
                | '｛'
                | '「'
                | '『'
                | '《'
                | '〈'
                | '【'
                | '〔'
                | '〖'
        )
        || matches!(
            right,
            ',' | '.'
                | '!'
                | '?'
                | ';'
                | ':'
                | ')'
                | ']'
                | '}'
                | '’'
                | '”'
                | '，'
                | '。'
                | '！'
                | '？'
                | '；'
                | '：'
                | '、'
                | '）'
                | '］'
                | '｝'
                | '」'
                | '』'
                | '》'
                | '〉'
                | '】'
                | '〕'
                | '〗'
                | '…'
        )
        || is_cjk_punct(left)
        || is_cjk_punct(right)
        || (is_cjk(left) && (is_cjk(right) || matches!(right, '…' | '—')))
        || (is_cjk(right) && matches!(left, '…' | '—')))
}

fn is_cjk(c: char) -> bool {
    matches!(
        c,
        '\u{3040}'..='\u{30ff}'
            | '\u{3100}'..='\u{312f}'
            | '\u{3400}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}'
            | '\u{20000}'..='\u{3134f}'
    )
}

fn is_cjk_punct(c: char) -> bool {
    matches!(c, '\u{3000}'..='\u{303f}' | '\u{ff00}'..='\u{ffef}')
}

#[cfg(test)]
mod tests {
    use super::{end_with_period, needs_space};

    #[test]
    fn ends_transcripts_with_the_appropriate_period() {
        for (input, expected) in [
            ("", ""),
            (" \t\n", " \t\n"),
            ("hello world \n", "hello world. \n"),
            ("你好", "你好。"),
            ("かな", "かな。"),
            ("你好 world", "你好 world."),
            ("hello 世界", "hello 世界。"),
            ("第 3", "第 3."),
            ("你好 👋", "你好 👋."),
            ("[She said ‘hello’]", "[She said ‘hello’]."),
            ("《你好》", "《你好》。"),
            ("[She said ‘hello?!’]", "[She said ‘hello?!’]"),
            ("（「你好！」）\n", "（「你好！」）\n"),
        ] {
            assert_eq!(end_with_period(input), expected, "{input:?}");
        }
        for mark in ['.', '!', '?', '…', ';', ':', '。', '！', '？', '；', '：'] {
            let input = format!("text{mark} ");
            assert_eq!(end_with_period(&input), input);
        }
    }

    #[test]
    fn needs_space_handles_cjk_join_boundaries() {
        for (left, right, expected) in [
            ("。", "第", false),
            ("，", "然", false),
            ("？", "那", false),
            ("！", "好", false),
            ("：", "字", false),
            ("、", "字", false),
            ("」", "字", false),
            ("字", "（", false),
            ("字", "「", false),
            ("，", "A", false),
            ("。", "A", false),
            ("）", "A", false),
            ("」", "A", false),
            ("A", "：", false),
            ("A", "、", false),
            ("A", "（", false),
            ("（", "A", false),
            ("《", "A", false),
            ("A", "，", false),
            ("…", "字", false),
            ("字", "…", false),
            ("——", "字", false),
            ("字", "——", false),
            ("A", "…", false),
            ("…", "A", true),
            ("A", "—", true),
            ("—", "A", true),
            ("字", "字", false),
            ("あ", "字", false),
            ("字", "ㄅ", false),
            ("\u{f900}", "字", false),
            ("字", "\u{20000}", false),
            ("字", "A", true),
            ("A", "字", true),
            ("字", "1", true),
            ("가", "A", true),
            ("가", "나", true),
            ("A", "A", true),
            ("A", ".", false),
            ("(", "A", false),
            ("A ", "A", false),
            ("A", " A", false),
            ("", "A", false),
            ("A", "", false),
        ] {
            assert_eq!(
                needs_space(left.chars().next_back(), right.chars().next()),
                expected,
                "{left}|{right}",
            );
        }
    }
}
