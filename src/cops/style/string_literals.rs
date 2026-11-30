//! `Style/StringLiterals` — flags double-quoted strings that could be
//! single-quoted, RuboCop's default style; with
//! `enforced_style = "double_quotes"` the cop flags the single-quoted
//! strings that could be double-quoted.
//!
//! Matches RuboCop's semantics for `EnforcedStyle`. For double quotes, a `'…'` literal
//! is reported unless its source contains a `"`, a backslash escape other
//! than `\'` or `\\`, or text that would interpolate in double quotes (`#{`,
//! `#@`, `#$`). For single quotes, a `"…"` literal without interpolation is
//! reported unless its source contains a `'` or a backslash escape other
//! than `\"` or `\\`. Accepted as RuboCop does:
//!
//! - `%q()`, `%Q()`, `%()`, `?x` character literals, heredocs, and `%w`/`%i`
//!   elements;
//! - strings inside the interpolation of a string, symbol or regexp
//!   (`Style/StringLiteralsInInterpolation` checks those), but not inside a
//!   backtick command's interpolation;
//! - a literal that the parser gem splits into one string per line
//!   (`'a⏎b'`), which RuboCop never checks. It splits at each newline that
//!   more of the literal follows, except a backslash-newline in double
//!   quotes; `'a⏎'` and `"a\⏎b"` stay one string and are checked.
//!
//! Each part of an adjacent-literal concatenation (`'a' 'b'`, `'a' \⏎ 'b'`)
//! is checked on its own. Offenses are reported at the opening quote.
//!
//! `consistent_quotes_in_multiline = true` (RuboCop's
//! `ConsistentQuotesInMultiline`) checks each concatenation and each
//! literal that the parser gem splits as a whole instead, interpolations
//! included, and leaves the strings in it alone. One is reported, without a
//! correction, as "Inconsistent quote style." when its parts open with
//! different quotes, or with the style's message when they all have the
//! other quotes and, for double quotes, every part could have double quotes
//! (a line of a split literal that starts with `%` or `?` cannot), or, for
//! single quotes, no part is interpolated, split or needs double quotes.

use std::ops::Range;

use ruby_prism::{
    InterpolatedMatchLastLineNode, InterpolatedRegularExpressionNode, InterpolatedStringNode,
    InterpolatedSymbolNode, Node, NodeList, StringNode, Visit,
};

use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

/// `enforced_style` for the cops that check the quotes of string literals.
pub(super) const ENFORCED_STYLE: Setting = Setting {
    name: "enforced_style",
    kind: Kind::Choice(&["double_quotes", "single_quotes"]),
};

/// The cop for the `enforced_style` in `values`: `double` for double quotes,
/// and `single` for any other style and when `values` name none.
pub(super) fn styled<S: Cop + 'static, D: Cop + 'static>(
    values: &Values,
    single: S,
    double: D,
) -> Option<Box<dyn Cop>> {
    Some(match values.choice("enforced_style") {
        Some("double_quotes") => Box::new(double),
        _ => Box::new(single),
    })
}

/// The `Style/StringLiterals` cop, for single quotes.
pub struct StringLiterals;

/// The cop for double quotes or `consistent_quotes_in_multiline`.
struct Configured {
    single: bool,
    consistent: bool,
}

const CONSISTENT: Setting = Setting {
    name: "consistent_quotes_in_multiline",
    kind: Kind::Flag,
};

impl Cop for StringLiterals {
    fn name(&self) -> &'static str {
        "Style/StringLiterals"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn settings(&self) -> &'static [Setting] {
        &[ENFORCED_STYLE, CONSISTENT]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(Configured {
            single: values.choice("enforced_style") != Some("double_quotes"),
            consistent: values.flag("consistent_quotes_in_multiline") == Some(true),
        }))
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        _cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        check(self, true, false, node, file, out);
    }
}

impl Cop for Configured {
    fn name(&self) -> &'static str {
        "Style/StringLiterals"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        _cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        check(self, self.single, self.consistent, node, file, out);
    }
}

