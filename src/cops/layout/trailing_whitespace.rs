//! `Layout/TrailingWhitespace` — blanks at the end of a line, also inside
//! heredoc bodies unless `allow_in_heredoc` (RuboCop's `AllowInHeredoc`,
//! false by default) is set.

use std::ops::Range;

use ruby_prism::Node;

use super::heredoc::indent_level;
use crate::{
    cops::{
        Cop, NodeContext,
        naming::heredoc::Heredoc,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct TrailingWhitespace {
    allow_in_heredoc: bool,
}

impl Cop for TrailingWhitespace {
    fn name(&self) -> &'static str {
        "Layout/TrailingWhitespace"
    }

    fn settings(&self) -> &'static [Setting] {
        const ALLOW_IN_HEREDOC: Setting = Setting {
            name: "allow_in_heredoc",
            kind: Kind::Flag,
        };
        &[ALLOW_IN_HEREDOC]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(TrailingWhitespace {
            allow_in_heredoc: values
                .flag("allow_in_heredoc")
                .unwrap_or(self.allow_in_heredoc),
        }))
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_program_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // One line scan per file, never one scan per AST node.
        if node.as_program_node().is_none() {
            return;
        }
        let heredocs = if cx.corrections_requested() || self.allow_in_heredoc {
            heredocs(node, file)
        } else {
            Vec::new()
        };
        // `find_heredoc`: the lines of a heredoc's body, up to its terminator.
        let find = |line: u32| heredocs.iter().find(|h| h.lines.contains(&line));
        for line in 1..=file.code_line_count() as u32 {
            let text = file.line_text(line);
            let start = trailing_start(text, file.encoding());
            if start == text.len() || (self.allow_in_heredoc && find(line).is_some()) {
                continue;
            }
            let range = file.line_start(line) + start..file.line_start(line) + text.len();
            let (_, col) = file.line_col(range.start);
            out.push(Offense {
                correction: cx
                    .corrections_requested()
                    .then(|| correction(file, range, find(line)))
                    .flatten(),
                cop: self.name(),
                severity: self.severity(),
                message: "Trailing whitespace detected.".into(),
                line,
                end_line: line,
                col,
            });
        }
    }
}

/// A heredoc's body, the lines it takes and whether it is static (`<<~'X'`).
struct Body {
    text: Range<usize>,
    lines: Range<u32>,
    stat: bool,
}

/// `extract_heredocs`: the heredocs, outer before inner.
fn heredocs(root: &Node<'_>, file: &SourceFile) -> Vec<Body> {
    struct Found<'f>(Vec<Body>, &'f SourceFile);
    impl<'pr> crate::cops::walk::NodeVisitor<'pr> for Found<'_> {
        fn enter(&mut self, node: Node<'pr>) {
            if let Some(heredoc) = Heredoc::of(&node, self.1) {
                self.0.push(Body {
                    lines: self.1.line_of(heredoc.body.start)..self.1.line_of(heredoc.body.end),
                    text: heredoc.body,
                    stat: heredoc.opening.as_slice().ends_with(b"'"),
                });
            }
        }
    }
    let mut found = Found(Vec::new(), file);
    crate::cops::walk::walk(&mut found, root);
    found.0
}

/// RuboCop's corrector: remove the blanks, except inside a heredoc body.
fn correction(
    file: &SourceFile,
    range: Range<usize>,
    heredoc: Option<&Body>,
) -> Option<Correction> {
    let remove = |range| {
        Some(Correction {
            range,
            replacement: String::new(),
        })
    };
    let Some(heredoc) = heredoc else {
        return remove(range);
    };
    let level = indent_level(&file.bytes[heredoc.text.clone()]);
    let rest = &file.bytes[range.end..];
    let whitespace_only = file.bytes[..range.start].ends_with(b"\n")
        && (rest.starts_with(b"\n") || rest.starts_with(b"\r\n"));
    // The first blank past the indentation, if any.
    let extra = file.character_offsets(range.clone()).nth(level);
    let start = match extra {
        None if whitespace_only => return remove(range),
        Some(extra) if whitespace_only => extra,
        _ => range.start,
    };
    if heredoc.stat {
        return None;
    }
    Some(Correction {
        replacement: format!(
            "#{{'{}'}}",
            std::str::from_utf8(&file.bytes[start..range.end]).ok()?
        ),
        range: start..range.end,
    })
}

