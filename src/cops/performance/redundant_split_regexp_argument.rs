//! `Performance/RedundantSplitRegexpArgument`: `split` with a regexp of
//! literal characters only (`split(/,/)`), which a string does faster. Ported
//! from rubocop-performance (MIT License, Copyright (c) 2012-26 Bozhidar
//! Batsov).
use ruby_prism::Node;

use super::regexp_metacharacter::deterministic;
use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

const MSG: &str = "Use string as argument instead of regexp.";

#[derive(Default)]
pub struct RedundantSplitRegexpArgument;

impl Cop for RedundantSplitRegexpArgument {
    fn name(&self) -> &'static str {
        "Performance/RedundantSplitRegexpArgument"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_call_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `(call !nil? :split $regexp)`.
        let Some(call) = node.as_call_node() else {
            return;
        };
        if call.name().as_slice() != b"split" || call.receiver().is_none() {
            return;
        }
        let [argument] = &ast::call_arguments(&call)[..] else {
            return;
        };
        let Some(regexp) = argument.as_regular_expression_node() else {
            return;
        };
        // `determinist_regexp?` reads the regexp's source, delimiters and
        // options included: `%r{,}` is out (`{` is no literal character), and
        // so is an interpolation, but `/,/x` is in.
        if regexp.is_ignore_case() || regexp.unescaped() == b" " || !literal_source(argument, file)
        {
            return;
        }
        let range = argument.location().start_offset()..argument.location().end_offset();
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end - 1),
            message: MSG.to_owned(),
            correction: std::str::from_utf8(regexp.unescaped())
                .ok()
                .filter(|_| cx.corrections_requested())
                .map(|content| Correction {
                    range,
                    replacement: format!("\"{}\"", replacement(content)),
                }),
        });
    }
}

/// `determinist_regexp?`, in the file's encoding: a byte of a binary file is
/// a character.
fn literal_source(regexp: &Node<'_>, file: &SourceFile) -> bool {
    let source = file.match_pattern_source(regexp.location().as_slice());
    if file.match_pattern_binary() {
        return deterministic(&source.iter().map(|&b| char::from(b)).collect::<String>());
    }
    std::str::from_utf8(&source).is_ok_and(deterministic)
}

/// `replacement`: the regexp's text without the backslashes a string does not
/// need (RuboCop's `STR_SPECIAL_CHARS` keep theirs). A `"` in it is not
/// escaped, as in RuboCop.
fn replacement(content: &str) -> String {
    let mut text = String::with_capacity(content.len());
    let mut chars = content.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            text.push(c);
        } else if let Some(escaped) = chars.next() {
            if matches!(escaped, 'n' | '"' | '\'' | '\\' | 't' | 'b' | 'f' | 'r') {
                text.push('\\');
            }
            text.push(escaped);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32)> {
        correction_offenses(&RedundantSplitRegexpArgument, source)
            .into_iter()
            .map(|o| {
                assert_eq!(o.message, MSG);
                (o.line, o.col)
            })
            .collect()
    }

    #[test]
    fn uses_a_string_instead_of_a_regexp() {
        // Ported from rubocop-performance's
        // redundant_split_regexp_argument_spec.rb (MIT License, Copyright (c)
        // 2012-26 Bozhidar Batsov).
        for (regexp, string) in [
            (r"/\./", r#"".""#),
            (r"/\n/", r#""\n""#),
            (r"/\n\n/", r#""\n\n""#),
            (r"/\\\./", r#""\\.""#),
            (r"/foo\n\.\n/", r#""foo\n.\n""#),
            ("/,/", "\",\""),
            ("/  /", "\"  \""),
            // Also: other delimiters and options, and escapes that a string
            // reads otherwise.
            ("/,/x", "\",\""),
            ("%r!a!m", "\"a\""),
            (r"/\//", "\"/\""),
            (r"/\v/", "\"v\""),
            (r#"/\"/"#, r#""\"""#),
        ] {
            let source = format!("str.split({regexp})\n");
            assert_eq!(found(&source), [(1, 11)], "{regexp}");
            assert_correction(
                &RedundantSplitRegexpArgument,
                &source,
                &format!("str.split({string})\n"),
            );
        }
        assert_correction(
            &RedundantSplitRegexpArgument,
            "str&.split(/,/)\n",
            "str&.split(\",\")\n",
        );
    }

    #[test]
    fn leaves_other_calls_alone() {
        // Ported from rubocop-performance's
        // redundant_split_regexp_argument_spec.rb (MIT License, Copyright (c)
        // 2012-26 Bozhidar Batsov).
        for source in [
            "'a,b,c'.insert(2, 'a')",
            "'a,b,c'.split(',')",
            "'a,b,c'.split(/,+/)",
            "'fooSplitbar'.split(/split/i)",
            "'foo         bar'.split(/ /)",
            // Also: delimiters, a limit, no receiver.
            "str.split(%r{,})",
            "str.split(/#@a/)",
            "str.split(/,/, 2)",
            "split(/,/)",
            // `\\é` is two characters of a binary file.
            "# encoding: binary\nstr.split(/\\é/)",
        ] {
            assert!(found(&format!("{source}\n")).is_empty(), "{source}");
        }
    }
}
