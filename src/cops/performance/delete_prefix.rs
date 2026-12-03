//! `Performance/DeletePrefix`: `str.sub(/\Aprefix/, '')`, which
//! `str.delete_prefix('prefix')` does faster (Ruby 2.5 and newer); and
//! `gsub`, `sub!`, `gsub!`. Ported from rubocop-performance (MIT License,
//! Copyright (c) 2012-26 Bozhidar Batsov), with `Performance/DeleteSuffix`,
//! which shares its code.
use ruby_prism::Node;

use super::regexp_metacharacter as metacharacter;
use crate::{
    cops::{
        Cop, NodeContext, ast,
        settings::{Kind, Setting, Values},
        style::correction,
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

pub struct DeletePrefix {
    /// `SafeMultiline`: `^prefix` matches after any line break, so only
    /// `\Aprefix` counts.
    safe_multiline: bool,
}

impl Default for DeletePrefix {
    fn default() -> Self {
        DeletePrefix {
            safe_multiline: true,
        }
    }
}

pub(super) const SAFE_MULTILINE: Setting = Setting {
    name: "safe_multiline",
    kind: Kind::Flag,
};

/// Which end of the string a cop deletes.
#[derive(Clone, Copy)]
pub(super) enum Affix {
    Prefix,
    Suffix,
}

impl Cop for DeletePrefix {
    fn name(&self) -> &'static str {
        "Performance/DeletePrefix"
    }

    fn settings(&self) -> &'static [Setting] {
        &[SAFE_MULTILINE]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(DeletePrefix {
            safe_multiline: values.flag("safe_multiline").unwrap_or(self.safe_multiline),
        }))
    }

    // `Safe: false`: `Pathname` has `sub` but not `delete_prefix`.
    fn unsafe_fixes(&self) -> bool {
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
        check(
            self,
            Affix::Prefix,
            self.safe_multiline,
            node,
            cx,
            file,
            out,
        );
    }
}

/// `(call $!nil? ${:gsub :gsub! :sub :sub!} (regexp (str $#literal_at_start?)
/// (regopt)) (str $_))` with an empty replacement, and `literal_at_end?` for
/// a suffix.
pub(super) fn check<'pr>(
    cop: &dyn Cop,
    affix: Affix,
    safe_multiline: bool,
    node: &Node<'pr>,
    cx: &NodeContext<'_, 'pr>,
    file: &SourceFile,
    out: &mut Vec<Offense>,
) {
    let Some(call) = node.as_call_node() else {
        return;
    };
    let bad = call.name().as_slice();
    let good = match (affix, bad) {
        (Affix::Prefix, b"gsub" | b"sub") => "delete_prefix",
        (Affix::Prefix, b"gsub!" | b"sub!") => "delete_prefix!",
        (Affix::Suffix, b"gsub" | b"sub") => "delete_suffix",
        (Affix::Suffix, b"gsub!" | b"sub!") => "delete_suffix!",
        _ => return,
    };
    let Some(receiver) = call.receiver() else {
        return;
    };
    let [regexp, replacement] = &ast::call_arguments(&call)[..] else {
        return;
    };
    // `(str "")`: an empty `''` or `""`. An empty heredoc or `%q()`, or a
    // lone line continuation, is a `dstr` in RuboCop's AST.
    let Some(replacement) = replacement.as_string_node() else {
        return;
    };
    if !replacement.unescaped().is_empty()
        || !replacement
            .opening_loc()
            .is_some_and(|o| matches!(o.as_slice(), b"'" | b"\""))
        || replacement.content_loc().as_slice().contains(&b'\n')
    {
        return;
    }
    // `(regexp (str ...) (regopt))`: no options, and one `str`, which the
    // pinned translator makes of Prism's decoded source unless a line break
    // other than a continuation splits it.
    let Some(regexp) = regexp.as_regular_expression_node() else {
        return;
    };
    if regexp.closing_loc().as_slice().len() != 1 || !one_line(regexp.content_loc().as_slice()) {
        return;
    }
    let Ok(source) = std::str::from_utf8(regexp.unescaped()) else {
        return;
    };
    let literal = match affix {
        Affix::Prefix => metacharacter::literal_at_start(source, safe_multiline),
        Affix::Suffix => metacharacter::literal_at_end(source, safe_multiline),
    };
    if !literal {
        return;
    }
    let Some(selector) = call.message_loc() else {
        return;
    };
    let correction = cx.corrections_requested().then(|| {
        let text = match affix {
            Affix::Prefix => metacharacter::drop_start_metacharacter(source),
            Affix::Suffix => metacharacter::drop_end_metacharacter(source),
        };
        let (value, binary) =
            correction::interpret_string_escapes(text, file.match_pattern_binary())?;
        let literal = correction::to_string_literal_as(&value, file, binary)?;
        let dot = call.call_operator_loc()?;
        let receiver = String::from_utf8_lossy(receiver.location().as_slice());
        let dot = String::from_utf8_lossy(dot.as_slice());
        Some(Correction {
            range: node.location().start_offset()..ast::source_end(node),
            replacement: format!("{receiver}{dot}{good}({literal})"),
        })
    });
    let (line, col) = file.line_col(selector.start_offset());
    out.push(Offense {
        cop: cop.name(),
        severity: cop.severity(),
        line,
        col,
        end_line: line,
        message: format!(
            "Use `{good}` instead of `{}`.",
            String::from_utf8_lossy(bad)
        ),
        correction: correction.flatten(),
    });
}

