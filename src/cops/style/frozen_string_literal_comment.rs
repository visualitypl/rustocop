//! `Style/FrozenStringLiteralComment` — the `# frozen_string_literal:`
//! magic comment among the comment lines before a file's first token.
//!
//! Ships **off by default**: Ruby 3.4's chilled strings move
//! this to the runtime. Enable it in `rustocop.toml` to get RuboCop's
//! `EnforcedStyle`: `always` (the default) wants the comment, set to `true`
//! or `false`; `always_true` wants it set to `true`; `never` wants none.
//! Files with no tokens at all are accepted. As in RuboCop, the magic
//! comment may be written Emacs-style (`# -*- frozen_string_literal: true
//! -*-`), is case-insensitive, and accepts `-` for `_`. A missing comment is
//! reported at the start of the file, a comment to change or remove where
//! it is.

use crate::{
    cops::{
        Cop,
        settings::{self, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Style {
    #[default]
    Always,
    AlwaysTrue,
    Never,
}

/// The `Style/FrozenStringLiteralComment` cop.
#[derive(Default)]
pub struct FrozenStringLiteralComment {
    style: Style,
}

impl Cop for FrozenStringLiteralComment {
    fn name(&self) -> &'static str {
        "Style/FrozenStringLiteralComment"
    }

    fn settings(&self) -> &'static [Setting] {
        const ENFORCED_STYLE: Setting = Setting {
            name: "enforced_style",
            kind: settings::Kind::Choice(&["always", "always_true", "never"]),
        };
        &[ENFORCED_STYLE]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        let style = match values.choice("enforced_style") {
            Some("always_true") => Style::AlwaysTrue,
            Some("never") => Style::Never,
            Some(_) => Style::Always,
            None => self.style,
        };
        Some(Box::new(FrozenStringLiteralComment { style }))
    }

    fn unsafe_fixes(&self) -> bool {
        true
    }

    fn default_enabled(&self) -> bool {
        false
    }

    fn check_source(&self, file: &SourceFile, out: &mut Vec<Offense>) {
        let Some(leading_lines) = leading_comment_lines(file) else {
            return;
        };
        // The `frozen_string_literal` values of the leading comment lines.
        let values: Vec<&[u8]> = (1..=leading_lines)
            .filter_map(|line| {
                let text = file.line_text(line);
                let text = if line == 1 {
                    text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(text)
                } else {
                    text
                };
                frozen_string_literal_value(text)
            })
            .collect();
        // `frozen_string_literal_comment_exists?`
        let exists = values.iter().any(|value| {
            value.eq_ignore_ascii_case(b"true") || value.eq_ignore_ascii_case(b"false")
        });
        let missing = |message: &str| Offense {
            correction: Some(insert_comment(file)),
            cop: self.name(),
            severity: self.severity(),
            message: message.to_string(),
            line: 1,
            end_line: 1,
            col: 1,
        };
        match self.style {
            Style::Always if !exists => out.push(missing("Missing frozen string literal comment.")),
            Style::Always => {}
            Style::AlwaysTrue => match values.first() {
                None => out.push(missing(
                    "Missing magic comment `# frozen_string_literal: true`.",
                )),
                Some(value) if value.eq_ignore_ascii_case(b"true") => {}
                Some(_) => {
                    let Some(comment) = specified_comment(file) else {
                        return;
                    };
                    // `enable_comment`: the comment's whole line becomes the
                    // comment in its own format, set to `true`.
                    let line = file.line_of(comment.start);
                    let start = file.line_start(line);
                    let text = &file.bytes[comment.clone()];
                    let replacement = if emacs_tokens(text).is_some() {
                        "# -*- frozen_string_literal: true -*-"
                    } else {
                        "# frozen_string_literal: true"
                    };
                    out.push(comment_offense(
                        self,
                        file,
                        &comment,
                        "Frozen string literal comment must be set to `true`.",
                        Correction {
                            range: start..start + file.line_text(line).len(),
                            replacement: replacement.into(),
                        },
                    ));
                }
            },
            Style::Never if exists => {
                let Some(comment) = specified_comment(file) else {
                    return;
                };
                // `range_with_surrounding_space(side: :right)`: spaces and
                // tabs, then line breaks.
                let bytes = &file.bytes;
                let mut end = comment.end;
                while matches!(bytes.get(end), Some(b' ' | b'\t')) {
                    end += 1;
                }
                loop {
                    if bytes.get(end) == Some(&b'\n') {
                        end += 1;
                    } else if bytes.get(end..end + 2) == Some(b"\r\n") {
                        end += 2;
                    } else {
                        break;
                    }
                }
                out.push(comment_offense(
                    self,
                    file,
                    &comment,
                    "Unnecessary frozen string literal comment.",
                    Correction {
                        range: comment.start..end,
                        replacement: String::new(),
                    },
                ));
            }
            Style::Never => {}
        }
    }
}

/// An offense on a comment.
fn comment_offense(
    cop: &FrozenStringLiteralComment,
    file: &SourceFile,
    comment: &std::ops::Range<usize>,
    message: &str,
    correction: Correction,
) -> Offense {
    let (line, col) = file.line_col(comment.start);
    Offense {
        correction: Some(correction),
        cop: cop.name(),
        severity: cop.severity(),
        message: message.to_string(),
        line,
        col,
        end_line: file.line_of(comment.end.saturating_sub(1).max(comment.start)),
    }
}

/// RuboCop's `frozen_string_literal_comment`: the first comment of the file
/// that sets `frozen_string_literal` to any value.
fn specified_comment(file: &SourceFile) -> Option<std::ops::Range<usize>> {
    file.comments()
        .iter()
        .find(|comment| frozen_string_literal_value(&file.bytes[(*comment).clone()]).is_some())
        .cloned()
}

/// How many lines precede the line of the first token that is not a
/// comment (all of them when there is none). `None` for a file with no
/// tokens at all, comments included.
/// Upstream's `insert_comment`: on a line of its own after a leading shebang
/// and/or encoding comment, else at the top.
fn insert_comment(file: &SourceFile) -> crate::offense::Correction {
    use crate::cops::lint::magic_comment_header::{first_code_offset, parse};
    let bytes = &file.bytes;
    let comments = file.comments();
    let code = first_code_offset(file);
    let token = |index: usize| {
        comments
            .get(index)
            .filter(|c| code.is_none_or(|o| c.start < o))
    };
    let mut special = None;
    let mut next = 0;
    if let Some(first) = token(0)
        && bytes[first.clone()].starts_with(b"#!")
    {
        special = Some(first);
        next = 1;
    }
    if let Some(comment) = token(next)
        && parse(file, &bytes[comment.clone()]).encoding.is_some()
    {
        special = Some(comment);
    }
    match special {
        Some(comment) => {
            let line = file.line_of(comment.start);
            let mut end = if (line as usize) < file.line_count() {
                file.line_start(line + 1)
            } else {
                bytes.len()
            };
            if end > comment.start && bytes.get(end - 1) == Some(&b'\n') {
                end -= 1;
                if bytes.get(end.wrapping_sub(1)) == Some(&b'\r') {
                    end -= 1;
                }
            }
            crate::offense::Correction {
                range: end..end,
                replacement: "\n# frozen_string_literal: true".into(),
            }
        }
        None => {
            let at = if bytes.starts_with(b"\xEF\xBB\xBF") {
                3
            } else {
                0
            };
            crate::offense::Correction {
                range: at..at,
                replacement: "# frozen_string_literal: true\n".into(),
            }
        }
    }
}

fn leading_comment_lines(file: &SourceFile) -> Option<u32> {
    let bytes = &file.bytes;
    let comments = file.comments();
    let mut next_comment = 0;
    let mut offset = if bytes.starts_with(b"\xEF\xBB\xBF") {
        3
    } else {
        0
    };
    while offset < bytes.len() {
        while comments
            .get(next_comment)
            .is_some_and(|comment| comment.end <= offset)
        {
            next_comment += 1;
        }
        if let Some(comment) = comments.get(next_comment)
            && comment.start <= offset
        {
            offset = comment.end;
            continue;
        }
        match bytes[offset] {
            b' ' | b'\t' | b'\n' | b'\r' | b'\x0b' | b'\x0c' => offset += 1,
            b'\\' if matches!(bytes.get(offset + 1), Some(b'\n')) => offset += 2,
            b'\\' if bytes.get(offset + 1..offset + 3) == Some(b"\r\n") => offset += 3,
            _ => {
                let line = file.line_of(offset);
                // `__END__` ends the code (and RuboCop's lines) without a token.
                let data = file.line_start(line) == offset && file.line_text(line) == b"__END__";
                if !data {
                    return Some(line - 1);
                }
                return (next_comment > 0).then_some(line - 1);
            }
        }
    }
    if comments.is_empty() {
        None
    } else {
        Some(file.line_count() as u32)
    }
}

/// The value that a magic comment line gives `frozen_string_literal`
/// (RuboCop's `MagicComment#frozen_string_literal`, before it reads `true`
/// and `false`), if it sets it.
fn frozen_string_literal_value(line: &[u8]) -> Option<&[u8]> {
    if let Some(tokens) = emacs_tokens(line) {
        tokens
            .split(|&byte| byte == b';')
            .find_map(|token| emacs_value(trim(token)))
    } else if is_vim_comment(line) {
        // Vim modelines cannot set `frozen_string_literal`.
        None
    } else {
        simple_value(line)
    }
}

/// The text between the first `-*-` and the last `-*-` of an Emacs-style
/// magic comment line.
fn emacs_tokens(line: &[u8]) -> Option<&[u8]> {
    const MARK: &[u8] = b"-*-";
    let start = memchr::memmem::find(line, MARK)? + MARK.len();
    let end = memchr::memmem::rfind(&line[start..], MARK)? + start;
    // `-*-(.+)-*-`: at least one byte between the marks.
    (end > start).then(|| &line[start..end])
}

/// The value of an Emacs-style `frozen_string_literal: value` token
/// (`\Afrozen[_-]string[_-]literal\s*:\s*TOKEN\z`, case-sensitive key).
fn emacs_value(token: &[u8]) -> Option<&[u8]> {
    let rest = strip_keyword(token, false)?;
    let rest = trim_start(rest).strip_prefix(b":")?;
    let value = trim_start(rest);
    is_token(value).then_some(value)
}

/// `#\s*vim:\s*.+` anywhere in the line.
fn is_vim_comment(line: &[u8]) -> bool {
    line.iter().enumerate().any(|(index, &byte)| {
        if byte != b'#' {
            return false;
        }
        let rest = trim_start(&line[index + 1..]);
        rest.strip_prefix(b"vim:")
            .is_some_and(|rest| !trim_start(rest).is_empty())
    })
}

/// The value of a plain `# frozen_string_literal: value` comment
/// (`\A\s*#\s*frozen[_-]string[_-]literal:\s*TOKEN\s*\z`, case-insensitive).
fn simple_value(line: &[u8]) -> Option<&[u8]> {
    let rest = trim_start(line).strip_prefix(b"#")?;
    let rest = strip_keyword(trim_start(rest), true)?;
    let value = trim(rest.strip_prefix(b":")?);
    is_token(value).then_some(value)
}

/// `rest` after a leading `frozen[_-]string[_-]literal`.
fn strip_keyword(text: &[u8], ignore_case: bool) -> Option<&[u8]> {
    const WORDS: [&[u8]; 3] = [b"frozen", b"string", b"literal"];
    let mut rest = text;
    for (index, word) in WORDS.iter().enumerate() {
        if index > 0 {
            rest = rest
                .strip_prefix(b"_")
                .or_else(|| rest.strip_prefix(b"-"))?;
        }
        let head = rest.get(..word.len())?;
        let matches = if ignore_case {
            head.eq_ignore_ascii_case(word)
        } else {
            head == *word
        };
        if !matches {
            return None;
        }
        rest = &rest[word.len()..];
    }
    Some(rest)
}

/// RuboCop's magic comment value token: `[[:alnum:]\-_]+`.
fn is_token(value: &[u8]) -> bool {
    !value.is_empty()
        && String::from_utf8_lossy(value)
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
}

/// Ruby's `\s`: space, tab, line feed, carriage return, form feed, vertical tab.
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b'\x0b')
}

