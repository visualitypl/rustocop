//! `Style/RedundantStringEscape` — unnecessary punctuation escapes in strings.
use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct RedundantStringEscape;
impl Cop for RedundantStringEscape {
    fn name(&self) -> &'static str {
        "Style/RedundantStringEscape"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // The existing main preorder dispatch visits this typed owner before
        // its following static fragment. Never infer name boundaries from a
        // last byte: CP932 ソ/マ end in ASCII-looking 0x5c/0x7d.
        let Some(string) = node.as_string_node() else {
            return;
        };
        // Prism represents static parts of strings, regexps, commands and symbols
        // alike as StringNodes. Only the upstream on_str dispatch participates;
        // a dsym's static fragments have no string delimiters upstream.
        let mut opening = string.opening_loc();
        let mut closing = string.closing_loc();
        if opening.is_none() {
            for parent in cx.ancestors() {
                if let Some(s) = parent.as_interpolated_string_node() {
                    opening = s.opening_loc();
                    closing = s.closing_loc();
                } else if let Some(a) = parent.as_array_node() {
                    opening = a.opening_loc();
                    closing = a.closing_loc();
                } else {
                    return;
                }
                if opening.is_some() {
                    break;
                }
            }
        }
        let Some(opening) = opening else {
            return;
        };
        let raw = opening.as_slice();
        let heredoc = raw.starts_with(b"<<");
        let words = raw.starts_with(b"%W") || raw.starts_with(b"%w");
        if raw == b"?" || raw.starts_with(b"%q") || raw.starts_with(b"%w") || raw.ends_with(b"'") {
            return;
        }
        let content = string.content_loc();
        let range = content.start_offset()..content.end_offset();
        let mut chars = file.character_offsets(range.clone()).peekable();
        while let Some(at) = chars.next() {
            if file.bytes[at] != b'\\' {
                continue;
            }
            let Some(next) = chars.next() else {
                break;
            };
            let end = chars.peek().copied().unwrap_or(range.end);
            let escaped = &file.bytes[next..end];
            let b = file.bytes[next];
            let alnum = file.character_alphanumeric(&file.bytes[next..range.end.min(next + 6)]);
            let disables = b == b'#'
                && (matches!(file.bytes.get(end), Some(b'{' | b'$' | b'@'))
                    || file.bytes.get(end..end + 2) == Some(b"\\{"))
                || matches!(b, b'{' | b'$' | b'@')
                    && at >= 2
                    && file.bytes[at - 1] == b'#'
                    && file.bytes[at - 2] != b'\\';
            if b == b'\\'
                || b == b'\n'
                || alnum
                || disables
                || b == b' ' && (words || heredoc)
                || !heredoc
                    && (raw.last() == Some(&b)
                        || closing.as_ref().and_then(|c| c.as_slice().first()) == Some(&b))
            {
                continue;
            }
            let (line, col) = file.line_col(at);
            let correction = cx.corrections_requested().then(|| Correction {
                range: at..next,
                replacement: String::new(),
            });
            out.push(Offense {
                cop: self.name(),
                severity: self.severity(),
                line,
                col,
                end_line: line,
                message: format!(
                    "Redundant escape of {} inside string literal.",
                    String::from_utf8_lossy(escaped)
                ),
                correction,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's style/redundant_string_escape_spec.rb
    //! (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{
        cops::testing::{assert_correction, correction_offenses},
        pipeline::lint_str,
    };
    const WRAPS: [(&str, &str); 6] = [
        ("\"", "\""),
        ("%Q(", ")"),
        ("%Q!", "!"),
        ("%(", ")"),
        ("%W[", "]"),
        ("<<~MYHEREDOC\n", "\nMYHEREDOC"),
    ];
    #[test]
    fn pinned_diagnostics_and_shared_corrections() {
        for (l, r) in WRAPS {
            for (before, after, at, ch) in [
                (r"\##{whatever}", "##{whatever}", 0, '#'),
                (r"\#whatever", "#whatever", 0, '#'),
                (r"#\{whatever\}", r"#\{whatever}", 11, '}'),
                (r"\#\{whatever}", r"\#{whatever}", 2, '{'),
                (r"\#", "#", 0, '#'),
                (r"\'", "'", 0, '\''),
            ] {
                let source = format!("{l}{before}{r}\n");
                let found: Vec<_> = lint_str(&source)
                    .into_iter()
                    .filter(|o| o.cop == RedundantStringEscape.name())
                    .collect();
                assert_eq!(found.len(), 1, "{source}");
                let (line, col) = if l.contains('\n') {
                    (2, at + 1)
                } else {
                    (1, l.len() + at + 1)
                };
                assert_eq!(
                    (found[0].line, found[0].col),
                    (line, col as u32),
                    "{source}"
                );
                assert_eq!(
                    found[0].message,
                    format!("Redundant escape of {ch} inside string literal.")
                );
                assert_correction(&RedundantStringEscape, &source, &format!("{l}{after}{r}\n"));
            }
            if r != "\"" && !l.starts_with("<<") {
                assert_correction(
                    &RedundantStringEscape,
                    &format!("{l}\\\"{r}\n"),
                    &format!("{l}\"{r}\n"),
                );
                assert_correction(
                    &RedundantStringEscape,
                    &format!("{l}#{{\"\\{r}\"}}{r}\n"),
                    &format!("{l}#{{\"{r}\"}}{r}\n"),
                );
            }
        }
        assert_correction(
            &RedundantStringEscape,
            "\"\\'\"\\\n  \"\\'\"\n",
            "\"'\"\\\n  \"'\"\n",
        );
    }
    #[test]
    fn pinned_indented_heredoc_correction_calls() {
        for (before, after) in [
            (r"\##{whatever}", "##{whatever}"),
            (r"\#whatever", "#whatever"),
            (r"\#", "#"),
            (r"\'", "'"),
        ] {
            assert_correction(
                &RedundantStringEscape,
                &format!("<<~MYHEREDOC\n  {before}\nMYHEREDOC\n"),
                &format!("<<~MYHEREDOC\n  {after}\nMYHEREDOC\n"),
            );
        }
    }

    #[test]
    fn common_escaped_delimiters_and_single_quote_lookalikes() {
        for (l, r) in WRAPS
            .into_iter()
            .chain([("'", "'"), ("%q(", ")"), ("%w(", ")")])
            .filter(|(l, _)| !l.starts_with("<<"))
        {
            for content in [format!("\\{r}a\\{r}"), format!("\\{r}#{{my_lvar}}")] {
                let source = format!("{l}{content}{r}\n");
                assert!(
                    correction_offenses(&RedundantStringEscape, &source).is_empty(),
                    "{source}"
                );
            }
        }
        for (l, r) in [
            ("'", "'"),
            ("%q(", ")"),
            ("%w(", ")"),
            ("<<~'MYHEREDOC'\n", "\nMYHEREDOC"),
        ] {
            for content in [r"\#whatever", r"\#", r"\'", r#"\""#, "foo\\!\nbar"] {
                let source = format!("{l}{content}{r}\n");
                assert!(
                    correction_offenses(&RedundantStringEscape, &source).is_empty(),
                    "{source}"
                );
            }
        }
    }

    #[test]
    fn removes_escapes_after_variables_and_control_escapes() {
        for (before, after) in [
            (r#""\#\@foo""#, r##""#@foo""##),
            (r#""\#\$foo""#, r##""#$foo""##),
            (r##""#@name\_""##, r##""#@name_""##),
            (r##""#$name\_""##, r##""#$name_""##),
            (r#""\c\?""#, r#""\c?""#),
            (r#""\M-\C-\?""#, r#""\M-\C-?""#),
            (r##""#{@name}\_""##, r##""#{@name}_""##),
            (r##""#@name!\_""##, r##""#@name!_""##),
            ("%W[a\\\u{b}b]", "%W[a\u{b}b]"),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&RedundantStringEscape, before),
                after,
                "{before}"
            );
        }
    }

    #[test]
    fn symbol_fragments_do_not_receive_string_delimiters() {
        for source in [
            r##":"\##{value}""##,
            r##":"\!#{value}""##,
            r"%I[\##{value}]",
            r"%I[\!#{value}]",
        ] {
            assert!(
                correction_offenses(&RedundantStringEscape, source).is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn common_allowed_escapes_and_noninterpolating_literals() {
        for (l, r) in WRAPS.into_iter().chain([
            ("'", "'"),
            ("%q(", ")"),
            ("%w(", ")"),
            ("<<~'MYHEREDOC'\n", "\nMYHEREDOC"),
        ]) {
            for content in [
                "a",
                r"\\foo\\",
                r"\#$foo",
                r"#\$foo",
                r"\#@foo",
                r"#\@foo",
                r"\#@@foo",
                r"#\@@foo",
                r"\#{my_var}",
                r"#\{my_var}",
                "foo\\\nbar",
                r"foo\n",
                r"\d",
                r"fo\157",
                r"fo\x6f",
                r"fo\u006f",
                r"f\u{006f 006f}",
                r"\cc \C-c",
                r"\M-c",
                r"\M-\C-c \M-\cc \c\M-c",
                r"\c? \C-?",
            ] {
                let source = format!("{l}{content}{r}\n");
                assert!(
                    correction_offenses(&RedundantStringEscape, &source).is_empty(),
                    "{source}"
                );
            }
        }
        for source in [
            r"/\#/",
            r"%x{\#}",
            "?a",
            r"?\n",
            r#""\"""#,
            r##":"\"#{value}""##,
            r#""\\\\ \\'foo\\' \\\\""#,
            "%W[foo\\  bar\\  baz]",
            "%w[foo\\  bar\\  baz]",
            "<<~X\n\\ text\nX\n",
            "<<~X\n#{foo.gsub(/[a-z]+/, '\\\"')}\nX\n",
            "<<~X\n#{\n<<~'Y'\n\\#\nY\n}\nX\n",
        ] {
            assert!(
                correction_offenses(&RedundantStringEscape, source).is_empty(),
                "{source}"
            );
        }
    }
}
