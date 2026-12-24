//! `Style/SingleLineDoEndBlock` — a `do`...`end` block on several lines.
use crate::{
    cops::{Cop, NodeContext},
    corrections::Edit,
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct SingleLineDoEndBlock;
impl Cop for SingleLineDoEndBlock {
    fn name(&self) -> &'static str {
        "Style/SingleLineDoEndBlock"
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
        let (owner, open, close, parameters, body) = if let Some(b) = node.as_block_node() {
            let Some(owner) = cx.parent() else {
                return;
            };
            (
                owner,
                b.opening_loc(),
                b.closing_loc(),
                b.parameters(),
                b.body(),
            )
        } else if let Some(l) = node.as_lambda_node() {
            (node, l.opening_loc(), l.closing_loc(), None, l.body())
        } else {
            return;
        };
        if open.as_slice() != b"do"
            || file.line_of(open.start_offset()) != file.line_of(close.start_offset())
        {
            return;
        }
        // Upstream offenses compare only line/column, not highlight length.
        // Receiver blocks can share their owner's start with an outer block.
        // Keep the outer highlight; the next pass corrects the inner block.
        if cx.ancestors().any(|ancestor| {
            if ancestor.location().start_offset() != owner.location().start_offset() {
                return false;
            }
            let block = if let Some(call) = ancestor.as_call_node() {
                call.block().and_then(|b| b.as_block_node())
            } else if let Some(call) = ancestor.as_super_node() {
                call.block().and_then(|b| b.as_block_node())
            } else if let Some(call) = ancestor.as_forwarding_super_node() {
                call.block()
            } else {
                None
            };
            block.is_some_and(|b| {
                b.opening_loc().start_offset() != open.start_offset()
                    && b.opening_loc().as_slice() == b"do"
                    && file.line_of(b.opening_loc().start_offset())
                        == file.line_of(b.closing_loc().start_offset())
            })
        }) {
            return;
        }
        let (line, col) = file.line_col(owner.location().start_offset());
        let block_line = file.line_of(open.start_offset());
        let correction = cx
            .corrections_requested()
            .then(|| {
                // `do_line`
                let range = |l: &ruby_prism::Location<'_>| l.start_offset()..l.end_offset();
                let line = parameters
                    .and_then(|p| p.as_block_parameters_node())
                    .filter(|p| p.parameters().is_some() || !p.locals().is_empty())
                    .map_or(range(&open), |p| range(&p.location()));
                let mut edits = vec![Edit::After(line, "\n".to_owned())];
                if let Some(end) = body.and_then(|body| trailing_heredoc(&body, file)) {
                    edits.push(Edit::Replace(range(&close), String::new()));
                    edits.push(Edit::After(end..end, "\nend".to_owned()));
                } else {
                    edits.push(Edit::Before(range(&close), "\n".to_owned()));
                }
                Correction::from_edits(file, edits)
            })
            .flatten();
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: "Prefer multiline `do`...`end` block.".into(),
            line,
            col,
            end_line: block_line,
            correction,
        });
    }
}