/// Report the literals below the root `node` that have the other quotes
/// than the style asks for: single quotes when `single`, else double;
/// with `consistent`, concatenations and split literals as a whole.
fn check(
    cop: &dyn Cop,
    single: bool,
    consistent: bool,
    node: &Node<'_>,
    file: &SourceFile,
    out: &mut Vec<Offense>,
) {
    // Strings inside an interpolation are the other cop's business, so
    // one walk from the root skips those.
    let other: &[u8] = if single { b"\"" } else { b"'" };
    if node.as_program_node().is_none() || !consistent && !file.contains(other) {
        return;
    }
    let message = if single {
        "Prefer single-quoted strings when you don't need string interpolation or special \
         symbols."
    } else {
        "Prefer double-quoted strings unless you need single quotes to avoid extra backslashes \
         for escaping."
    };
    let mut found: Vec<_> = wrong_quotes(node, file, single)
        .into_iter()
        .map(|(range, correction)| (range, correction, message))
        .collect();
    if consistent {
        let mut search = Multiline {
            single,
            found: Vec::new(),
            ignored: Vec::new(),
        };
        search.visit(node);
        let ignored = search.ignored;
        found.retain(|(range, ..)| !ignored.iter().any(|i| i.contains(&range.start)));
        found.extend(search.found.into_iter().map(|(range, inconsistent)| {
            let text = if inconsistent {
                "Inconsistent quote style."
            } else {
                message
            };
            (range, None, text)
        }));
    }
    for (range, correction, message) in found {
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            message: message.to_string(),
            correction,
            cop: cop.name(),
            severity: cop.severity(),
            line,
            end_line: file.line_of(range.end - 1),
            col,
        });
    }
}

/// Corrections for the literals at or below `node` that could have the
/// quotes of the style (single quotes when `single`, else double), not
/// counting those inside the interpolation of a string, symbol or regexp
/// (`"#{…}"`, `:"#{…}"`, `/#{…}/`) at or below it.
pub(super) fn wrong_quotes(
    node: &Node<'_>,
    file: &SourceFile,
    single: bool,
) -> Vec<(Range<usize>, Option<Correction>)> {
    let mut search = QuoteSearch {
        file,
        single,
        offsets: Vec::new(),
    };
    search.visit(node);
    search.offsets
}

/// Collects the strings with needless quotes of the other kind, skipping
/// the interpolations that RuboCop's `inside_interpolation?` covers.
struct QuoteSearch<'a> {
    file: &'a SourceFile,
    /// Whether the style is single quotes.
    single: bool,
    offsets: Vec<(Range<usize>, Option<Correction>)>,
}

impl QuoteSearch<'_> {
    /// Visit an interpolated literal's parts, except its interpolations.
    fn visit_literal_parts(&mut self, parts: NodeList<'_>) {
        for part in parts.iter() {
            if part.as_embedded_statements_node().is_none() {
                self.visit(&part);
            }
        }
    }
}

impl<'pr> Visit<'pr> for QuoteSearch<'_> {
    fn visit_string_node(&mut self, node: &StringNode<'pr>) {
        // The quote that is reported.
        let other = if self.single { b'"' } else { b'\'' };
        let opening = node.opening_loc();
        if !opening.is_some_and(|opening| opening.as_slice() == [other]) {
            return;
        }
        let location = node.location();
        let source = location.as_slice();
        let needs_its_quotes = if self.single {
            super::literal_spelling::double_quotes_required(source.iter().copied())
        } else {
            double_quotes_need_escaping(source)
        };
        if !split_by_parser(source) && !needs_its_quotes {
            // RuboCop's StringLiteralCorrector: the value's
            // `to_string_literal` for single quotes, its `inspect` for double.
            let replacement = if self.single {
                super::correction::to_string_literal(node.unescaped(), self.file)
            } else {
                let mut inspected = Vec::new();
                crate::cops::lint::duplicate_match_pattern::inspect_source(
                    node.unescaped(),
                    self.file,
                    &mut inspected,
                );
                String::from_utf8(inspected).ok()
            };
            let correction = replacement.map(|replacement| Correction {
                range: location.start_offset()..location.end_offset(),
                replacement,
            });
            self.offsets
                .push((location.start_offset()..location.end_offset(), correction));
        }
    }

    fn visit_interpolated_string_node(&mut self, node: &InterpolatedStringNode<'pr>) {
        self.visit_literal_parts(node.parts());
    }

    fn visit_interpolated_symbol_node(&mut self, node: &InterpolatedSymbolNode<'pr>) {
        self.visit_literal_parts(node.parts());
    }

    fn visit_interpolated_regular_expression_node(
        &mut self,
        node: &InterpolatedRegularExpressionNode<'pr>,
    ) {
        self.visit_literal_parts(node.parts());
    }

    fn visit_interpolated_match_last_line_node(
        &mut self,
        node: &InterpolatedMatchLastLineNode<'pr>,
    ) {
        self.visit_literal_parts(node.parts());
    }
}

