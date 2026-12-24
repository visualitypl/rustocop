//! `Style/RedundantCurrentDirectoryInPath` — trim require_relative's ./ prefix.
use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct RedundantCurrentDirectoryInPath;
impl Cop for RedundantCurrentDirectoryInPath {
    fn name(&self) -> &'static str {
        "Style/RedundantCurrentDirectoryInPath"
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
        let Some(call) = node
            .as_call_node()
            .filter(|c| !c.is_safe_navigation() && c.name().as_slice() == b"require_relative")
        else {
            return;
        };
        let Some(first) = ast::call_arguments(&call).into_iter().next() else {
            return;
        };
        let segment = if let Some(string) = first.as_interpolated_string_node() {
            string.parts().iter().next()
        } else {
            first.as_string_node().map(|string| string.as_node())
        };
        let Some(string) = segment.as_ref().and_then(Node::as_string_node) else {
            return;
        };
        let length = prefix_length(string.unescaped());
        if length == 0 {
            return;
        }
        // The first `./` in the argument's source, as RuboCop looks for it.
        let Some(index) = memchr::memmem::find(first.location().as_slice(), b"./") else {
            return;
        };
        let start = first.location().start_offset() + index;
        let end = (start + length).min(file.bytes.len());
        let (line, col) = file.line_col(start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: "Remove the redundant current directory path.".into(),
            line,
            col,
            end_line: file.line_of(end.saturating_sub(1).max(start)),
            correction: cx.corrections_requested().then(|| Correction {
                range: start..end,
                replacement: String::new(),
            }),
        });
    }
}
fn prefix_length(path: &[u8]) -> usize {
    if !path.starts_with(b"./") {
        return 0;
    }
    1 + path[1..].iter().take_while(|&&b| b == b'/').count()
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's style/redundant_current_directory_in_path_spec.rb
    //! (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::cops::testing::fix_until_stable;
    use crate::{
        cops::testing::{assert_correction, correction_offenses},
        pipeline::lint_str,
    };

    #[test]
    fn any_receiver_and_path_is_corrected() {
        for (before, after) in [
            (
                "loader.require_relative './a'",
                "loader.require_relative 'a'",
            ),
            ("require_relative './a', x()", "require_relative 'a', x()"),
            (
                "require_relative('./a') { b }",
                "require_relative('a') { b }",
            ),
            ("require_relative \"./#{a}\"", "require_relative \"#{a}\""),
            ("require_relative './'", "require_relative ''"),
            (
                "Kernel = 1; require_relative './a'",
                "Kernel = 1; require_relative 'a'",
            ),
        ] {
            assert_correction(&RedundantCurrentDirectoryInPath, before, after);
        }
        for source in [
            "require_relative \"\\x2e/feature\"",
            "require_relative <<~PATH\n ./feature\nPATH\n",
        ] {
            assert!(correction_offenses(&RedundantCurrentDirectoryInPath, source).is_empty());
        }
    }
    #[test]
    fn preserves_spelling_headers_crlf_and_literal_interpolation() {
        for receiver in ["", "Kernel.", "::Kernel."] {
            for (literal, fixed) in [
                ("%Q(./dir/#{name})", "%Q(dir/#{name})"),
                ("%q{./dir/\\'file}", "%q{dir/\\'file}"),
                ("\"./dir\\x2ffeature\"", "\"dir\\x2ffeature\""),
            ] {
                assert_correction(
                    &RedundantCurrentDirectoryInPath,
                    &format!("{receiver}require_relative {literal}\n"),
                    &format!("{receiver}require_relative {fixed}\n"),
                );
            }
        }
        assert_correction(
            &RedundantCurrentDirectoryInPath,
            "\u{feff}# encoding: UTF-8\r\nrequire_relative './feature'\r\np __LINE__\r\n__END__\r\nraw\r\n",
            "\u{feff}# encoding: UTF-8\r\nrequire_relative 'feature'\r\np __LINE__\r\n__END__\r\nraw\r\n",
        );
    }
    #[test]
    fn pinned_offenses_and_corrections() {
        for (before, after, col) in [
            ("'./path/to/feature'", "'path/to/feature'", 19),
            ("'./path/#{to}/feature'", "'path/#{to}/feature'", 19),
            ("\"./path/#{to}/feature\"", "\"path/#{to}/feature\"", 19),
            ("'.///./../path/to/feature'", "'../path/to/feature'", 19),
            ("%q(./path/to/feature)", "%q(path/to/feature)", 21),
        ] {
            let source = format!("# header\n  require_relative {before}\n");
            let found = correction_offenses(&RedundantCurrentDirectoryInPath, &source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!(
                (found[0].line, found[0].col, found[0].end_line),
                (2, col + 2, 2)
            );
            assert_eq!(
                found[0].message,
                "Remove the redundant current directory path."
            );
            assert_eq!(
                fix_until_stable(&RedundantCurrentDirectoryInPath, &source),
                format!("# header\n  require_relative {after}\n"),
            );
        }
    }
    #[test]
    fn pinned_no_offense_and_lookalikes() {
        for source in [
            "require_relative '../path/to/feature'",
            "require_relative '.path'",
            "require_relative 'p/t/feature'",
            "require_relative 'path/to/feature'",
            "require_relative \"path/#{to}/feature\"",
            "do_something './path/to/feature'",
            "do_something",
            "require_relative",
            "require_relative path",
            "require_relative :path",
            "require_relative \"#{prefix}./feature\"",
            "loader&.require_relative './feature'",
        ] {
            assert!(
                !lint_str(source)
                    .iter()
                    .any(|o| o.cop == "Style/RedundantCurrentDirectoryInPath"),
                "{source}"
            );
        }
    }
}
