//! `Performance/StartWith`: a regexp match anchored to the start of the
//! string (`str.match?(/\Aab/)`, `/\Aab/ =~ str`), which
//! `str.start_with?('ab')` does faster. Ported from rubocop-performance (MIT
//! License, Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use super::regexp_metacharacter::{self as metacharacter, Anchor, SAFE_MULTILINE};
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Setting, Values},
    },
    offense::Offense,
    source::SourceFile,
};

pub struct StartWith {
    /// `SafeMultiline`: `^ab` matches after any line break, so only `\Aab`
    /// counts.
    safe_multiline: bool,
}

impl Default for StartWith {
    fn default() -> Self {
        StartWith {
            safe_multiline: true,
        }
    }
}

impl Cop for StartWith {
    fn name(&self) -> &'static str {
        "Performance/StartWith"
    }

    fn settings(&self) -> &'static [Setting] {
        &[SAFE_MULTILINE]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(StartWith {
            safe_multiline: values.flag("safe_multiline").unwrap_or(self.safe_multiline),
        }))
    }

    // `SafeAutoCorrect: false`: the receiver may have no `start_with?`.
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
        metacharacter::check_anchored_match(
            self,
            Anchor::Start,
            self.safe_multiline,
            node,
            cx,
            file,
            out,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    const MESSAGE: &str = "Use `String#start_with?` instead of a regex match anchored to the beginning of the string.";

    fn found(cop: &StartWith, source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(cop, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn uses_start_with_instead_of_an_anchored_match() {
        // Ported from rubocop-performance's start_with_spec.rb (MIT License,
        // Copyright (c) 2012-26 Bozhidar Batsov).
        let cop = StartWith::default();
        for (before, after) in [
            ("str.match?(/\\Aabc/)", "str.start_with?('abc')"),
            ("/\\Aabc/.match?(str)", "str.start_with?('abc')"),
            ("str =~ /\\Aabc/", "str.start_with?('abc')"),
            ("/\\Aabc/ =~ str", "str.start_with?('abc')"),
            ("str.match(/\\Aabc/)", "str.start_with?('abc')"),
            ("/\\Aabc/.match(str)", "str.start_with?('abc')"),
            ("/\\Aabc/ =~ /\\Adef/", "/\\Adef/.start_with?('abc')"),
            ("/\\Aabc/.=~(/\\Adef/)", "/\\Aabc/.start_with?('def')"),
            ("str&.match?(/\\Aabc/)", "str&.start_with?('abc')"),
            ("str.match?(/\\A\\n/)", "str.start_with?(\"\\n\")"),
            ("str.match?(/\\A\\./)", "str.start_with?('.')"),
        ] {
            let source = format!("{before}\n");
            assert_eq!(
                found(&cop, &source),
                [(1, 1, MESSAGE.to_owned())],
                "{before}"
            );
            assert_correction(&cop, &source, &format!("{after}\n"));
        }
        let unsafe_multiline = StartWith {
            safe_multiline: false,
        };
        assert_correction(
            &unsafe_multiline,
            "str.match?(/^abc/)\n",
            "str.start_with?('abc')\n",
        );
    }

    #[test]
    fn leaves_other_matches_alone() {
        let cop = StartWith::default();
        for source in [
            "str.match?(/^abc/)\n",
            "str.match?(/\\Aa.c/)\n",
            "str.match?(/abc\\z/)\n",
            "str.match(/\\Aabc/, 1)\n",
            "str.start_with?('abc')\n",
            // Unlike EndWith's, no alternative matches a match without an
            // argument.
            "/\\Aabc/.match\n",
            "/\\Aabc/&.match?(str)\n",
            "/\\Aabc/i.match?(str)\n",
        ] {
            assert!(found(&cop, source).is_empty(), "{source}");
        }
    }
}
