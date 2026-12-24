//! `Lint/Syntax`: the errors of a file that does not parse, the only offenses
//! it gets.

use std::collections::HashSet;

use crate::{
    cops::Cop,
    offense::{GlobalOffense, Offense, Severity},
    source::{ParseDiagnostic, SourceFile},
};

/// The cop's name.
pub const NAME: &str = "Lint/Syntax";

/// The cop runs on every file, whatever the selection, configuration and
/// directives say, so it is no part of the ordinary dispatch: see [`offenses`].
pub struct Syntax;

impl Cop for Syntax {
    fn name(&self) -> &'static str {
        NAME
    }

    fn wants_node(&self, _node: &ruby_prism::Node<'_>) -> bool {
        false
    }
}

/// The offenses of a file that does not parse, none for one that does. An
/// encoding error concerns the whole file. `--editor-mode` leaves out the
/// parser's version.
pub fn offenses(file: &SourceFile, editor_mode: bool) -> (Vec<Offense>, Vec<GlobalOffense>) {
    if let Some(message) = &file.diagnostics().buffer_error {
        let offense = GlobalOffense {
            cop: NAME,
            severity: Severity::Fatal,
            message: message.clone(),
        };
        return (Vec::new(), vec![offense]);
    }
    let errors = errors(file, |bytes| file.encoded_character_width(bytes));
    let starts = file.line_cols(errors.iter().map(|error| error.range.start));
    let mut offenses: Vec<Offense> = errors
        .iter()
        .zip(starts)
        .map(|(error, (line, col))| Offense {
            correction: None,
            cop: NAME,
            severity: Severity::Fatal,
            message: if editor_mode {
                error.message.clone()
            } else {
                format!(
                    "{}\n(Using Ruby {} parser; configure using `TargetRubyVersion` parameter, \
                     under `AllCops`)",
                    error.message,
                    file.ruby_version()
                )
            },
            line,
            // The line after a newline that the range ends with, as in RuboCop.
            end_line: file.line_col(error.range.end).0,
            col,
        })
        .collect();
    offenses.sort_by(|a, b| (a.line, a.col, &a.message).cmp(&(b.line, b.col, &b.message)));
    (offenses, Vec::new())
}