/// Whether a regexp's raw content is one line: no line break, other than a
/// `\`-continuation, with more after it.
fn one_line(raw: &[u8]) -> bool {
    let mut i = 0;
    while i < raw.len() {
        match raw[i] {
            // A continuation is `\` and a line break, `\r\n` too.
            b'\\' if raw[i + 1..].starts_with(b"\r\n") => i += 3,
            b'\\' => i += 2,
            b'\n' if i + 1 < raw.len() => return false,
            _ => i += 1,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::{
        performance::DeleteSuffix,
        testing::{assert_correction, correction_offenses},
    };

    fn found(cop: &dyn Cop, source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(cop, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn deletes_a_literal_prefix_or_suffix() {
        // Ported from rubocop-performance's delete_prefix_spec.rb and
        // delete_suffix_spec.rb (MIT License, Copyright (c) 2012-26 Bozhidar
        // Batsov).
        let prefix = DeletePrefix::default();
        let suffix = DeleteSuffix::default();
        for (cop, before, after, message) in [
            (
                &prefix as &dyn Cop,
                "str.gsub(/\\Aprefix/, '')",
                "str.delete_prefix('prefix')",
                "Use `delete_prefix` instead of `gsub`.",
            ),
            (
                &prefix,
                "str.gsub!(/\\Aprefix/, '')",
                "str.delete_prefix!('prefix')",
                "Use `delete_prefix!` instead of `gsub!`.",
            ),
            (
                &prefix,
                "str&.sub(/\\Aprefix/, '')",
                "str&.delete_prefix('prefix')",
                "Use `delete_prefix` instead of `sub`.",
            ),
            (
                &prefix,
                "str.sub!(/\\A\\./, '')",
                "str.delete_prefix!('.')",
                "Use `delete_prefix!` instead of `sub!`.",
            ),
            (
                &prefix,
                "str.sub(/\\A\\n/, '')",
                "str.delete_prefix(\"\\n\")",
                "Use `delete_prefix` instead of `sub`.",
            ),
            (
                &suffix,
                "str.gsub(/suffix\\z/, '')",
                "str.delete_suffix('suffix')",
                "Use `delete_suffix` instead of `gsub`.",
            ),
            (
                &suffix,
                "str.sub!(/suffix\\z/, \"\")",
                "str.delete_suffix!('suffix')",
                "Use `delete_suffix!` instead of `sub!`.",
            ),
            // Not from the specs: Prism's decoded source, as the AST has it.
            (
                &prefix,
                "str.sub(/\\A\\cx/, '')",
                "str.delete_prefix(\"\\u0018\")",
                "Use `delete_prefix` instead of `sub`.",
            ),
            (
                &prefix,
                "str.sub(/\\Afoo\\/bar/, '') { }",
                "str.delete_prefix('foo/bar') { }",
                "Use `delete_prefix` instead of `sub`.",
            ),
        ] {
            let source = format!("{before}\n");
            let col =
                before.find("sub").unwrap() as u32 + if before.contains("gsub") { 0 } else { 1 };
            assert_eq!(
                found(cop, &source),
                [(1, col, message.to_owned())],
                "{before}"
            );
            assert_correction(cop, &source, &format!("{after}\n"));
        }
    }

    #[test]
    fn writes_bytes_past_ascii_as_ruby_encodes_them() {
        let prefix = DeletePrefix::default();
        for (before, after) in [
            (
                "str.sub(/\\A\\xEF\\xBB\\xBF/, '')",
                "str.delete_prefix(\"\\xEF\\xBB\\xBF\")",
            ),
            (
                "str.sub(/\\A\\xc3\\xa9/, '')",
                "str.delete_prefix(\"\\xC3\\xA9\")",
            ),
            ("str.sub(/\\A\\x41/, '')", "str.delete_prefix('A')"),
            (
                "str.sub(/\\Afoo\\\r\nbar/, '')",
                "str.delete_prefix('foobar')",
            ),
        ] {
            assert_correction(&prefix, &format!("{before}\n"), &format!("{after}\n"));
        }
        assert_eq!(
            correction::interpret_string_escapes("\\xc3\\xa9\\u00e9", false),
            None
        );
        assert_eq!(
            correction::interpret_string_escapes("a\\x41\\u0042\\.\\t\\cx\\101\\9", false),
            Some((b"aAB.\tcxA\0".to_vec(), false))
        );
    }

    #[test]
    fn needs_a_literal_anchored_regexp_and_an_empty_str() {
        let prefix = DeletePrefix::default();
        for source in [
            "str.gsub(/^prefix/, '')",
            "str.gsub(/\\Aprefix/i, '')",
            "str.gsub(/\\Apre.fix/, '')",
            "str.gsub(/\\Aprefix/, 'x')",
            "str.gsub(/\\Aprefix/, %q())",
            "str.gsub(/\\Aprefix/, <<~E)\nE",
            "str.gsub(/\\A\\é/, '')",
            "str.gsub(/\\Aa\nb/, '')",
            "str.gsub(/\\A#{x}/, '')",
            "gsub(/\\Aprefix/, '')",
            "str.gsub(/\\Aprefix/, '', 1)",
            "str.gsub(/prefix\\z/, '')",
        ] {
            assert!(
                found(&prefix, &format!("{source}\n")).is_empty(),
                "{source}"
            );
        }
        let unsafe_multiline = DeletePrefix {
            safe_multiline: false,
        };
        assert_eq!(
            found(&unsafe_multiline, "str.sub(/^prefix/, '')\n").len(),
            1
        );
        assert!(found(&DeleteSuffix::default(), "str.sub(/suffix$/, '')\n").is_empty());
    }
}
