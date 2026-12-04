//! `Performance/UriDefaultParser`: `URI::Parser.new` is
//! `URI::DEFAULT_PARSER`. Ported from rubocop-performance (MIT License,
//! Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct UriDefaultParser;

impl Cop for UriDefaultParser {
    fn name(&self) -> &'static str {
        "Performance/UriDefaultParser"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(
            node,
            Node::CallNode { .. }
                | Node::CallOperatorWriteNode { .. }
                | Node::CallOrWriteNode { .. }
                | Node::CallAndWriteNode { .. }
        )
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `(send (const (const ${nil? cbase} :URI) :Parser) :new)`; also the
        // getter of a compound assignment (`URI::Parser.new ||= x`), which
        // Prism fuses into the write.
        let (receiver, end) = if let Some(call) = node.as_call_node() {
            if call.name().as_slice() != b"new"
                || call.is_safe_navigation()
                || !ast::call_arguments(&call).is_empty()
            {
                return;
            }
            (call.receiver(), ast::source_end(node))
        } else if let Some(getter) = ast::compound_call_getter(node) {
            let Some(selector) = getter.message_loc else {
                return;
            };
            if getter.name.as_slice() != b"new" || getter.safe_navigation {
                return;
            }
            (getter.receiver, selector.end_offset())
        } else {
            return;
        };
        let Some(parser) = receiver.as_ref().and_then(|r| r.as_constant_path_node()) else {
            return;
        };
        if !parser.name().is_some_and(|n| n.as_slice() == b"Parser") {
            return;
        }
        let double_colon = match parser.parent() {
            Some(Node::ConstantReadNode { .. }) => {
                if parser
                    .parent()
                    .unwrap()
                    .as_constant_read_node()
                    .unwrap()
                    .name()
                    .as_slice()
                    != b"URI"
                {
                    return;
                }
                ""
            }
            Some(Node::ConstantPathNode { .. }) => {
                let uri = parser.parent().unwrap();
                let uri = uri.as_constant_path_node().unwrap();
                if uri.parent().is_some() || !uri.name().is_some_and(|n| n.as_slice() == b"URI") {
                    return;
                }
                "::"
            }
            _ => return,
        };
        let range = node.location().start_offset()..end;
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end.saturating_sub(1).max(range.start)),
            message: format!(
                "Use `{double_colon}URI::DEFAULT_PARSER` instead of `{double_colon}URI::Parser.new`."
            ),
            correction: cx.corrections_requested().then(|| Correction {
                range: range.clone(),
                replacement: format!("{double_colon}URI::DEFAULT_PARSER"),
            }),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(&UriDefaultParser, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn rewrites_uri_parser_new() {
        // Ported from rubocop-performance's uri_default_parser_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        assert_eq!(
            found("URI::Parser.new.make_regexp\n"),
            [(
                1,
                1,
                "Use `URI::DEFAULT_PARSER` instead of `URI::Parser.new`.".to_owned()
            )]
        );
        assert_eq!(
            found("::URI::Parser.new.make_regexp\n"),
            [(
                1,
                1,
                "Use `::URI::DEFAULT_PARSER` instead of `::URI::Parser.new`.".to_owned()
            )]
        );
        assert_correction(
            &UriDefaultParser,
            "URI::Parser.new.make_regexp\n",
            "URI::DEFAULT_PARSER.make_regexp\n",
        );
        assert_correction(
            &UriDefaultParser,
            "::URI::Parser.new.make_regexp\n",
            "::URI::DEFAULT_PARSER.make_regexp\n",
        );
        // The getter of a compound assignment is a send.
        for op in ["+=", "||=", "&&="] {
            assert_correction(
                &UriDefaultParser,
                &format!("URI::Parser.new {op} 1\n"),
                &format!("URI::DEFAULT_PARSER {op} 1\n"),
            );
        }
        for source in [
            "URI::Parser.new(1)\n",
            "URI::Parser&.new\n",
            "Foo::URI::Parser.new\n",
            "URI::Other.new\n",
            "Parser.new\n",
            "x::Parser.new\n",
            "URI::Parser&.new ||= 1\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
    }
}