/// The parser's errors with the ranges that RuboCop shows: an empty one takes
/// in the next character, or the last one at the end of the file. As
/// `add_offense` does, only the first error at a range counts.
fn errors(
    file: &SourceFile,
    mut character_width: impl FnMut(&[u8]) -> usize,
) -> Vec<ParseDiagnostic> {
    // All empty EOF ranges share one encoded-character boundary. Cache it
    // lazily so repeated errors cannot multiply a long final-line scan.
    let mut eof_start = None;
    let crlf = file.bytes.ends_with(b"\r\n");
    let mut seen = HashSet::new();
    let mut errors = Vec::new();
    for error in &file.diagnostics().errors {
        let mut range = error.range.clone();
        // RuboCop reads `\r\n` as `\n`, the last character.
        if crlf && range.end == file.bytes.len() && range.len() <= 1 {
            range.start = file.bytes.len() - 2;
        }
        if range.is_empty() {
            if range.end < file.bytes.len() {
                // Expand to a whole source-encoded character, not one byte.
                range.end += character_width(&file.bytes[range.end..]);
            } else if range.start > 0 {
                // EOF: find the preceding character without splitting UTF-8,
                // a legacy multibyte character or the UTF-8 BOM.
                range.start = *eof_start.get_or_insert_with(|| {
                    let line_start = file.bytes[..range.start]
                        .iter()
                        .rposition(|&b| b == b'\n')
                        .map_or(0, |p| p + 1);
                    let mut cursor = line_start;
                    let mut previous = range.start - 1;
                    while cursor < range.start {
                        previous = cursor;
                        cursor += character_width(&file.bytes[cursor..range.start]);
                    }
                    previous
                });
            }
        }
        if seen.insert(range.clone()) {
            errors.push(ParseDiagnostic {
                message: error.message.clone(),
                range,
            });
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    //! Fixtures ported from RuboCop's lint/syntax_spec.rb (MIT License,
    //! Copyright (c) 2012-26 Bozhidar Batsov). Sources are never executed.
    use super::*;
    use crate::pipeline::lint_one;
    use std::path::Path;

    fn diagnostics(source: &[u8]) -> Vec<ParseDiagnostic> {
        let file = SourceFile::new("test.rb".into(), source.to_vec());
        errors(&file, |bytes| file.encoded_character_width(bytes))
    }

    /// The message of the encoding error of `source`.
    fn buffer_error(source: &[u8]) -> Option<String> {
        let file = SourceFile::new("test.rb".into(), source.to_vec());
        let (located, global) = offenses(&file, false);
        assert!(global.is_empty() || located.is_empty() && global.len() == 1);
        global.first().map(|offense| offense.message.clone())
    }

    #[test]
    fn real_error_expands_eof_without_changing_main_parse_range() {
        for (source, range, position) in [
            ("(", 0..1, (1, 1)),
            ("foo(", 3..4, (1, 4)),
            ("é; foo(", 7..8, (1, 7)),
            ("foo( # é", 7..9, (1, 8)),
            ("\u{feff}(", 3..4, (1, 2)),
        ] {
            let file = SourceFile::new("test.rb".into(), source.as_bytes().to_vec());
            let raw = file.diagnostics().errors[0].range.clone();
            assert_eq!(raw, source.len()..source.len());
            let found = diagnostics(source.as_bytes());
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].range, range);
            assert_eq!(file.line_col(range.start), position);
            assert_eq!(
                found[0].message,
                if source.contains("foo(") {
                    "unexpected end-of-input; expected a `)` to close the arguments"
                } else {
                    "expected a matching `)`"
                }
            );
            assert_eq!(file.diagnostics().errors[0].range, raw);
        }
    }

    #[test]
    fn repeated_eof_diagnostics_scan_the_final_line_only_once() {
        for (header, character) in [
            (b"".as_slice(), "é".as_bytes()),
            (b"\xef\xbb\xbf".as_slice(), "中".as_bytes()),
            (
                b"# coding: Shift_JIS\r\n".as_slice(),
                b"\x82\xa0".as_slice(),
            ),
            (b"# coding: EUC-JP\n".as_slice(), b"\x8f\xab\xb1".as_slice()),
            (
                b"# coding: GB18030\n".as_slice(),
                b"\x90\x30\xeb\x34".as_slice(),
            ),
        ] {
            let calls = b"foo(".repeat(100);
            let source = [header, &calls, b" # ", &character.repeat(1000)].concat();
            let file = SourceFile::new("test.rb".into(), source.clone());
            let raw = file.diagnostics().errors.clone();
            assert_eq!(raw.len(), 100);
            assert!(raw.iter().all(|d| d.range == (source.len()..source.len())));
            let mut width_calls = 0;
            let found = errors(&file, |bytes| {
                width_calls += 1;
                file.encoded_character_width(bytes)
            });
            // Only the first error at a range counts.
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].message, raw[0].message);
            assert_eq!(found[0].range, source.len() - character.len()..source.len());
            assert!(
                width_calls <= source.len(),
                "{width_calls} width calls for {} source bytes and {} EOF errors",
                source.len(),
                raw.len()
            );
            assert_eq!(file.diagnostics().errors, raw);
        }
    }

    #[test]
    fn interior_empty_ranges_expand_forward_by_one_encoded_character() {
        for (header, character) in [
            (b"".as_slice(), "é".as_bytes()),
            (b"\xef\xbb\xbf".as_slice(), "中".as_bytes()),
            (b"# coding: Shift_JIS\r\n", b"\x82\xa0".as_slice()),
            (b"# coding: EUC-JP\n", b"\xa4\xa2".as_slice()),
            (b"# coding: ISO-8859-1\n", b"\xe9".as_slice()),
        ] {
            let source = [header, b"[1", character, b"]"].concat();
            let file = SourceFile::new("test.rb".into(), source.clone());
            let offset = header.len() + 2;
            let raw = &file.diagnostics().errors;
            assert_eq!(raw.len(), 1, "{source:?}");
            assert_eq!(raw[0].range, offset..offset);
            let found = diagnostics(&source);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].range, offset..offset + character.len());
            assert_eq!(found[0].message, raw[0].message);
            assert_eq!(
                found[0].message,
                "unexpected local variable or method; expected a `,` separator for the array elements"
            );
            assert_eq!(file.diagnostics().errors[0].range, offset..offset);
        }
    }

    #[test]
    fn eof_empty_ranges_expand_back_over_complete_legacy_characters() {
        for (header, character) in [
            (
                b"# coding: Shift_JIS\r\n".as_slice(),
                b"\x82\xa0".as_slice(),
            ),
            (b"# coding: EUC-JP\n".as_slice(), b"\x8f\xab\xb1".as_slice()),
            (
                b"# coding: GB18030\n".as_slice(),
                b"\x90\x30\xeb\x34".as_slice(),
            ),
            (b"# coding: ISO-8859-1\n".as_slice(), b"\xe9".as_slice()),
            // Binary characters remain bytes, not decoded UTF-8 scalars.
            (b"# coding: ascii-8bit\n".as_slice(), b"\xc3\xa9".as_slice()),
        ] {
            let source = [header, b"foo( # ", character].concat();
            let file = SourceFile::new("test.rb".into(), source.clone());
            assert_eq!(
                file.diagnostics().errors[0].range,
                source.len()..source.len()
            );
            let found = diagnostics(&source);
            assert_eq!(found.len(), 1, "{source:?}");
            let width = if header.starts_with(b"# coding: ascii-8bit") {
                1
            } else {
                character.len()
            };
            assert_eq!(found[0].range, source.len() - width..source.len());
            assert_eq!(
                found[0].message,
                "unexpected end-of-input; expected a `)` to close the arguments"
            );
            assert_eq!(file.bytes, source);
        }
    }

    #[test]
    fn mixed_diagnostics_only_deliver_errors_and_no_ast_is_required() {
        let source = b"# warning: ambiguous `*` has been interpreted as an argument prefix\nfoo *some_array\n(\n";
        let found = diagnostics(source);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].message, "expected a matching `)`");
        let file = SourceFile::new("test.rb".into(), source.to_vec());
        assert_eq!(file.warnings().len(), 1);
        let report = lint_one(
            Path::new("test.rb"),
            Path::new("test.rb"),
            Some(source),
            &[&Syntax],
            &Default::default(),
        );
        assert!(report.errors.is_empty());
        let [offense] = &report.result.offenses[..] else {
            panic!("{report:?}");
        };
        assert_eq!((offense.line, offense.col), (3, 2));
        assert_eq!(
            offense.message,
            "expected a matching `)`\n(Using Ruby 3.4 parser; configure using \
             `TargetRubyVersion` parameter, under `AllCops`)"
        );
        assert_eq!(report.corrections_applied, 0);
    }

    #[test]
    fn pinned_eof_fixture_preserves_both_actual_native_prism_errors() {
        let source = b"if true\n  puts 'x'\n";
        let found = diagnostics(source);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].range, source.len() - 1..source.len());
        assert_eq!(found[1].range, 0..2);
    }

    #[test]
    fn parser_buffer_exception_is_global_and_distinct_from_prism_errors() {
        let source = b"# \xf9\n";
        let file = SourceFile::new("test.rb".into(), source.to_vec());
        assert!(file.diagnostics().errors.is_empty());
        for (source, message) in [
            (source.as_slice(), "Invalid byte sequence in utf-8."),
            (b"# encoding: Nope\n(\n", "Unknown encoding name - nope."),
        ] {
            assert_eq!(buffer_error(source).as_deref(), Some(message));
        }
    }

    #[test]
    fn errors_are_those_of_rubocops_parser() {
        // The first error at a range, in the words of RuboCop's parser.
        for (source, expected) in [
            (
                "def x(\n",
                &[
                    (1, 1, 1, "expected an `end` to close the `def` statement"),
                    (
                        1,
                        2,
                        7,
                        "unexpected end-of-input; expected a `)` to close the parameters",
                    ),
                ][..],
            ),
            ("end\n", &[(1, 1, 1, "unexpected token end")]),
            (
                "class a; end\n",
                &[(1, 1, 7, "class or module name must be a constant literal")],
            ),
            (
                "@1\n",
                &[
                    (1, 1, 1, "`@1' is not allowed as an instance variable name"),
                    (1, 1, 2, "unexpected integer, expecting end-of-input"),
                ],
            ),
            (
                "a = 1\r\nfoo(\r\n",
                &[(
                    2,
                    3,
                    5,
                    "unexpected end-of-input; expected a `)` to close the arguments",
                )],
            ),
            ("/a/xyz\n", &[(1, 1, 3, "unknown regexp options: xyz")]),
        ] {
            let file = SourceFile::new("test.rb".into(), source.into());
            let (found, _) = offenses(&file, false);
            let found: Vec<_> = found
                .iter()
                .map(|o| {
                    let message = o.message.lines().next().unwrap();
                    (o.line, o.end_line, o.col, message)
                })
                .collect();
            assert_eq!(found, expected, "{source}");
        }
    }

    #[test]
    fn invalid_bytes_count_wherever_they_are() {
        for marker in [0, 4, 26] {
            let payload = [b"p 1\n".as_slice(), &[marker], b"\xff payload\n"].concat();
            let literal = [b"\"".as_slice(), &[marker], b"\"; # \xff\n"].concat();
            let comment = [b"# ".as_slice(), &[marker], b" \xff\n"].concat();
            for source in [payload, literal, comment, b"p 1\n__END__\n\xff\n".to_vec()] {
                assert_eq!(
                    buffer_error(&source).as_deref(),
                    Some("Invalid byte sequence in utf-8."),
                    "{source:?}"
                );
            }
        }
    }

    #[test]
    fn valid_lookalikes_empty_source_warnings_heredocs_and_data() {
        for source in [
            b"".as_slice(),
            b"foo(*args)\n",
            b"foo *args\n",
            b"# (\n'('\n",
            b"puts <<~TEXT\n(\nTEXT\n__END__\n(\n",
            b"# coding: ascii-8bit\n# \xf9\n",
            b"# coding: ISO-8859-1\n# \xf9\n",
        ] {
            assert!(diagnostics(source).is_empty(), "{source:?}");
            assert_eq!(buffer_error(source), None, "{source:?}");
        }
    }
}