/// RuboCop's `on_dstr` with `ConsistentQuotesInMultiline`, for each `dstr`
/// of the parser gem whose parts are all strings: concatenations and split
/// literals, inside interpolations too, but not heredocs.
struct Multiline {
    /// Whether the style is single quotes.
    single: bool,
    /// The reported nodes, and whether their quotes are inconsistent.
    found: Vec<(Range<usize>, bool)>,
    /// The nodes whose strings are not checked on their own.
    ignored: Vec<Range<usize>>,
}

impl Multiline {
    /// Check a `dstr` at `range` whose parts open with `quotes` (`None` for
    /// a part without its own quotes) and have the sources `parts`;
    /// `opening` stands in when no part has quotes. `split_part` is whether
    /// a part is itself a `dstr`.
    fn check(
        &mut self,
        range: Range<usize>,
        opening: Option<&[u8]>,
        quotes: &[Option<&[u8]>],
        parts: &[&[u8]],
        split_part: bool,
    ) {
        let mut styles: Vec<&[u8]> = if quotes.iter().all(Option::is_none) {
            opening.into_iter().collect()
        } else if quotes.iter().all(Option::is_some) {
            quotes.iter().flatten().copied().collect()
        } else {
            // RuboCop raises on a part without quotes beside one with them.
            return;
        };
        styles.sort_unstable();
        styles.dedup();
        let wrong = match styles[..] {
            [_, _, ..] => Some(true),
            [b"'"] if !self.single => parts
                .iter()
                .all(|part| {
                    !part.starts_with(b"%")
                        && !part.starts_with(b"?")
                        && !double_quotes_need_escaping(part)
                })
                .then_some(false),
            [b"\""] if self.single => (!split_part
                && !parts.iter().any(|part| {
                    super::literal_spelling::double_quotes_required(part.iter().copied())
                }))
            .then_some(false),
            _ => None,
        };
        if let Some(inconsistent) = wrong {
            self.found.push((range.clone(), inconsistent));
        }
        self.ignored.push(range);
    }
}

impl<'pr> Visit<'pr> for Multiline {
    fn visit_string_node(&mut self, node: &StringNode<'pr>) {
        let location = node.location();
        let source = location.as_slice();
        let quoted = node
            .opening_loc()
            .is_some_and(|opening| matches!(opening.as_slice(), b"'" | b"\""));
        if quoted && split_by_parser(source) {
            // One string per line, each without quotes of its own.
            let parts: Vec<_> = source[1..source.len() - 1]
                .split_inclusive(|&byte| byte == b'\n')
                .collect();
            let range = location.start_offset()..location.end_offset();
            self.check(range, Some(&source[..1]), &[None], &parts, false);
        }
    }

