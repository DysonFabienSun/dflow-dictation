pub fn clean_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ")
        .chars()
        .filter(|&c| c == '\n' || !c.is_control())
        .collect()
}

/// Filter a complete tray revision. Keep ambiguous words and technical tokens intact.
pub fn remove_fillers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut quote = None;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let next = &rest[c.len_utf8()..];
        if let Some(close) = quote {
            if c == close && closes_quote(c, &out, next) {
                quote = None;
            }
        } else if c == '`' {
            let span = backtick_span(rest);
            out.push_str(span);
            rest = &rest[span.len()..];
            continue;
        } else if let Some(after) = skip_filler(text, rest) {
            let mut left = out.trim_end_matches(pause_or_space);
            while let Some(head) = left.strip_suffix("...") {
                left = head.trim_end_matches(pause_or_space);
            }
            let line_start = left.is_empty() || left.ends_with(line_break);
            let opening = line_start || ends_sentence(left);
            // A run of hesitations shares its surrounding pauses. Only keep
            // a final period when it ends words we actually retained.
            rest = after;
            loop {
                if opening && sentence_period(rest) {
                    rest = skip_pauses(&rest[1..]);
                }
                let Some(after) = skip_filler(text, rest) else {
                    break;
                };
                rest = after;
            }
            let join = !rest.is_empty()
                && !rest.starts_with(line_break)
                && !sentence_period(rest)
                && !rest.starts_with(['!', '?', ':', ';']);
            // Keep indentation and inter-sentence spacing before the first pause.
            let cut = if opening && (line_start || join) {
                out.len() - out[left.len()..].trim_start_matches(inline_space).len()
            } else {
                left.len()
            };
            out.truncate(cut);
            if !line_start && join && !out.ends_with(inline_space) {
                out.push(' ');
            }
            if opening
                && c == 'U'
                && let Some((initial, tail)) = capitalize_opening(rest)
            {
                out.push(initial);
                rest = tail;
            }
            continue;
        } else {
            quote = match c {
                '"' | '＂' => Some(c),
                '\'' | '＇' if !out.ends_with(char::is_alphanumeric) => Some(c),
                '“' => Some('”'),
                '‘' => Some('’'),
                '«' => Some('»'),
                '‹' => Some('›'),
                '„' => Some('“'),
                '‚' => Some('‘'),
                '「' => Some('」'),
                '『' => Some('』'),
                '《' => Some('》'),
                _ => None,
            };
        }
        out.push(c);
        rest = next;
    }
    // Bare "um" is ambiguous except when the entire result is hesitation.
    if !text.trim().is_empty()
        && out
            .split_whitespace()
            .all(|word| matches!(word, "um" | "Um" | "um." | "Um."))
    {
        out.clear();
    }
    out
}

// Consume each run in one pass. A partial revision may not have a closing run yet.
fn backtick_span(text: &str) -> &str {
    let mut rest = text.trim_start_matches('`');
    let width = text.len() - rest.len();
    while let Some(index) = rest.find('`') {
        let run = &rest[index..];
        rest = run.trim_start_matches('`');
        if run.len() - rest.len() == width {
            return &text[..text.len() - rest.len()];
        }
    }
    text
}

fn closes_quote(mark: char, before: &str, after: &str) -> bool {
    if (before.len() - before.trim_end_matches('\\').len()) % 2 == 1 {
        return false;
    }
    if !matches!(mark, '\'' | '’' | '＇') {
        return true;
    }
    if after.starts_with(char::is_alphanumeric) {
        return false;
    }
    // A possessive such as James’ can occur inside single quotes. Look only
    // as far as the next candidate, without crossing into a separate quote.
    if before.ends_with(['s', 'S'])
        && after.starts_with(inline_space)
        && let Some((between, tail)) = after.split_once(mark)
        && !between.contains(['‘', '\n', '\r'])
        && !tail.starts_with(char::is_alphanumeric)
    {
        return false;
    }
    true
}