/// The end of the last heredoc of a block's body, without its line break.
fn trailing_heredoc(body: &Node<'_>, file: &SourceFile) -> Option<usize> {
    struct Last(usize);
    impl<'pr> crate::cops::walk::NodeVisitor<'pr> for Last {
        fn enter(&mut self, node: Node<'pr>) {
            if !crate::cops::ast::is_heredoc(&node) {
                return;
            }
            let closing = match node {
                Node::StringNode { .. } => node.as_string_node().unwrap().closing_loc(),
                Node::InterpolatedStringNode { .. } => {
                    node.as_interpolated_string_node().unwrap().closing_loc()
                }
                Node::XStringNode { .. } => Some(node.as_x_string_node().unwrap().closing_loc()),
                _ => node
                    .as_interpolated_x_string_node()
                    .map(|node| node.closing_loc()),
            };
            self.0 = self.0.max(closing.map_or(0, |loc| loc.end_offset()));
        }
    }
    let mut last = Last(0);
    crate::cops::walk::walk(&mut last, body);
    (last.0 > 0).then(|| file.bytes[..last.0].trim_ascii_end().len())
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop style/single_line_do_end_block_spec.rb (MIT,
    //! Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};
    #[test]
    fn pinned_correction_pairs() {
        for (before, after) in [
            ("foo do bar end\n", "foo do\n bar \nend\n"),
            ("foo do end\n", "foo do\n \nend\n"),
            (
                "foo do |arg| bar(arg) end\n",
                "foo do |arg|\n bar(arg) \nend\n",
            ),
            ("foo do bar(_1) end\n", "foo do\n bar(_1) \nend\n"),
            ("foo do bar(it) end\n", "foo do\n bar(it) \nend\n"),
            ("->(arg) do foo arg end\n", "->(arg) do\n foo arg \nend\n"),
            (
                "lambda do |arg| foo(arg) end\n",
                "lambda do |arg|\n foo(arg) \nend\n",
            ),
            (
                "foo do <<~EOS end\n  text\nEOS\n",
                "foo do\n <<~EOS \n  text\nEOS\nend\n",
            ),
            (
                "foo do bar(<<~EOS) end\n  text\nEOS\n",
                "foo do\n bar(<<~EOS) \n  text\nEOS\nend\n",
            ),
            (
                "foo do bar(<<~ONE, <<~TWO) end\n  one\nONE\n  two\nTWO\n",
                "foo do\n bar(<<~ONE, <<~TWO) \n  one\nONE\n  two\nTWO\nend\n",
            ),
            (
                "aaaaaaaaaaaa do bbbbbbbbbbbbb end\n",
                "aaaaaaaaaaaa do\n bbbbbbbbbbbbb \nend\n",
            ),
        ] {
            assert_correction(&SingleLineDoEndBlock, before, after);
        }
    }
    #[test]
    fn canonical_newlines_preserve_ast_binding_control_flow_and_parameter_shapes() {
        for block in [
            "foo do |x| return x end",
            "foo do |x| break x end",
            "foo do |x| next x end",
            "foo do |x,y; z| inner { x+y } end",
            "foo do || 1 end",
            "foo do |*x, **kw, &b| x end",
            "foo do x; rescue StandardError; fallback; ensure; done end",
            "foo do x rescue fallback end",
            "->(x,y) do x+y end",
            "lambda do |x,y| x+y end",
            "proc do |x,y| x+y end",
            "foo do _1 end",
            "foo do it end",
            "foo do |it| inner { it } end",
            "-> do _1 end",
            "-> do it end",
        ] {
            for template in [
                "%",
                "def f; %; end",
                "outer %",
                "outer(%)",
                "[%]",
                "object.x = %",
                "%.to_s",
                "-> { % }",
            ] {
                let source = template.replace('%', block);
                let before = ruby_prism::parse(source.as_bytes());
                if before.errors().next().is_some() {
                    continue;
                }
                let found =
                    crate::cops::testing::correction_offenses(&SingleLineDoEndBlock, &source);
                assert_eq!(found.len(), 1, "{source}");
                let after = crate::corrections::apply(source.as_bytes(), &found)
                    .unwrap()
                    .bytes;
                assert_ne!(source.as_bytes(), after, "{source}");
                let parsed = ruby_prism::parse(&after);
                assert_eq!(parsed.errors().count(), 0, "{source}");
                assert_eq!(
                    crate::cops::ast::fingerprint_ignoring_grouping(
                        &before.node(),
                        source.as_bytes()
                    ),
                    crate::cops::ast::fingerprint_ignoring_grouping(&parsed.node(), &after),
                    "{source} => {}",
                    String::from_utf8_lossy(&after)
                );
            }
        }
    }
    #[test]
    fn comments_bom_crlf_and_raw_data_are_byte_exact() {
        for (before, after) in [
            (
                "foo do |x| x end # comment\n",
                "foo do |x|\n x \nend # comment\n",
            ),
            (
                "\u{feff}# encoding: UTF-8\r\nfoo do |é| é end\r\n",
                "\u{feff}# encoding: UTF-8\r\nfoo do |é|\n é \nend\r\n",
            ),
            (
                "foo do bar end\n__END__\nraw do end\n",
                "foo do\n bar \nend\n__END__\nraw do end\n",
            ),
            (
                "foo do <<~TEXT end\r\n text\r\nTEXT\r\n",
                "foo do\n <<~TEXT \r\n text\r\nTEXT\nend\r\n",
            ),
        ] {
            assert_correction(&SingleLineDoEndBlock, before, after);
        }
    }
    #[test]
    fn single_line_means_delimiters_not_the_receiver_or_arguments() {
        for (source, line, col, end_line) in [
            ("foo\n .bar do x end", 1, 1, 2),
            ("outer(a do\n b\nend.c do _1 end)", 1, 7, 3),
            ("a.b(a do\n b\nend.c do\n d\nend) do z end", 1, 1, 5),
        ] {
            let found: Vec<_> = lint_str(source)
                .into_iter()
                .filter(|o| o.cop == SingleLineDoEndBlock.name())
                .collect();
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!(
                (found[0].line, found[0].col, found[0].end_line),
                (line, col, end_line)
            );
        }
    }
    #[test]
    fn exact_positions_and_lookalikes() {
        for source in [
            "foo do bar end",
            "->(arg) do foo arg end",
            "lambda do |arg| foo(arg) end",
        ] {
            let found: Vec<_> = lint_str(source)
                .into_iter()
                .filter(|o| o.cop == SingleLineDoEndBlock.name())
                .collect();
            assert_eq!(found.len(), 1);
            assert_eq!((found[0].line, found[0].col, found[0].end_line), (1, 1, 1));
            assert_eq!(found[0].message, "Prefer multiline `do`...`end` block.");
        }
        for source in [
            "foo do\n bar\nend",
            "foo { bar }",
            "foo do\nrescue CustomError\nend",
            "foo do\nensure\nend",
            "# foo do bar end\n'foo do end'",
        ] {
            assert!(
                !lint_str(source)
                    .iter()
                    .any(|o| o.cop == SingleLineDoEndBlock.name()),
                "{source}"
            );
        }
    }

    #[test]
    fn corrects_as_rubocop_does() {
        for (before, after) in [
            (
                "foo do bar(<<X, <<Y) end.baz\nx\nX\ny\nY\n",
                "foo do\n bar(<<X, <<Y) .baz\nx\nX\ny\nY\nend\n",
            ),
            (
                "foo do |x; y| p __LINE__ end # c\n",
                "foo do |x; y|\n p __LINE__ \nend # c\n",
            ),
            ("->(x) do x end\n", "->(x) do\n x \nend\n"),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&super::SingleLineDoEndBlock, before),
                after,
                "{before}"
            );
        }
    }
}