    fn visit_interpolated_string_node(&mut self, node: &InterpolatedStringNode<'pr>) {
        let opening = node.opening_loc().map(|opening| opening.as_slice());
        let strings = node.parts().iter().all(|part| {
            part.as_string_node().is_some() || part.as_interpolated_string_node().is_some()
        });
        if strings && !opening.is_some_and(|opening| opening.starts_with(b"<<")) {
            let mut quotes = Vec::new();
            let mut parts = Vec::new();
            let mut split_part = false;
            for part in node.parts().iter() {
                if let Some(string) = part.as_string_node() {
                    let source = string.location().as_slice();
                    let opening = string.opening_loc().map(|opening| opening.as_slice());
                    split_part |= matches!(opening, Some(b"'" | b"\"")) && split_by_parser(source);
                    quotes.push(opening);
                } else if let Some(string) = part.as_interpolated_string_node() {
                    split_part = true;
                    quotes.push(string.opening_loc().map(|opening| opening.as_slice()));
                }
                parts.push(part.location().as_slice());
            }
            let location = node.location();
            let range = location.start_offset()..location.end_offset();
            self.check(range, opening, &quotes, &parts, split_part);
        }
        ruby_prism::visit_interpolated_string_node(self, node);
    }
}

/// Whether the parser gem splits the `'…'` or `"…"` literal `source` into
/// one string per line, making it a `dstr` that RuboCop's `on_str` never
/// sees: a newline in it that more of the literal follows. Double quotes
/// continue the line after a backslash (CRLF folds to LF first).
fn split_by_parser(source: &[u8]) -> bool {
    let double = source[0] == b'"';
    let content = &source[1..source.len() - 1];
    let mut index = 0;
    while index < content.len() {
        match content[index] {
            b'\\' if double || matches!(content.get(index + 1), Some(b'\\' | b'\'')) => {
                index += 1;
                if content.get(index..index + 2) == Some(&b"\r\n"[..]) {
                    index += 1;
                }
            }
            b'\n' if index + 1 < content.len() => return true,
            _ => {}
        }
        index += 1;
    }
    false
}

/// Whether a quoted literal's source needs its single quotes: it contains a
/// `"`, a backslash before anything but `'` or `\`, or `#{`, `#@` or `#$`
/// (RuboCop's `/" | \\[^'\\] | \#[@{$]/x`).
fn double_quotes_need_escaping(source: &[u8]) -> bool {
    source.iter().enumerate().any(|(index, &byte)| {
        let next = source.get(index + 1);
        match byte {
            b'"' => true,
            b'\\' => next.is_some_and(|next| *next != b'\'' && *next != b'\\'),
            b'#' => matches!(next, Some(b'@' | b'{' | b'$')),
            _ => false,
        }
    })
}