fn line_break(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn inline_space(c: char) -> bool {
    c.is_whitespace() && !line_break(c)
}

fn pause_or_space(c: char) -> bool {
    inline_space(c) || matches!(c, ',' | '…')
}

fn skip_pauses(text: &str) -> &str {
    let mut rest = text.trim_start_matches(pause_or_space);
    while let Some(tail) = rest.strip_prefix("...") {
        rest = tail.trim_start_matches(pause_or_space);
    }
    rest
}

// Inspect only the exposed word. Keep iPhone, dotted names and paths intact.
fn capitalize_opening(text: &str) -> Option<(char, &str)> {
    let mut chars = text.chars();
    let first = chars.next()?;
    if !first.is_ascii_lowercase() {
        return None;
    }
    let tail = chars.as_str();
    let after = tail.trim_start_matches(|c: char| c.is_lowercase() || matches!(c, '\'' | '’'));
    if after.is_empty()
        || after.starts_with(char::is_whitespace)
        || after.starts_with([',', ';', ':', '!', '?', '…'])
        || sentence_period(after)
        || after.starts_with("...")
    {
        Some((first.to_ascii_uppercase(), tail))
    } else {
        None
    }
}

fn sentence_period(text: &str) -> bool {
    text.strip_prefix('.')
        .is_some_and(|s| s.is_empty() || s.starts_with(char::is_whitespace))
}

// Only accept explicit word boundaries. In particular, a dot inside a name is
// neither a sentence ending nor an ellipsis.
fn skip_filler<'a>(text: &str, rest: &'a str) -> Option<&'a str> {
    let tail = rest.strip_prefix(['U', 'u'])?;
    let before = &text[..text.len() - rest.len()];
    if !before.is_empty()
        && !before.ends_with(char::is_whitespace)
        && !before.ends_with([',', '…'])
        && !before.ends_with("...")
    {
        return None;
    }
    let after = tail.trim_start_matches('h').trim_start_matches('m');
    if after.len() == tail.len() {
        return None;
    }
    let period = sentence_period(after);
    let pause = after.starts_with([',', '…']) || after.starts_with("...");
    if !period && !pause && !after.is_empty() && !after.starts_with(char::is_whitespace) {
        return None;
    }
    if tail.len() - after.len() == 1 && tail.starts_with('m') && !period && !pause {
        let left = before.trim_end_matches(inline_space);
        if !left.ends_with([',', '…']) && !left.ends_with("...") {
            return None;
        }
    }
    Some(skip_pauses(after))
}

fn closing_mark(c: char) -> bool {
    matches!(
        c,
        '"' | '\'' | '”' | '’' | ')' | ']' | '}' | '」' | '』' | '）' | '》' | '】'
    )
}

fn ends_sentence(text: &str) -> bool {
    text.trim_end_matches(|c| closing_mark(c) || matches!(c, '»' | '›' | '＂' | '＇' | '“' | '‘'))
        .ends_with(['.', '!', '?', '…', '。', '！', '？'])
}

