//! `Style/RedundantFileExtensionInRequire` — omit Ruby feature extensions.
use super::file_api::argument;
use crate::{
    cops::{Cop, NodeContext},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct RedundantFileExtensionInRequire;
impl Cop for RedundantFileExtensionInRequire {
    fn name(&self) -> &'static str {
        "Style/RedundantFileExtensionInRequire"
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
        let Some(call) = node.as_call_node().filter(|c| {
            !c.is_safe_navigation()
                && c.receiver().is_none()
                && matches!(c.name().as_slice(), b"require" | b"require_relative")
        }) else {
            return;
        };
        let Some(string) = argument(&call).and_then(|n| n.as_string_node()) else {
            return;
        };
        if !string.unescaped().ends_with(b".rb") {
            return;
        }
        let content = string.content_loc();
        let raw = content.as_slice();
        // `escaped_extension?`
        if raw.get(raw.len().wrapping_sub(4)) == Some(&b'\\') {
            return;
        }
        let end = content.end_offset();
        let start = end.saturating_sub(3).max(content.start_offset());
        let correction = cx.corrections_requested().then(|| Correction {
            range: start..end,
            replacement: String::new(),
        });
        let (line, col) = file.line_col(start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: "Redundant `.rb` file extension detected.".into(),
            line,
            col,
            end_line: file.line_of(end.saturating_sub(1).max(start)),
            correction,
        });
    }
}
#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's style/redundant_file_extension_in_require_spec.rb
    //! (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};
    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == RedundantFileExtensionInRequire.name())
            .collect()
    }
    #[test]
    fn pinned_offenses_and_corrections() {
        let source = "require 'foo.rb'\nrequire_relative '../foo.rb'\n";
        let found = offenses(source);
        assert_eq!(found.len(), 2);
        for (o, position) in found.iter().zip([(1, 13), (2, 25)]) {
            assert_eq!((o.line, o.col), position);
            assert_eq!(o.message, "Redundant `.rb` file extension detected.");
        }
        assert_correction(
            &RedundantFileExtensionInRequire,
            source,
            "require 'foo'\nrequire_relative '../foo'\n",
        );
    }
    #[test]
    fn literal_spellings_headers_crlf_and_source_data_are_preserved() {
        for (before, after) in [
            ("'caf\u{e9}.rb'", "'caf\u{e9}'"),
            ("\"foo.rb\"", "\"foo\""),
            ("%q{dir/feature.rb}", "%q{dir/feature}"),
            ("%Q(dir/feature.rb)", "%Q(dir/feature)"),
            (r#""dir\x2ffeature.rb""#, r#""dir\x2ffeature""#),
            (r#""\u0066oo.rb""#, r#""\u0066oo""#),
            (r#""\061.rb""#, r#""\061""#),
            ("\"dir/\\\nfeature.rb\"", "\"dir/\\\nfeature\""),
        ] {
            for method in ["require", "require_relative"] {
                assert_correction(
                    &RedundantFileExtensionInRequire,
                    &format!("{method} {before}\n"),
                    &format!("{method} {after}\n"),
                );
            }
        }
        assert_correction(
            &RedundantFileExtensionInRequire,
            "\u{feff}# encoding: UTF-8\r\nrequire_relative 'feature.rb'\r\np __LINE__\r\n__END__\r\nraw\r\n",
            "\u{feff}# encoding: UTF-8\r\nrequire_relative 'feature'\r\np __LINE__\r\n__END__\r\nraw\r\n",
        );
    }
    #[test]
    fn escaped_suffix_exemption_matches_reference_source_range() {
        // The reference's final-three-source-byte range can itself follow
        // a backslash even when the decoded extension has no backslash.
        assert!(offenses(r#"require "foo.r\x62""#).is_empty());
        let found = offenses(r#"require_relative "foo.r\u0062""#);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (1, 27));
    }
    #[test]
    fn pinned_negatives_and_lookalikes() {
        for source in [
            r"require 'foo\.rb'",
            r"require 'foo\\.rb'",
            "require 'foo.so'",
            "require_relative '../foo.so'",
            "require 'foo'",
            "require_relative '../foo'",
            "require name",
            "require_relative name",
            "Kernel.require 'foo.rb'",
            "::Kernel.require_relative 'foo.rb'",
            "self.require 'foo.rb'",
            "loader&.require 'foo.rb'",
            "require :foo",
            "require 'foo.rb', extra",
            "require 'foo.rb', &block",
            "require",
            "require *['foo.rb']",
            "require \"#{name}.rb\"",
            "require_relative(path: 'foo.rb')",
            "load 'foo.rb'",
            "require = 'foo.rb'; require",
            "require 'foo.RB'",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn corrects_as_rubocop_does() {
        for (before, after) in [
            (
                "def require(path); path; end\nrequire 'a.rb'\n",
                "def require(path); path; end\nrequire 'a'\n",
            ),
            ("require \"a\\x2erb\"\n", "require \"a\\x2\"\n"),
            ("require '.rb'\n", "require ''\n"),
            (
                "require_relative('a.rb.rb') { b }\n",
                "require_relative('a') { b }\n",
            ),
            ("require \"a#b.rb\"\n", "require \"a#b\"\n"),
            ("require %q(a.rb)\n", "require %q(a)\n"),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(
                    &super::RedundantFileExtensionInRequire,
                    before
                ),
                after,
                "{before}"
            );
        }
    }
}