#[cfg(test)]
mod tests {
    //! Offense and no-offense examples are ported from RuboCop's
    //! `spec/rubocop/cop/style/string_literals_spec.rb`
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov), for the
    //! `double_quotes` style.

    use super::*;

    /// The cop for `enforced_style = "double_quotes"`.
    const DOUBLE: Configured = Configured {
        single: false,
        consistent: false,
    };

    fn offenses(source: &str) -> Vec<Offense> {
        crate::pipeline::lint_str_with(&[&DOUBLE], source)
            .into_iter()
            .filter(|o| o.cop == "Style/StringLiterals")
            .collect()
    }

    fn positions(source: &str) -> Vec<(u32, u32)> {
        offenses(source).iter().map(|o| (o.line, o.col)).collect()
    }

    #[test]
    fn corrects_quotes_and_escapes() {
        // RuboCop expect_correction examples, double_quotes style (MIT).
        for (before, after) in [
            ("s = 'abc'\n", "s = \"abc\"\n"),
            (r"'\''", r#""'""#),
            (r"'\\'", r#""\\""#),
            (
                r"'This \'string\' has \'multiple\' escaped quotes'",
                r#""This 'string' has 'multiple' escaped quotes""#,
            ),
            ("puts 'España'\r\n", "puts \"España\"\r\n"),
            ("'a' 'b'\n", "\"a\" \"b\"\n"),
            ("'a\tb'\n", "\"a\\tb\"\n"),
            ("x = 'a\n'\n", "x = \"a\\n\"\n"),
        ] {
            assert!(DOUBLE.safe_fixes());
            let found = crate::cops::testing::correction_offenses(&DOUBLE, before);
            assert!(found.iter().all(|o| o.correction.is_some()), "{before}");
            assert_eq!(
                crate::corrections::apply(before.as_bytes(), &found)
                    .unwrap()
                    .bytes,
                after.as_bytes(),
                "{before}"
            );
        }
    }

    #[test]
    fn flags_single_quotes_with_message() {
        let found = offenses("s = 'abc'\n");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (1, 5));
        assert_eq!(
            found[0].message,
            "Prefer double-quoted strings unless you need single quotes to avoid extra \
             backslashes for escaping."
        );
    }

    #[test]
    fn flags_rubocop_spec_offenses() {
        for (source, expected) in [
            ("s = \"abc\"\nx = 'abc'\n", vec![(2, 5)]),
            ("'\\''\n'\\\\'\n", vec![(1, 1), (2, 1)]),
            (
                "'This \\'string\\' has \\'multiple\\' escaped quotes'\n",
                vec![(1, 1)],
            ),
            ("a = 'blah #'\n", vec![(1, 5)]),
        ] {
            assert_eq!(positions(source), expected, "{source:?}");
        }
    }

    #[test]
    fn accepts_rubocop_spec_examples() {
        for source in [
            "a = \"x\"\n",
            "\"hello#{hash['there']}\"\n",
            "a = %q(x) + %Q[x]\n",
            "a = %(x)\n",
            "'\\,'\n'100\\%'\n'(\\)'\n",
            "execute <<-SQL\n  SELECT name from users\nSQL\n",
            "'\\n'\n",
            "'\\'\\n'\n",
            "a = '\\n'\nb = '\"'\nc = '#{x}'\nd = '#@x'\ne = '#$x'\nf = '\\s'\ng = '\\z'\n",
            "s = /'((?:[^\\']|\\.)*)'/\n",
            "%w(')\n",
            "if __FILE__ == $PROGRAM_NAME\nend\n",
            "a = ?/\n",
        ] {
            assert!(offenses(source).is_empty(), "should accept {source:?}");
        }
    }

    #[test]
    fn flags_other_single_quoted_strings() {
        for (source, expected) in [
            ("puts 'España'\n", vec![(1, 6)]),
            ("foo('a', 'b')\n", vec![(1, 5), (1, 10)]),
            ("'a' 'b'\n", vec![(1, 1), (1, 5)]),
            ("'a' \\\n  'b'\n", vec![(1, 1), (2, 3)]),
            ("\"#{x}\" 'b'\n", vec![(1, 8)]),
            ("'\\\\n'\n", vec![]),
            ("{ 'a' => 1 }\n", vec![(1, 3)]),
            ("`ls #{'a'}`\n", vec![(1, 7)]),
            ("x = '' + ' '\n", vec![(1, 5), (1, 10)]),
            ("def foo\n  'bar'\nend\n", vec![(2, 3)]),
        ] {
            assert_eq!(positions(source), expected, "{source:?}");
        }
    }

    #[test]
    fn accepts_lookalikes() {
        for source in [
            // Interpolations of strings, symbols, heredocs and regexps.
            "\"#{'A'}\"\n",
            ":\"#{'A'}\"\n",
            "<<~RUBY\n  #{'A'}\nRUBY\n",
            "/#{'A'}/\n",
            "if /#{'A'}/\nend\n",
            "\"#{foo('a', \"#{'b'}\")}\"\n",
            "%W[#{'a'}]\n",
            "/#{`#{'z'}`}/\n",
            // Literals RuboCop never checks.
            "x = 'a\nb'\n",
            "<<~'EOS'\n  text\nEOS\n",
            "%q('a')\n",
            "?'\n",
            ":'a'\n",
            "{ 'a': 1 }\n",
            "%w['a' b]\n",
            "%i[a b]\n",
            "x = \"it's\"\n",
        ] {
            assert!(offenses(source).is_empty(), "should accept {source:?}");
        }
    }

    #[test]
    fn checks_multiline_literals_the_parser_keeps_whole() {
        for (source, expected) in [
            ("x = 'a\n'\n", vec![(1, 5, 2)]),
            ("x = 'a\r\n'\r\n", vec![(1, 5, 2)]),
            ("x = 'a\n\n'\n", vec![]),
            ("x = 'a\\\nb'\n", vec![]),
            ("x = '\\\\\n'\n", vec![]),
        ] {
            let found: Vec<_> = offenses(source)
                .iter()
                .map(|o| (o.line, o.col, o.end_line))
                .collect();
            assert_eq!(found, expected, "{source:?}");
        }
        let single = Configured {
            single: true,
            consistent: false,
        };
        for (source, expected) in [
            ("v = \"a\n\"\n", 1),
            ("w = \"a\\\nb\"\n", 0),
            ("w = \"a\\\r\nb\"\r\n", 0),
            ("w = \"a\\\\\nb\"\n", 0),
        ] {
            let found = crate::cops::testing::correction_offenses(&single, source);
            assert_eq!(found.len(), expected, "{source:?}");
        }
    }

    #[test]
    fn checks_multiline_strings_as_a_whole_when_consistent() {
        // RuboCop's ConsistentQuotesInMultiline examples (MIT), and others
        // checked against RuboCop: `I` is an inconsistent literal, `W` a
        // literal checked as a whole and `C` a corrected string.
        let inconsistent = "Inconsistent quote style.";
        for (single, source, expected) in [
            (
                true,
                "\"--\nSELECT *\n  FROM Models\"\n",
                vec![(1, 1, 3, 'W')],
            ),
            (true, "'abc' \\\n'def'\n", vec![]),
            (true, "'abc' \\\n\"def\"\n", vec![(1, 1, 2, 'I')]),
            (true, "\"abc\" \\\n\"def\"\n", vec![(1, 1, 2, 'W')]),
            (true, "\"abc\" \\\n\"def#{1}\"\n", vec![]),
            (true, "\"abc'\" \\\n\"def\"\n", vec![]),
            (true, "\"abc\\t\" \\\n\"def\"\n", vec![]),
            (true, "\"abc\\!\" \\\n\"def\"\n", vec![]),
            (
                true,
                "<<-QUERY_STRING\n  DEFINE\n    BLAH\nQUERY_STRING\n",
                vec![],
            ),
            (true, "v = \"a\n\"\n", vec![(1, 5, 2, 'C')]),
            (true, "\"a\" \\\n  \"b\nc\"\n", vec![(2, 3, 3, 'W')]),
            (false, "\"abc\" \\\n\"def\"\n", vec![]),
            (false, "'abc' \\\n\"def\"\n", vec![(1, 1, 2, 'I')]),
            (false, "'abs' \\\n'def'\n", vec![(1, 1, 2, 'W')]),
            (false, "'abc\"' \\\n'def'\n", vec![]),
            (false, "x = 'a\n'\n", vec![(1, 5, 2, 'C')]),
            (false, "y = 'a\n\n'\n", vec![(1, 5, 3, 'W')]),
            (false, "z = 'a\\\nb'\n", vec![]),
            (
                false,
                "u = 'a' \\\n  'b\nc'\n",
                vec![(1, 5, 3, 'W'), (2, 3, 3, 'W')],
            ),
            (false, "t = %q(a) \\\n  'b'\n", vec![(1, 5, 2, 'I')]),
            (false, "s = \"#{'a' \\\n  'b'}\"\n", vec![(1, 8, 2, 'W')]),
            (false, "r = 'a\n%b'\nq = 'a\n?b'\n", vec![]),
            (false, "x = 'a'\n", vec![(1, 5, 1, 'C')]),
            (false, "x = \"#{'a'}\"\n", vec![]),
        ] {
            let cop = Configured {
                single,
                consistent: true,
            };
            let found: Vec<_> = crate::cops::testing::correction_offenses(&cop, source)
                .iter()
                .map(|o| {
                    let kind = match (o.message == inconsistent, o.correction.is_some()) {
                        (true, false) => 'I',
                        (false, false) => 'W',
                        (false, true) => 'C',
                        (true, true) => unreachable!("{o:?}"),
                    };
                    (o.line, o.col, o.end_line, kind)
                })
                .collect();
            assert_eq!(found, expected, "{single} {source:?}");
        }
    }

    #[test]
    fn honors_directives() {
        assert!(offenses("x = 'a' # rubocop:disable Style/StringLiterals\n").is_empty());
    }
}