pub fn end_with_period(text: &str) -> String {
    let trimmed = text.trim_end();
    if trimmed.is_empty() {
        return text.into();
    }
    let last = trimmed.trim_end_matches(closing_mark).chars().next_back();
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
    use super::{end_with_period, needs_space, remove_fillers};

    #[test]
    fn removes_hesitations_and_only_their_pauses() {
        for (source, expected) in [
            ("Um, send it tomorrow.", "Send it tomorrow."),
            ("Um,\u{3000}hello", "Hello"),
            ("Uh,\u{a0}hi", "Hi"),
            ("Uh,\nhello", "\nhello"),
            ("Um, send,please", "Send,please"),
            ("Um, ... send.", "Send."),
            ("We should, um, ... ship today.", "We should ship today."),
            ("Um, .env is a file.", ".env is a file."),
            ("Copy uh ../path", "Copy ../path"),
            ("Um um.", ""),
            ("um uh.", ""),
            ("We should, um, ship today.", "We should ship today."),
            ("We should um, ship.", "We should ship."),
            ("We should, um ship.", "We should ship."),
            ("Uh we uhm should uhhh go.", "We should go."),
            ("Umm, uhm, uh... send it.", "Send it."),
            ("Well… um… uh, yes!", "Well yes!"),
            ("Well... um... yes?", "Well yes?"),
            ("I think, uh.", "I think."),
            ("Send it, um", "Send it"),
            ("Um? Uh! Um.", "Um? Uh!"),
            ("Um... iPhone and DFlow.", "iPhone and DFlow."),
            ("Um, foo.um is a dotted name.", "foo.um is a dotted name."),
            ("Uh, don't touch uh_name.", "Don't touch uh_name."),
            (
                "Uh, DFlow. Um, send the URL to 王.",
                "DFlow. Send the URL to 王.",
            ),
            (
                "  Um, on Monday.\n\nUh, the rest  is fine.\n",
                "  On Monday.\n\nThe rest  is fine.\n",
            ),
            ("One.  Uh, two.\nuh\nThree.", "One.  Two.\n\nThree."),
            ("嗯，明天见。 Um, send it.", "嗯，明天见。 Send it."),
            (
                "We’ll, uh, use “um” and un café.",
                "We’ll use “um” and un café.",
            ),
            ("Um, uh.", ""),
            ("um", ""),
            ("  Um  ", ""),
            ("um um uh", ""),
            ("Uhm…\nUh.", ""),
            ("Uh. Um. Uhm.", ""),
        ] {
            assert_eq!(remove_fillers(source), expected, "{source:?}");
        }
    }

    #[test]
    fn removes_mixed_pauses_on_both_sides_without_losing_sentence_punctuation() {
        for (source, expected) in [
            ("We should, ... uh.", "We should."),
            ("... ... Uh.", ""),
            ("...  ...  Um, uh.", ""),
            ("Uh, ... ...", ""),
            ("... ... Uh, send it tomorrow.", "Send it tomorrow."),
            ("We should, ... uh, go.", "We should go."),
            ("I said, ... uh ... now.", "I said now."),
            ("Ready... ... uh, go.", "Ready go."),
            ("We, … ... uh ... …, ... ship.", "We ship."),
            ("Um,wait.... uh... OK.", "Wait. OK."),
            ("I can.  ... uh.  Next.", "I can.  Next."),
            ("“Stop!”  ... Uh. ... Um, go.", "“Stop!”  Go."),
            ("One.\n  ... ... Uh, two.", "One.\n  Two."),
            ("Copy, ... uh ... ../dir/.env", "Copy ../dir/.env"),
        ] {
            assert_eq!(remove_fillers(source), expected, "{source:?}");
        }
    }

    #[test]
    fn recognizes_sentence_endings_inside_quotes_and_brackets() {
        for (source, expected) in [
            ("“Stop!”  Um, send it.", "“Stop!”  Send it."),
            ("“Stop!” Uh.", "“Stop!”"),
            ("I said \"Ready?\" Uh, yes.", "I said \"Ready?\" Yes."),
            ("He said \"okay.\"  Um. Yes.", "He said \"okay.\"  Yes."),
            ("A. (Leave!) Uh, thanks.", "A. (Leave!) Thanks."),
            ("Use (“hi!”)  Uh, go.", "Use (“hi!”)  Go."),
            ("【「好了。」】  Uh, go.", "【「好了。」】  Go."),
            ("‘Wait…’ Uh.", "‘Wait…’"),
            ("“Stop!”  Uh, iPhone", "“Stop!”  iPhone"),
            ("“Stop!”  uh, okay", "“Stop!”  okay"),
            ("Say “hello” um, now.", "Say “hello” now."),
        ] {
            assert_eq!(remove_fillers(source), expected, "{source:?}");
        }
    }

    #[test]
    fn protects_matching_backtick_runs_and_paired_quotes() {
        for literal in [
            "Use ``echo uh now``.",
            "Use ``echo `uh` uh now``.",
            "Use ```echo uh now```.",
            "```\n``echo`` uh `now`\n```",
            "````uh, ``` uh, `` uh, ` uh now````",
            "«I, uh, disagree.»",
            "‹I, uh, disagree.›",
            "Try ＂hey uh now＂.",
            "‘I saw James’ car, uh, today.’",
            "‘I can’t, uh, stay.’",
            r#""Use \"quotes\" and, uh, words.""#,
        ] {
            assert_eq!(remove_fillers(literal), literal);
            let input = format!("Uh, {literal} Now, uh, go.");
            assert_eq!(remove_fillers(&input), format!("{literal} Now go."));
        }
        assert_eq!(remove_fillers("«Stop!»  Um, go."), "«Stop!»  Go.");
        assert_eq!(
            remove_fillers("I coordinated with ‘Ann’ and, uh, James."),
            "I coordinated with ‘Ann’ and James."
        );
        assert_eq!(
            remove_fillers("‘Chris’ and, uh, ‘Ann’"),
            "‘Chris’ and ‘Ann’"
        );
    }

    #[test]
    fn preserves_ambiguous_words_quotes_and_technical_text_verbatim() {
        for source in [
            "",
            "   \n\t",
            "un café",
            "the UN",
            "UM, UH, UHM",
            "uh! um? Uh! Um?",
            "um drei Uhr",
            "Das ist um drei Uhr.",
            "Um dia",
            "um livro",
            "say um again",
            "like, you know, er, hmm, mmm, erm",
            "album, summer, umbrellas, um-hum, uh-oh",
            "foo.um, foo.uh, uh.txt, uh.rs, .uh, /um/test, /uh/test, C:\\uh, uh/other",
            "uh_name, _uh, uh2, $uh, @uh, #uh, X-uh, pre-um, ūh, úm, ühm, uhé, éuh, uh\u{301}",
            "Say “um” or ‘uh’ or 'uh' or \"uh\".",
            "“Well, um, I don’t know” and 'I don\\'t uh know'",
            "`uh` and ```\nlet uh = 1;\n```",
            "「uh」『uh』",
            "中文uh中文，嗯，那个。",
            "First  paragraph.\n\n  Second\tparagraph.  ",
        ] {
            assert_eq!(remove_fillers(source), source);
        }
    }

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
