//! `Style/RedundantRegexpArgument` — deterministic regexp arguments.
use crate::{
    cops::{Companions, Cop, NodeContext, performance::regexp_metacharacter::deterministic},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
#[derive(Default)]
pub struct RedundantRegexpArgument {
    /// Style/StringLiterals is enabled with `double_quotes`.
    double_quotes: bool,
}
impl Cop for RedundantRegexpArgument {
    fn name(&self) -> &'static str {
        "Style/RedundantRegexpArgument"
    }
    fn with_companions(&self, companions: &Companions) -> Option<Box<dyn Cop>> {
        Some(Box::new(Self {
            double_quotes: companions.double_quotes,
        }))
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
        let Some(call) = node.as_call_node() else {
            return;
        };
        if !METHODS.contains(&call.name().as_slice()) {
            return;
        }
        let Some(args) = call.arguments() else { return };
        let Some(first) = args.arguments().iter().next() else {
            return;
        };
        let Some(regexp) = first.as_regular_expression_node() else {
            return;
        };
        if regexp.closing_loc().as_slice().len() != 1
            || regexp.unescaped() == b" "
            || !std::str::from_utf8(regexp.location().as_slice()).is_ok_and(deterministic)
        {
            return;
        }
        let Ok(content) = std::str::from_utf8(regexp.unescaped()) else {
            return;
        };
        let prefer = preferred(content, !self.double_quotes);
        let loc = regexp.location();
        let (line, col) = file.line_col(loc.start_offset());
        let correction = cx.corrections_requested().then(|| Correction {
            range: loc.start_offset()..loc.end_offset(),
            replacement: prefer.clone(),
        });
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: format!(
                "Use string `{prefer}` as argument instead of regexp `{}`.",
                String::from_utf8_lossy(loc.as_slice())
            ),
            line,
            col,
            end_line: file.last_line_of(loc),
            correction,
        });
    }
}
const METHODS: &[&[u8]] = &[
    b"byteindex",
    b"byterindex",
    b"gsub",
    b"gsub!",
    b"partition",
    b"rpartition",
    b"scan",
    b"split",
    b"start_with?",
    b"sub",
    b"sub!",
];
/// `preferred_argument`: the string for the `content` of a regexp. A string
/// with a quote in it is single-quoted and one with a backslash is
/// double-quoted; any other has the quotes of Style/StringLiterals.
fn preferred(content: &str, single_quotes: bool) -> String {
    let mut chars = content.chars();
    let mut value = String::new();
    while let Some(c) = chars.next() {
        if c != '\\' {
            value.push(c);
            continue;
        }
        let Some(next) = chars.next() else { break };
        if "acCefMn\"'\\tbruvx01234567".contains(next) {
            value.push('\\')
        }
        value.push(next);
    }
    if value.contains('"') {
        // As in RuboCop, a `\'` gets a second backslash here.
        let value = value.replace('\'', "\\'").replace("\\\"", "\"");
        return format!("'{value}'");
    }
    if value.contains('\'') {
        let mut escaped = String::new();
        let mut slashes = 0;
        for c in value.chars() {
            if c == '\'' && slashes % 2 == 0 {
                escaped.push('\\');
            }
            escaped.push(c);
            slashes = if c == '\\' { slashes + 1 } else { 0 };
        }
        return format!("'{escaped}'");
    }
    if single_quotes && !value.contains('\\') {
        return format!("'{value}'");
    }
    // `escape_interpolation_like_text`
    for sigil in ["{", "$", "@"] {
        value = value.replace(&format!("#{sigil}"), &format!("\\#{sigil}"));
    }
    format!("\"{value}\"")
}
#[cfg(test)]
mod tests {
    //! Ported from RuboCop redundant_regexp_argument_spec.rb (MIT, Copyright
    //! (c) 2012-26 Bozhidar Batsov), with double quotes.
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};
    #[test]
    fn corrects_as_rubocop() {
        crate::cops::testing::assert_correction(
            &super::RedundantRegexpArgument {
                double_quotes: true,
            },
            "foo.split(/,/)\n",
            "foo.split(\",\")\n",
        );
    }
    fn offenses(s: &str) -> Vec<Offense> {
        crate::pipeline::lint_str_with(
            &[&RedundantRegexpArgument {
                double_quotes: true,
            }],
            s,
        )
        .into_iter()
        .filter(|o| o.cop == "Style/RedundantRegexpArgument")
        .collect()
    }
    #[test]
    fn pinned_methods_and_exact_diagnostics() {
        assert_eq!(offenses("'foo'.split(/\u{000b}/)").len(), 1);
        for method in [
            "byteindex",
            "byterindex",
            "gsub",
            "gsub!",
            "partition",
            "rpartition",
            "scan",
            "split",
            "start_with?",
            "sub",
            "sub!",
        ] {
            for op in [".", "&."] {
                let s = format!("\n  'foo'{op}{method}(/f/)\n");
                let found = offenses(&s);
                assert_eq!(found.len(), 1, "{s}");
                assert_eq!(
                    (found[0].line, found[0].col),
                    (2, (9 + op.len() + method.len()) as u32)
                );
                assert_eq!(
                    found[0].message,
                    "Use string `\"f\"` as argument instead of regexp `/f/`."
                );
            }
        }
    }
    #[test]
    fn pinned_no_offense_lookalikes() {
        for s in [
            "hash[/regexp/]",
            "hash[/regexp/] = value",
            "'x'.split('x')",
            "'x'.split(/x+/)",
            "'x'.split(/x/i)",
            "'x'.split(/x/x)",
            "'x'.split(/ /)",
            "'x'.split(/#{x}/)",
            "'x'.split(/(x)/)",
            "'x'.split(/\\1/)",
            "'x'.split(/x/n)",
            "'x'.split(/x/u)",
            "'x'.split(%r{x})",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
    }
    #[test]
    fn canonical_match_state_preserving_literal_corrections() {
        for method in ["scan", "sub", "gsub", "sub!", "gsub!"] {
            let tail = if method == "scan" { "" } else { ", \"x\"" };
            let s = format!("\"foo\".{method}(/f/{tail})");
            let after = format!("\"foo\".{method}(\"f\"{tail})");
            assert_correction(
                &RedundantRegexpArgument {
                    double_quotes: true,
                },
                &s,
                &after,
            );
        }
    }
    #[test]
    fn single_quotes_of_string_literals_are_followed_where_the_string_allows_both() {
        // RuboCop's examples for `Style/StringLiterals` with `single_quotes`.
        let cop = RedundantRegexpArgument {
            double_quotes: false,
        };
        for (source, prefer) in [
            ("'foo'.split(/f/)", "'f'"),
            // A backslash escape needs double quotes, and a quote single ones.
            ("'foo'.split(/\\n/)", "\"\\n\""),
            ("'foo'.split(/\"/)", "'\"'"),
            // Also: what the parser has decoded, and an escaped quote next to
            // another one.
            ("'foo'.split(/\\cA/)", "\"\\x01\""),
            ("'foo'.split(/a\\\nb/)", "'ab'"),
            ("'foo'.split(/\\é/)", "'é'"),
            ("'foo'.split(/\\'\"/)", "'\\\\'\"'"),
        ] {
            let found = correction_offenses(&cop, source);
            let message = format!(
                "Use string `{prefer}` as argument instead of regexp `{}`.",
                &source[12..source.len() - 1]
            );
            assert_eq!(found[0].message, message, "{source}");
        }
        assert_correction(&cop, "\"foo\".scan(/f/)", "\"foo\".scan('f')");
    }
}
