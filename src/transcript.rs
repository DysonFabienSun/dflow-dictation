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
        || matches!(left, '(' | '[' | '{' | '‘' | '“')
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
        )
        || (is_cjk(left) && is_cjk(right)))
}

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}')
}