fn trim_start(text: &[u8]) -> &[u8] {
    let start = text
        .iter()
        .position(|&byte| !is_space(byte))
        .unwrap_or(text.len());
    &text[start..]
}

fn trim(text: &[u8]) -> &[u8] {
    let text = trim_start(text);
    let end = text
        .iter()
        .rposition(|&byte| !is_space(byte) && byte != 0)
        .map_or(0, |index| index + 1);
    &text[..end]
}

#[cfg(test)]
mod tests {
    //! Offense and no-offense examples are ported from RuboCop's
    //! `spec/rubocop/cop/style/frozen_string_literal_comment_spec.rb`
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov), for the
    //! `always` style.

    use super::*;
    use crate::pipeline::{lint_str, lint_str_with};

    fn offenses(source: &str) -> Vec<(u32, u32)> {
        lint_str_with(&[&FrozenStringLiteralComment::default()], source)
            .iter()
            .map(|o| (o.line, o.col))
            .collect()
    }

    fn assert_flags(source: &str) {
        assert_eq!(offenses(source), [(1, 1)], "should flag {source:?}");
    }

    fn assert_accepts(source: &str) {
        assert!(offenses(source).is_empty(), "should accept {source:?}");
    }

    #[test]
    fn is_off_by_default() {
        assert!(!FrozenStringLiteralComment::default().default_enabled());
        assert!(
            lint_str("puts 1\n")
                .iter()
                .all(|o| o.cop != "Style/FrozenStringLiteralComment")
        );
    }

    #[test]
    fn flags_missing_comment_with_message() {
        let found = lint_str_with(&[&FrozenStringLiteralComment::default()], "puts 1\n");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (1, 1));
        assert_eq!(found[0].message, "Missing frozen string literal comment.");
        assert_eq!(found[0].cop, "Style/FrozenStringLiteralComment");
        assert!(!FrozenStringLiteralComment::default().safe_fixes());
        let requested = crate::cops::testing::correction_offenses(
            &FrozenStringLiteralComment::default(),
            "puts 1\n",
        );
        assert_eq!(requested.len(), 1);
        assert!(requested[0].correction.is_some());
    }

    #[test]
    fn accepts_sources_without_tokens() {
        assert_accepts("");
        assert_accepts(" ");
        assert_accepts("\n\n");
        assert_accepts("__END__\n");
        assert_accepts("\n__END__\nputs 1\n");
    }

    #[test]
    fn stops_at_the_data_section() {
        assert_flags("# c\n__END__\n# frozen_string_literal: true\n");
        assert_flags("x\n__END__\n");
    }

    #[test]
    fn accepts_rubocop_spec_examples() {
        for source in [
            "# frozen_string_literal: true\nputs 1\n",
            "# frozen_string_literal: false\nputs 1\n",
            "#!/usr/bin/env ruby\n# frozen_string_literal: true\nputs 1\n",
            "#!/usr/bin/env ruby\n# frozen_string_literal: false\nputs 1\n",
            "# encoding: utf-8\n# frozen_string_literal: true\nputs 1\n",
            "# encoding: utf-8\n# frozen_string_literal: false\nputs 1\n",
            "#!/usr/bin/env ruby\n# encoding: utf-8\n# frozen_string_literal: true\nputs 1\n",
            "#!/usr/bin/env ruby\n\n# encoding: utf-8\n\n# frozen_string_literal: true\nputs 1\n",
            "#!/usr/bin/env ruby\n# encoding: utf-8\n# frozen_string_literal: false\nputs 1\n",
            "#!/usr/bin/env ruby\n# frozen_string_literal: true\n# encoding: utf-8\nputs 1\n",
            "#!/usr/bin/env ruby\n# frozen_string_literal: false\n# encoding: utf-8\nputs 1\n",
            "#!/usr/bin/env ruby\n# -*- encoding: UTF-8; frozen_string_literal: true -*-\n\
             # encoding: utf-8\nputs 1\n",
            "#!/usr/bin/env ruby\n# encoding: utf-8\n#\n# These are more comments\n\
             # frozen_string_literal: false\nputs 1\n",
        ] {
            assert_accepts(source);
        }
    }

    #[test]
    fn accepts_any_case_of_true_and_false() {
        for value in ["TRUE", "FALSE", "True", "False", "truE", "falsE"] {
            assert_accepts(&format!("# frozen_string_literal: {value}\nputs 1\n"));
        }
    }

    #[test]
    fn flags_rubocop_spec_examples() {
        for source in [
            "# frozen_string_literal: token\nputs 1\n",
            "puts 1\n",
            "#!/usr/bin/env ruby\nputs 1\n",
            "#!/usr/bin/env ruby\n",
            "# encoding: utf-8\nputs 1\n",
            "# encoding: BINARY\nputs 1\n",
            "# -*- coding: binary -*-\nputs 1\n",
            "# encoding: utf-8\n\nputs 1\n",
            "#!/usr/bin/env ruby\n# encoding: utf-8\nputs 1\n",
            "#!/usr/bin/env ruby\n# encoding: utf-8\n\nputs 1\n",
            "# encoding: utf-8\n\nputs 1\n# frozen_string_literal: true\n",
            "\nputs 1\n",
        ] {
            assert_flags(source);
        }
    }

    #[test]
    fn accepts_spelling_variants() {
        for source in [
            "# Frozen-String-Literal: true\nputs 1\n",
            "#frozen_string_literal:true\nputs 1\n",
            "  # frozen_string_literal: true  \nputs 1\n",
            "# frozen_string_literal: true\r\nputs 1\r\n",
            "# -*- frozen_string_literal: true -*-\nputs 1\n",
            "# -*- mode: ruby; frozen-string-literal : false -*-\nputs 1\n",
            "=begin\n=end\n# frozen_string_literal: true\nputs 1\n",
            "\u{feff}# frozen_string_literal: true\nputs 1\n",
            "# frozen_string_literal: true\n",
            "# frozen_string_literal: true\n__END__\n",
        ] {
            assert_accepts(source);
        }
    }

    #[test]
    fn flags_lookalikes() {
        for source in [
            // Comments after the first token do not count.
            "puts 1 # frozen_string_literal: true\n",
            "x = 1\n# frozen_string_literal: true\n",
            // Not a magic comment.
            "# frozen_string_literal: yes\nputs 1\n",
            "# frozen_string_literal: true, really\nputs 1\n",
            "# frozen_string_literal = true\nputs 1\n",
            "# frozen_string_literals: true\nputs 1\n",
            "# frozen_string_literal : true\nputs 1\n",
            "# -*- Frozen_String_Literal: true -*-\nputs 1\n",
            "# vim: ft=ruby # frozen_string_literal: true\nputs 1\n",
            "# the frozen_string_literal: true comment\nputs 1\n",
        ] {
            assert_flags(source);
        }
    }

    #[test]
    fn honors_directives() {
        assert!(
            lint_str_with(
                &[&FrozenStringLiteralComment::default()],
                "# rubocop:disable Style/FrozenStringLiteralComment\nputs 1\n"
            )
            .is_empty()
        );
    }

    fn styled(style: Style, source: &str) -> Vec<(u32, u32, String)> {
        lint_str_with(&[&FrozenStringLiteralComment { style }], source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn always_true_wants_the_comment_set_to_true() {
        let style = Style::AlwaysTrue;
        assert!(styled(style, "# frozen_string_literal: true\nputs 1\n").is_empty());
        assert!(styled(style, "# Frozen-String-Literal: TRUE\nputs 1\n").is_empty());
        assert_eq!(
            styled(style, "puts 1\n"),
            [(
                1,
                1,
                "Missing magic comment `# frozen_string_literal: true`.".into()
            )]
        );
        let disabled = "Frozen string literal comment must be set to `true`.".to_string();
        assert_eq!(
            styled(
                style,
                "# encoding: utf-8\n# frozen_string_literal: false\nputs 1\n"
            ),
            [(2, 1, disabled.clone())]
        );
        assert_eq!(
            styled(style, "# frozen_string_literal: maybe\nputs 1\n"),
            [(1, 1, disabled)]
        );
        let cop = FrozenStringLiteralComment { style };
        crate::cops::testing::assert_correction(
            &cop,
            "  # frozen_string_literal: false\nputs 1\n",
            "# frozen_string_literal: true\nputs 1\n",
        );
        crate::cops::testing::assert_correction(
            &cop,
            "# -*- encoding: utf-8; frozen_string_literal: false -*-\nputs 1\n",
            "# -*- frozen_string_literal: true -*-\nputs 1\n",
        );
        crate::cops::testing::assert_correction(
            &cop,
            "#!/usr/bin/env ruby\nputs 1\n",
            "#!/usr/bin/env ruby\n# frozen_string_literal: true\nputs 1\n",
        );
    }

    #[test]
    fn never_removes_the_comment() {
        let style = Style::Never;
        assert!(styled(style, "puts 1\n").is_empty());
        assert!(styled(style, "# frozen_string_literal: maybe\nputs 1\n").is_empty());
        let unnecessary = "Unnecessary frozen string literal comment.".to_string();
        assert_eq!(
            styled(style, "# frozen_string_literal: false\nputs 1\n"),
            [(1, 1, unnecessary.clone())]
        );
        assert_eq!(
            styled(
                style,
                "#!/usr/bin/env ruby\n# frozen_string_literal: true\nputs 1\n"
            ),
            [(2, 1, unnecessary)]
        );
        let cop = FrozenStringLiteralComment { style };
        crate::cops::testing::assert_correction(
            &cop,
            "# frozen_string_literal: true  \n\n\nputs 1\n",
            "puts 1\n",
        );
        crate::cops::testing::assert_correction(
            &cop,
            "# a\n# frozen_string_literal: true\n# b\nputs 1\n",
            "# a\n# b\nputs 1\n",
        );
    }
}
