//! `Performance/StringInclude`: a match with a regexp of literal characters
//! only (`str.match?(/ab/)`, `/ab/ =~ str`, `str !~ /ab/`), which
//! `str.include?('ab')` does faster. Ported from rubocop-performance (MIT
//! License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use super::regexp_metacharacter::{self as metacharacter, Anchor};
use crate::{
    cops::{Cop, NodeContext},
    offense::Offense,
    source::SourceFile,
};

#[derive(Default)]
pub struct StringInclude;

impl Cop for StringInclude {
    fn name(&self) -> &'static str {
        "Performance/StringInclude"
    }

    // `SafeAutoCorrect: false`: the receiver may be nil or have no `include?`.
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
        metacharacter::check_literal_match(self, Anchor::Anywhere, true, node, cx, file, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(&StringInclude, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn uses_include_instead_of_a_literal_match() {
        // Ported from rubocop-performance's string_include_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        let message = |negation: &str| {
            format!(
                "Use `{negation}String#include?` instead of a regex match with literal-only pattern."
            )
        };
        let mut cases = vec![
            (
                "/abc/ === 'str'".to_owned(),
                "'str'.include?('abc')".to_owned(),
            ),
            ("/ /.match?(content)".into(), "content.include?(' ')".into()),
            ("str !~ /abc/".into(), "!str.include?('abc')".into()),
            ("str&.match?(/abc/)".into(), "str&.include?('abc')".into()),
            // Also: a regexp on both sides, a block, and the negation that
            // `&.` loses.
            ("/a/.match?(/b/)".into(), "/a/.include?('b')".into()),
            ("/a/ =~ /b/".into(), "/b/.include?('a')".into()),
            ("/a/ === /b/".into(), "/b/.include?('a')".into()),
            ("/a/ !~ /b/".into(), "!/a/.include?('b')".into()),
            ("s.match(/a/) { }".into(), "s.include?('a') { }".into()),
            ("s::match(/a/)".into(), "s::include?('a')".into()),
            ("s&.!~(/a/)".into(), "s&.include?('a')".into()),
        ];
        for method in [".match?", " =~", ".match"] {
            for (regexp, literal) in [
                ("abc", "'abc'"),
                (r"\e", r#""\e""#),
                (r"\t", r#""\t""#),
                (r"\.", "'.'"),
                (r"\|", "'|'"),
                (r"\y", "'y'"),
                (r"\\", r"'\\'"),
            ] {
                cases.push((
                    format!("str{method} /{regexp}/"),
                    format!("str.include?({literal})"),
                ));
                cases.push((
                    format!("/{regexp}/{method} 'str'"),
                    format!("'str'.include?({literal})"),
                ));
            }
        }
        for (before, after) in cases {
            let source = format!("{before}\n");
            let negation = if after.starts_with('!') { "!" } else { "" };
            assert_eq!(found(&source), [(1, 1, message(negation))], "{before}");
            assert_correction(&StringInclude, &source, &format!("{after}\n"));
        }
    }

    #[test]
    fn leaves_other_matches_alone() {
        // Ported from rubocop-performance's string_include_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "str.match?(/prefix./)",
            "/prefix$/ =~ str",
            r"str =~ /\w/",
            r"/\A/.match(str)",
            "str === /abc/",
            "/abc[de]/ === str",
            r"expect(subject.spin).to match(/\A\n/)",
            // Also: options, no literal, other arguments and receivers.
            "str =~ /abc/i",
            "str =~ //",
            "str =~ /é/",
            "/abc/ !~ str",
            "/abc/&.match?(str)",
            "/abc/.match",
            "str.match?(/abc/, 1)",
            "match?(/abc/)",
        ] {
            assert!(found(&format!("{source}\n")).is_empty(), "{source}");
        }
    }
}