// Ruby/Onigmo's [[:blank:]], not Rust's broader Unicode whitespace class.
fn blank(c: char) -> bool {
    matches!(
        c,
        '\t' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
    )
}

fn trailing_start(text: &[u8], encoding: crate::source::SourceEncoding) -> usize {
    use crate::source::SourceEncoding;

    if encoding == SourceEncoding::Utf8 {
        // Decode only the suffix: CESU-8 may have surrogate bytes earlier in
        // the line, but all of Onigmo's blanks have the same bytes as UTF-8.
        let mut end = text.len();
        while end > 0 {
            let mut start = end - 1;
            while start > 0 && text[start] & 0xc0 == 0x80 {
                start -= 1;
            }
            let Ok(character) = std::str::from_utf8(&text[start..end]) else {
                break;
            };
            if !character.chars().next().is_some_and(blank) {
                break;
            }
            end = start;
        }
        return end;
    }
    text.iter()
        .rposition(|&b| {
            !matches!(b, b' ' | b'\t') && encoding != SourceEncoding::SingleByteBlank(b)
        })
        .map_or(0, |i| i + 1)
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's `spec/rubocop/cop/layout/trailing_whitespace_spec.rb`
    //! at 97f30c4 (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};

    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Layout/TrailingWhitespace")
            .collect()
    }

    #[test]
    fn pinned_code_and_blank_lines() {
        for (source, col) in [
            ("x = 0 \n", 6),
            ("  \n", 1),
            ("x = 0\t\n", 6),
            ("x = :a\u{3000}\n", 7),
            ("# comment \n", 10),
        ] {
            let found = offenses(source);
            assert_eq!(found.len(), 1, "{source:?}");
            assert_eq!(
                (found[0].line, found[0].end_line, found[0].col),
                (1, 1, col)
            );
            assert_eq!(found[0].message, "Trailing whitespace detected.");
            assert_eq!(found[0].severity, crate::offense::Severity::Convention);
        }
    }

    #[test]
    fn pinned_removals() {
        for (before, after) in [
            ("x = 0 \n", "x = 0\n"),
            ("  \n", "\n"),
            ("x = 0\t\n", "x = 0\n"),
            ("# comment \n", "# comment\n"),
        ] {
            assert_correction(&TrailingWhitespace::default(), before, after);
        }
    }

    #[test]
    fn encoding_line_endings_and_no_final_newline() {
        for (before, after, positions) in [
            (
                "\u{feff}é = 1 \t\r\n# 日本語 \n \t\r\nlast \t",
                "\u{feff}é = 1\r\n# 日本語\n\r\nlast",
                vec![(1, 6), (2, 6), (3, 1), (4, 5)],
            ),
            ("\u{feff} \t", "\u{feff}", vec![(1, 1)]),
        ] {
            assert_eq!(
                offenses(before)
                    .iter()
                    .map(|o| (o.line, o.col))
                    .collect::<Vec<_>>(),
                positions
            );
            assert_correction(&TrailingWhitespace::default(), before, after);
        }
    }

    #[test]
    fn pinned_blank_character_set() {
        for c in [
            '\t', ' ', '\u{a0}', '\u{1680}', '\u{2000}', '\u{2001}', '\u{2002}', '\u{2003}',
            '\u{2004}', '\u{2005}', '\u{2006}', '\u{2007}', '\u{2008}', '\u{2009}', '\u{200a}',
            '\u{202f}', '\u{205f}', '\u{3000}',
        ] {
            let source = format!("# é{c}\n");
            let found = offenses(&source);
            assert_eq!(found.len(), 1, "{c:?}");
            assert_eq!((found[0].line, found[0].col), (1, 4));
            assert_correction(&TrailingWhitespace::default(), &source, "# é\n");
        }
        for c in [
            '\u{b}', '\u{c}', '\u{85}', '\u{200b}', '\u{2028}', '\u{2029}', '\u{feff}',
        ] {
            assert!(offenses(&format!("# comment{c}\n")).is_empty(), "{c:?}");
        }
    }

    #[test]
    fn encoded_blanks_keep_original_byte_offsets() {
        for (encoding, prefix, suffix, blank) in [
            (
                "ASCII-8BIT",
                b"# comment".as_slice(),
                b"\xe3\x80\x80".as_slice(),
                false,
            ),
            (
                "ISO-8859-1",
                b"# comment".as_slice(),
                b"\xa0".as_slice(),
                true,
            ),
            ("CP1252", b"# comment".as_slice(), b"\xa0".as_slice(), true),
            ("CP1251", b"# comment".as_slice(), b"\xa0".as_slice(), false),
            ("KOI8-R", b"# comment".as_slice(), b"\x9a".as_slice(), true),
            (
                "Shift_JIS",
                b"# comment".as_slice(),
                b"\x81\x40".as_slice(),
                false,
            ),
            (
                "UTF8-DoCoMo",
                b"# comment".as_slice(),
                b"\xe3\x80\x80".as_slice(),
                true,
            ),
            (
                "CESU-8",
                b"# \xed\xa0\xbd\xed\xb8\x80".as_slice(),
                b"\xc2\xa0".as_slice(),
                true,
            ),
        ] {
            let source = [
                format!("# coding: {encoding}\n").as_bytes(),
                prefix,
                suffix,
                b"\n",
            ]
            .concat();
            let file = SourceFile::new("test.rb".into(), source);
            let parsed = ruby_prism::parse(&file.bytes);
            assert_eq!(parsed.errors().count(), 0, "{encoding}");
            file.record_encoding(&parsed);
            assert_eq!(
                trailing_start(file.line_text(2), file.encoding()),
                prefix.len() + if blank { 0 } else { suffix.len() },
                "{encoding}"
            );
        }
    }

    #[test]
    fn both_directive_prefixes_suppress_detection_and_fixes() {
        for prefix in ["rustocop", "rubocop"] {
            for target in [
                "Layout/TrailingWhitespace",
                "TrailingWhitespace",
                "Layout",
                "all",
            ] {
                let before = format!(
                    "# {prefix}:disable {target} \nx = 0 \n# {prefix}:enable {target}\ny = 0 # {prefix}:disable {target} \n# {prefix}:disable-next {target}\nx = 0 \nz = 0 \n"
                );
                let after = before.strip_suffix(" \n").unwrap().to_owned() + "\n";
                let found = offenses(&before);
                assert_eq!(found.len(), 1, "{before}");
                assert_eq!((found[0].line, found[0].col), (7, 6));
                assert_correction(&TrailingWhitespace::default(), &before, &after);
            }
        }
    }

    #[test]
    fn clean_lookalikes() {
        for source in [
            "",
            "x = 0",
            "x = 0\n",
            "# comment\n",
            "\n",
            "x = ' ' \n".trim_end(),
            "x = 0\r\n",
        ] {
            assert!(offenses(source).is_empty(), "{source:?}");
        }
    }

    #[test]
    fn heredoc_that_starts_with_an_interpolation_keeps_its_value() {
        for (before, after) in [
            (
                "x = 1\nputs(<<~TEXT)\n  #{x}\n  \n  Bye\nTEXT\n",
                "x = 1\nputs(<<~TEXT)\n  #{x}\n\n  Bye\nTEXT\n",
            ),
            (
                "x = 1\nputs(<<~TEXT)\n  #{x}\n     \n  Bye \nTEXT\n",
                "x = 1\nputs(<<~TEXT)\n  #{x}\n  #{'   '}\n  Bye#{' '}\nTEXT\n",
            ),
            (
                "puts(<<~`X`)\n  #{1}\n  \nX\n",
                "puts(<<~`X`)\n  #{1}\n\nX\n",
            ),
        ] {
            assert_correction(&TrailingWhitespace::default(), before, after);
        }
        // Layout/HeredocIndentation pads the blank line, this cop clears it.
        let fixed = crate::cops::testing::fix_all_until_stable(
            &[
                &crate::cops::layout::HeredocIndentation,
                &TrailingWhitespace::default(),
            ],
            "def shell(sh)\n  <<-EOS\n#{sh}\n\necho hi\n  EOS\nend\n",
        );
        assert_eq!(
            fixed,
            "def shell(sh)\n  <<~EOS\n    #{sh}\n\n    echo hi\n  EOS\nend\n"
        );
    }

    #[test]
    fn allow_in_heredoc_skips_heredoc_bodies() {
        let cop = TrailingWhitespace {
            allow_in_heredoc: true,
        };
        let found = |source: &str| -> Vec<u32> {
            crate::pipeline::lint_str_with(&[&cop], source)
                .into_iter()
                .map(|o| o.line)
                .collect()
        };
        assert_eq!(found("x = <<~RUBY \n  a \n  b\t\nRUBY\n"), [1]);
        assert_eq!(found("x = 0 \n"), [1]);
    }
}
