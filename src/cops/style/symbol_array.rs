//! `Style/SymbolArray`, with `EnforcedStyle` `percent` (the default) or
//! `brackets`, and `MinSize` (2). A `%i` or `%I` it writes has
//! Style/PercentLiteralDelimiters' delimiters for it.
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{self, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::{ArrayNode, Node};
pub struct SymbolArray {
    brackets: bool,
    min_size: usize,
    /// Style/PercentLiteralDelimiters' `PreferredDelimiters`, enabled or not.
    delimiters: super::PercentDelimiters,
}
impl Default for SymbolArray {
    fn default() -> Self {
        SymbolArray {
            brackets: false,
            min_size: 2,
            delimiters: super::PercentDelimiters::default(),
        }
    }
}
impl Cop for SymbolArray {
    fn name(&self) -> &'static str {
        "Style/SymbolArray"
    }
    fn settings(&self) -> &'static [Setting] {
        const ENFORCED_STYLE: Setting = Setting {
            name: "enforced_style",
            kind: settings::Kind::Choice(&["percent", "brackets"]),
        };
        const MIN_SIZE: Setting = Setting {
            name: "min_size",
            kind: settings::Kind::Size,
        };
        &[ENFORCED_STYLE, MIN_SIZE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(SymbolArray {
            brackets: values
                .choice("enforced_style")
                .map_or(self.brackets, |style| style == "brackets"),
            min_size: values.count("min_size").unwrap_or(self.min_size),
            ..*self
        }))
    }
    fn with_companions(&self, companions: &crate::cops::Companions) -> Option<Box<dyn Cop>> {
        Some(Box::new(SymbolArray {
            delimiters: companions.percent_delimiters,
            ..*self
        }))
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_array_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(array) = node.as_array_node() else {
            return;
        };
        let Some(open) = array.opening_loc() else {
            return;
        };
        let percent = matches!(open.as_slice().get(..2), Some(b"%i" | b"%I"));
        if percent {
            if !self.brackets && !complex(&array, file) {
                return;
            }
        } else if open.as_slice() != b"["
            || array.elements().is_empty()
            || array.elements().len() < self.min_size
            || array
                .elements()
                .iter()
                .any(|n| !crate::cops::ast::is_reference_symbol(&n, file))
            || complex(&array, file)
            || super::word_array::ambiguous_context(cx)
            || super::correction::contains_comment(
                file,
                array.location().start_offset()..array.location().end_offset(),
            )
            || self.brackets
        {
            return;
        }
        let replacement = if percent {
            brackets(&array, file)
        } else if cx.corrections_requested() {
            words(&array, file, &self.delimiters)
        } else {
            None
        };
        let message = if percent {
            match &replacement {
                Some(s) if !s.contains('\n') => format!("Use `{s}` for an array of symbols."),
                _ => "Use an array literal `[...]` for an array of symbols.".into(),
            }
        } else {
            "Use `%i` or `%I` for an array of symbols.".into()
        };
        let loc = array.location();
        let correction = if cx.corrections_requested() {
            replacement.map(|replacement| Correction {
                range: loc.start_offset()..loc.end_offset(),
                replacement,
            })
        } else {
            None
        };
        let (line, col) = file.line_col(loc.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message,
            line,
            col,
            end_line: file.last_line_of(loc),
            correction,
        });
    }
}
/// Replace multibyte characters by opaque non-delimiters. Never mistake a
/// Windows-31J trailing byte for ASCII bracket/backslash syntax.
fn append_content(out: &mut Vec<u8>, bytes: &[u8], utf8: bool, file: &SourceFile) {
    #[cfg(test)]
    CLASSIFIED_BYTES.set(CLASSIFIED_BYTES.get() + bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let width = if utf8 {
            match bytes[i] {
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => 1,
            }
        } else {
            file.encoded_character_width(&bytes[i..])
        };
        out.push(if bytes[i] < 128 { bytes[i] } else { b'x' });
        i += width.max(1);
    }
}
fn complex(array: &ArrayNode<'_>, file: &SourceFile) -> bool {
    for n in array.elements().iter() {
        // This is an ordered early RETURN, not an all-elements exemption.
        if matches!(n.location().as_slice(), b"[" | b"]" | b"(" | b")") {
            return false;
        }
        let mut content = Vec::new();
        if let Some(s) = n.as_symbol_node() {
            append_content(
                &mut content,
                s.unescaped(),
                s.is_forced_utf8_encoding(),
                file,
            );
        } else if let Some(s) = n.as_interpolated_symbol_node() {
            for p in s.parts().iter() {
                if let Some(s) = p.as_string_node() {
                    append_content(
                        &mut content,
                        s.unescaped(),
                        s.is_forced_utf8_encoding(),
                        file,
                    )
                } else {
                    append_content(&mut content, p.location().as_slice(), false, file)
                }
            }
        }
        if content.contains(&b' ') {
            return true;
        }
        let mut rest = Vec::new();
        let mut i = 0;
        while i < content.len() {
            let (open, close) = match content[i] {
                b'[' => (b'[', b']'),
                b'(' => (b'(', b')'),
                _ => {
                    rest.push(content[i]);
                    i += 1;
                    continue;
                }
            };
            let mut end = i + 1;
            while end < content.len()
                && !super::is_ruby_whitespace(content[end])
                && content[end] != open
                && content[end] != close
            {
                end += 1;
            }
            if content.get(end) == Some(&close) {
                i = end + 1
            } else {
                rest.push(content[i]);
                i += 1
            }
        }
        if rest.iter().any(|b| b"[]()".contains(b)) {
            return true;
        }
    }
    false
}
/// `PercentLiteralCorrector#fix_escaped_content`: the name, escaped as by
/// `escape_string` (Ruby's `inspect`) when any symbol needs it, then its
/// delimiters.
fn escaped(
    n: &Node<'_>,
    file: &SourceFile,
    upper: bool,
    (open, close): (u8, u8),
) -> Option<String> {
    let s = n.as_symbol_node()?;
    let value = s.unescaped();
    // RuboCop corrects a file in another encoding after recoding all of it
    // to UTF-8, which rustocop does not do: a name that is not ASCII is left
    // as it is there. A binary file's names are written as `inspect`
    // escapes them, as upstream.
    if !value.is_ascii()
        && ((!file.is_utf8() && !file.match_pattern_binary()) || s.is_forced_binary_encoding())
    {
        return None;
    }
    // A name that is all ASCII is a US-ASCII symbol, which `inspect` escapes
    // byte by byte (`\x01`), as it does a binary one; other names are UTF-8
    // (`\u0001`), which RuboCop makes of every file but a binary one.
    let content = if upper {
        let bytewise = value.is_ascii() || file.match_pattern_binary();
        String::from_utf8(super::correction::escape_string_as(value, file, bytewise)).ok()?
    } else {
        std::str::from_utf8(value).ok()?.to_owned()
    };
    Some(super::word_array::substitute_escaped_delimiters(
        &content,
        (open, close),
    ))
}
/// `PercentLiteralCorrector#correct`.
fn words(
    array: &ArrayNode<'_>,
    file: &SourceFile,
    delimiters: &super::PercentDelimiters,
) -> Option<String> {
    #[cfg(test)]
    WORD_BUILDS.set(WORD_BUILDS.get() + 1);
    // `escape_words?`: a symbol whose `Symbol#inspect` needs double quotes.
    let upper = array.elements().iter().any(|n| {
        n.as_symbol_node().is_some_and(|s| {
            super::correction::symbol_needs_escaping(
                s.unescaped(),
                file,
                s.is_forced_binary_encoding(),
            )
        })
    });
    let kind = if upper { "%I" } else { "%i" };
    let pair = delimiters.pair(kind.as_bytes());
    let mut out = format!("{kind}{}", pair.0 as char);
    let first_line = file.line_of(array.location().start_offset());
    let last_line = file.last_line_of(array.location());
    let mut previous = first_line;
    for (i, n) in array.elements().iter().enumerate() {
        let line = file.line_of(n.location().start_offset());
        if line == previous {
            if i > 0 {
                out.push(' ');
            }
        } else {
            // `process_lines`: the source between the lines of the symbols,
            // up to where the symbol's own text first occurs.
            let start = file.line_start(previous + 1);
            let end = file.line_start(line + 1).min(array.location().end_offset());
            let lines = std::str::from_utf8(&file.bytes[start..end]).ok()?;
            let symbol = std::str::from_utf8(n.location().as_slice()).ok()?;
            let gap = lines.split(symbol).next().unwrap_or_default();
            out.push('\n');
            out.push_str(&gap.replace("\r\n", "\n"));
        }
        previous = file.last_line_of(n.location());
        out.push_str(&escaped(&n, file, upper, pair)?);
    }
    // `end_content`
    let close = array.closing_loc()?.start_offset();
    if last_line > first_line && super::correction::begins_its_line(file, close) {
        out.push('\n');
        out.push_str(std::str::from_utf8(&file.bytes[file.line_start(last_line)..close]).ok()?);
    }
    out.push(pair.1 as char);
    Some(out)
}
fn bare_symbol(bytes: &[u8]) -> bool {
    use std::sync::LazyLock;
    static IDENT: LazyLock<regex::bytes::Regex> = LazyLock::new(|| {
        regex::bytes::Regex::new(r"\A(?:[a-zA-Z_][a-zA-Z_0-9]*[!?]?|@@?[a-zA-Z_][a-zA-Z_0-9]*|\$[1-9][0-9]*|\$[a-zA-Z_][a-zA-Z_0-9]*)\z").unwrap()
    });
    IDENT.is_match(bytes)
        || [
            b"|".as_slice(),
            b"^",
            b"&",
            b"<=>",
            b"==",
            b"===",
            b"=~",
            b">",
            b">=",
            b"<",
            b"<=",
            b"<<",
            b">>",
            b"+",
            b"-",
            b"*",
            b"/",
            b"%",
            b"**",
            b"~",
            b"+@",
            b"-@",
            b"[]",
            b"[]=",
            b"`",
            b"!",
            b"!=",
            b"!~",
            b"$!",
            b"$\"",
            b"$$",
            b"$&",
            b"$'",
            b"$*",
            b"$+",
            b"$,",
            b"$/",
            b"$;",
            b"$:",
            b"$.",
            b"$<",
            b"$=",
            b"$>",
            b"$?",
            b"$@",
            b"$\\",
            b"$_",
            b"$`",
            b"$~",
            b"$0",
            b"$-0",
            b"$-F",
            b"$-I",
            b"$-K",
            b"$-W",
            b"$-a",
            b"$-d",
            b"$-i",
            b"$-l",
            b"$-p",
            b"$-v",
            b"$-w",
        ]
        .contains(&bytes)
}
/// RuboCop's `build_bracketed_array`: a symbol bare where it can be, else
/// quoted as `to_string_literal` spells it.
fn brackets(array: &ArrayNode<'_>, file: &SourceFile) -> Option<String> {
    let symbols = array
        .elements()
        .iter()
        .map(|n| {
            if let Some(s) = n.as_symbol_node() {
                let value = s.unescaped();
                // `to_string_literal(c.value.to_s)`: a name that is all ASCII
                // is a US-ASCII symbol's, inspected byte by byte (`\x01`).
                let bytewise = value.is_ascii() || file.match_pattern_binary();
                Some(if bare_symbol(value) {
                    format!(":{}", std::str::from_utf8(value).ok()?)
                } else {
                    format!(
                        ":{}",
                        super::correction::to_string_literal_as(value, file, bytewise)?
                    )
                })
            } else {
                let literal = super::correction::to_string_literal(n.location().as_slice(), file)?;
                Some(format!(
                    ":{}",
                    super::correction::trim_interpolation_escape(&literal)
                ))
            }
        })
        .collect::<Option<Vec<_>>>()?;
    super::correction::bracketed_array(array, &symbols, file)
}
#[cfg(test)]
thread_local! {
    static CLASSIFIED_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static WORD_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop symbol_array_spec.rb (MIT License,
    //! Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};
    fn offenses(s: &str) -> Vec<Offense> {
        crate::pipeline::lint_str(s)
            .into_iter()
            .filter(|o| o.cop == SymbolArray::default().name())
            .collect()
    }
    #[test]
    fn bounded_matrix_work_and_lazy_builds() {
        for n in [1500, 3000, 6000] {
            let s = format!("[{}[:'complex content',:two]]", "[:one,:two],".repeat(n));
            CLASSIFIED_BYTES.set(0);
            WORD_BUILDS.set(0);
            assert_eq!(offenses(&s).len(), n);
            assert_eq!(WORD_BUILDS.get(), 0);
            assert!(CLASSIFIED_BYTES.get() <= s.len());
            let s = "[:one,:two]\n".repeat(n);
            CLASSIFIED_BYTES.set(0);
            WORD_BUILDS.set(0);
            let o = correction_offenses(&SymbolArray::default(), &s);
            assert_eq!(o.iter().filter(|o| o.correction.is_some()).count(), n);
            assert_eq!(WORD_BUILDS.get(), n);
            assert!(CLASSIFIED_BYTES.get() <= s.len());
        }
        let s = format!("[:\"{}\",:two]", "é".repeat(100_000));
        CLASSIFIED_BYTES.set(0);
        assert_eq!(offenses(&s).len(), 1);
        assert!(CLASSIFIED_BYTES.get() <= s.len());
    }
    #[test]
    fn reference_empty_and_split_symbols_are_dynamic_not_static_candidates() {
        for s in [
            r#"[:foo,:""]"#,
            "[:foo,:'']",
            "[:foo,%s||]",
            "[:\"a\nb\",:two]",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
        assert_eq!(offenses("[:\"a\n\",:two]").len(), 1);
        // Unlike WordArray there is no matrix-wide complex-content exemption.
        assert_eq!(offenses("[[:one,:two],[:'complex content',:two]]").len(), 1);
    }
    #[test]
    fn continuations_preserve_physical_lines_without_becoming_symbol_data() {
        for nl in ["\n", "\r\n"] {
            let s = format!("[:\"one\\{nl}two\", :three]");
            assert_eq!(offenses(&s).len(), 1, "{s}");
            assert_correction(&SymbolArray::default(), &s, "%i[onetwo three]");
            assert_correction(
                &SymbolArray::default(),
                &format!("[:one, \\{nl} :two]"),
                "%i[one\n two]",
            );
        }
    }
    #[test]
    fn delimiter_pair_stripping_uses_ruby_ascii_whitespace_including_vertical_tab() {
        for ws in [' ', '\t', '\n', '\r', '\u{b}', '\u{c}'] {
            for (open, close) in [('(', ')'), ('[', ']')] {
                let s = format!("[:foo,:\"{open}{ws}{close}\"]");
                assert!(offenses(&s).is_empty(), "{s}");
            }
        }
        assert_eq!(offenses("[:foo,:\"(\u{a0})\"]").len(), 1);
    }
    #[test]
    fn raw_unicode_controls_follow_symbol_inspect() {
        // `Symbol#inspect` prints U+0085 as it is, so `%i` and the raw
        // character; U+009F as `String#inspect` escapes it, so `%I`.
        let next_line = '\u{85}';
        assert_correction(
            &SymbolArray::default(),
            &format!("[:\"{next_line}\",:two]"),
            &format!("%i[{next_line} two]"),
        );
        assert_correction(
            &SymbolArray::default(),
            "[:\"\u{9f}\",:two]",
            "%I[\\u009F two]",
        );
    }
    #[test]
    fn parenthesis_pairs_can_hide_unbalanced_square_delimiters() {
        for (name, word) in [
            ("([)", r"(\[)"),
            ("(])", r"(\])"),
            ("([[)", r"(\[\[)"),
            ("([x)", r"(\[x)"),
            ("([[])", r"(\[\[\])"),
            ("([])([)", r"(\[\])(\[)"),
            ("([])", "([])"),
            ("([x])", "([x])"),
        ] {
            let source = format!("[:\"{name}\",:two]");
            let expected = format!("%i[{word} two]");
            assert_eq!(offenses(&source).len(), 1, "{source}");
            assert_correction(&SymbolArray::default(), &source, &expected);
            assert!(offenses(&expected).is_empty(), "{expected}");
        }
        // As many of each: none is escaped, as upstream, though the edit
        // does not parse.
        let source = "[:\"(][)\",:two]";
        let found = correction_offenses(&SymbolArray::default(), source);
        let applied = crate::corrections::apply(source.as_bytes(), &found).unwrap();
        assert_eq!(applied.bytes, b"%i[(][) two]");
    }
    #[test]
    fn a_unicode_escape_is_written_as_its_character() {
        // No encoding to keep in a UTF-8 file: as upstream, `%i` and the
        // character, `%I` only when a symbol needs escaping.
        for (source, expected) in [
            (r#"[:"[\u4e2d]", :two]"#, "%i[[\u{4e2d}] two]"),
            (r#"[:"[]\u4e2d[]", :two]"#, "%i[[]\u{4e2d}[] two]"),
            (r#"[:"\u4e2d", :"[]"]"#, "%i[\u{4e2d} []]"),
            (r#"[:"A\u4e2d\u6587", :two]"#, "%i[A\u{4e2d}\u{6587} two]"),
            ("[:\"\u{e9}\", :a]", "%i[\u{e9} a]"),
            (r#"[:"\u00e9\n", :a]"#, "%I[\u{e9}\\n a]"),
        ] {
            assert_correction(&SymbolArray::default(), source, expected);
            assert!(offenses(expected).is_empty());
        }
    }
    #[test]
    fn upper_case_follows_symbol_inspect() {
        // `:$'` inspects unquoted, and `[1..-2]` cuts its `'` off.
        for (source, expected) in [
            ("x = [:$', :a]\n", "x = %i[$' a]\n"),
            ("x = [:\"$'\", :a]\n", "x = %i[$' a]\n"),
            ("x = [:\"a'\", :b]\n", "x = %I[a' b]\n"),
        ] {
            assert_correction(&SymbolArray::default(), source, expected);
        }
    }
    #[test]
    fn original_source_columns_survive_unicode_and_normalizing_encoding_prefixes() {
        for source in [
            "x=\"é\"; [:one,:two]",
            "# encoding: UTF8-MAC\nx=\"e\u{301}\"; [:one,:two]",
        ] {
            let o = offenses(source);
            assert_eq!(o.len(), 1);
            assert_eq!(
                (o[0].line, o[0].col),
                if source.starts_with('#') {
                    (2, 9)
                } else {
                    (1, 8)
                }
            );
        }
    }
    #[test]
    fn pinned_bracket_diagnostic() {
        let o = offenses("# header\n  [:one, :two, :three]\n");
        assert_eq!(o.len(), 1);
        assert_eq!((o[0].line, o[0].col, o[0].end_line), (2, 3, 2));
        assert_eq!(o[0].message, "Use `%i` or `%I` for an array of symbols.");
    }
    #[test]
    fn pinned_accepts_fixed_threshold_dynamic_splats_and_blocks() {
        for s in [
            "[]",
            "[:one]",
            "[:one, :two, \"three\"]",
            "%i(one two three)",
            "%i[zero (one) [two] three[4] five[six] seven(8) nine(ten) ([]) [] ()]",
            "%I[one_#{two} three #{four}_five six#{seven}eight [nine_#{ten}]]",
            "[:one, :two, :\"space here\"]",
            "[:one, :\")\", :two, :\"(\", :\"]\"]",
            "[:one, :two, :\"[ ]\", :\"( )\"]",
            "%i(one [ ] two)",
            "%i[one ( ) two]",
            "[:one,*other]",
            "[:one,:\"#{effect}\"]",
            "foo [:bar,:baz] { qux }",
            "[:one, # comment\n :two]",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
    }
    #[test]
    fn ordered_exact_delimiter_exemption_and_pair_stripping() {
        for s in [
            "%i([ foo\\ bar)",
            "%i(] foo\\ bar)",
            "%i[( foo\\ bar]",
            "%i[) foo\\ bar]",
            "%i[[] ()]",
            "[:'[]', :'()']",
        ] {
            let o = offenses(s);
            assert_eq!(o.len(), usize::from(s.starts_with('[')), "{s}: {o:?}");
        }
        for s in [
            r"%i[foo\ bar (]",
            r"%i(foo\ bar [)",
            "[:'([)]', :foo]",
            "%I[foo\\ bar#{effect} baz]",
        ] {
            assert_eq!(offenses(s).len(), usize::from(s.starts_with('%')), "{s}");
        }
    }

    #[test]
    fn brackets_style_and_min_size() {
        let found = |cop: &SymbolArray, source: &str| {
            crate::pipeline::lint_str_with(&[cop], source)
                .into_iter()
                .map(|o| (o.line, o.col, o.message))
                .collect::<Vec<_>>()
        };
        let brackets = SymbolArray {
            brackets: true,
            min_size: 2,
            ..SymbolArray::default()
        };
        assert_eq!(
            found(&brackets, "%i[a b]\n"),
            [(1, 1, "Use `[:a, :b]` for an array of symbols.".into())]
        );
        assert_eq!(
            found(&brackets, "%i()\n"),
            [(1, 1, "Use `[]` for an array of symbols.".into())]
        );
        assert!(found(&brackets, "[:a, :b, :c]\n").is_empty());
        assert_correction(&brackets, "x = %i(a b)\n", "x = [:a, :b]\n");
        let three = SymbolArray {
            brackets: false,
            min_size: 3,
            ..SymbolArray::default()
        };
        assert!(found(&three, "[:a, :b]\n").is_empty());
        assert_eq!(found(&three, "[:a, :b, :c]\n").len(), 1);
        let zero = SymbolArray {
            brackets: false,
            min_size: 0,
            ..SymbolArray::default()
        };
        assert_eq!(found(&zero, "[:a]\n").len(), 1);
        assert!(found(&zero, "[]\n").is_empty());
    }

    #[test]
    fn percent_literal_delimiters_decide_the_written_delimiters() {
        let cop = SymbolArray {
            delimiters: crate::cops::style::PercentDelimiters::new(&[
                ("%i", ['{', '}']),
                ("%I", ['(', ')']),
            ]),
            ..SymbolArray::default()
        };
        for (source, corrected) in [
            ("[:a, :b]\n", "%i{a b}\n"),
            ("[:\"a{b\", :c]\n", "%i{a\\{b c}\n"),
            ("[:\"a{b}\", :c]\n", "%i{a{b} c}\n"),
            ("[:\"a(b)\", :\"\\tc\"]\n", "%I(a(b) \\tc)\n"),
        ] {
            assert_correction(&cop, source, corrected);
        }
    }

    #[test]
    fn delimiters_are_escaped_as_upstream_even_where_that_changes_the_code() {
        let with = |entries: &[(&str, [char; 2])]| SymbolArray {
            delimiters: crate::cops::style::PercentDelimiters::new(entries),
            ..SymbolArray::default()
        };
        // As many of each delimiter: none is escaped, so the rest of the
        // line becomes a comment, as with RuboCop.
        assert_correction(
            &SymbolArray::default(),
            "x = [:\"(]#[)\", :b]\n",
            "x = %i[(]#[) b]\n",
        );
        assert_correction(
            &with(&[("%i", ['<', '>'])]),
            "y = [:\"a>#<b\", :c]\n",
            "y = %i<a>#<b c>\n",
        );
        // The same delimiter twice is escaped twice, even where the edit
        // does not parse.
        let source = "[:\"a|b\", :c]\n";
        let found = correction_offenses(&with(&[("%i", ['|', '|'])]), source);
        let applied = crate::corrections::apply(source.as_bytes(), &found).unwrap();
        assert_eq!(applied.bytes, b"%i|a\\\\|b c|\n");
    }

    #[test]
    fn percent_capital_i_escapes_as_inspect_does() {
        // `inspect` escapes `#` only before `{`, `$` and `@`.
        assert_correction(
            &SymbolArray::default(),
            "z = [:\"\\ta#b\", :c]\n",
            "z = %I[\\ta#b c]\n",
        );
        // A symbol that `inspect` escapes so makes every symbol `%I`.
        assert_correction(
            &SymbolArray::default(),
            "z = [:\"a\\#{b\", :c]\n",
            "z = %I[a\\#{b c]\n",
        );
    }

    #[test]
    fn names_are_inspected_in_their_encoding() {
        // An all-ASCII name is a US-ASCII symbol: `\x01`, not `\u0001`.
        // With Prism, RuboCop's parser for Ruby 3.3 and later, a binary
        // file's names are binary, even one a Unicode escape forces.
        for (source, expected) in [
            ("v=[:\"\\x01\", :a]\n", "v=%I[\\x01 a]\n"),
            ("v=[:\"\\x7f\", :b]\n", "v=%I[\\x7F b]\n"),
            ("v=[:\"a\\u0000\", :e]\n", "v=%I[a\\x00 e]\n"),
            ("v=[:\"é\\x01\", :d]\n", "v=%I[é\\u0001 d]\n"),
            (
                "# encoding: binary\nx=[:\"\\u4e2d\",:two]\n",
                "# encoding: binary\nx=%I[\\xE4\\xB8\\xAD two]\n",
            ),
        ] {
            assert_correction(&SymbolArray::default(), source, expected);
        }
    }

    #[test]
    fn brackets_quote_names_in_their_encoding() {
        // `to_string_literal(c.value.to_s)`: an all-ASCII name is a
        // US-ASCII symbol's, inspected byte by byte.
        let brackets = SymbolArray {
            brackets: true,
            ..SymbolArray::default()
        };
        for (source, expected) in [
            ("v = %I[\\x01 a]\n", "v = [:\"\\x01\", :a]\n"),
            ("v = %I[\\x7f a]\n", "v = [:\"\\x7F\", :a]\n"),
            ("v = %I[a\\x00 b]\n", "v = [:\"a\\x00\", :b]\n"),
            (
                "v = %I[\\x01é \\x02]\n",
                "v = [:\"\\u0001é\", :\"\\x02\"]\n",
            ),
            (
                "# encoding: US-ASCII\nv = %I[\\x01 a]\n",
                "# encoding: US-ASCII\nv = [:\"\\x01\", :a]\n",
            ),
        ] {
            assert_correction(&brackets, source, expected);
        }
        let found = correction_offenses(&brackets, "v = %I[a\\x00 b]\n");
        assert_eq!(
            found[0].message,
            "Use `[:\"a\\x00\", :b]` for an array of symbols."
        );
    }

    #[test]
    fn corrects_as_rubocop_does() {
        for (before, after) in [
            ("[ :a,   :b ]\n", "%i[a b]\n"),
            (
                "[ :aa,  :b,\n\n    :b, :c\n  ]\n",
                "%i[aa b\n\n    b c\n  ]\n",
            ),
            ("[:a \\\n  , :b]\n", "%i[a\n  , b]\n"),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&super::SymbolArray::default(), before),
                after,
                "{before}"
            );
        }
    }
}
