pub fn clean_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ")
        .chars()
        .filter(|&c| c == '\n' || !c.is_control())
        .collect()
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
    use super::needs_space;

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
