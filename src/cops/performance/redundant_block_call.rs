//! `Performance/RedundantBlockCall`: `block.call(…)` on a method's `&block`
//! parameter is `yield(…)`. Ported from rubocop-performance (MIT License,
//! Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{
        Cop, NodeContext, ast,
        walk::{NodeVisitor, walk},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct RedundantBlockCall;

impl Cop for RedundantBlockCall {
    fn name(&self) -> &'static str {
        "Performance/RedundantBlockCall"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(node, Node::DefNode { .. })
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `(def _ (args ... (blockarg $_)) $_)`, with a named block
        // parameter and a body.
        let Some(def) = node.as_def_node() else {
            return;
        };
        let Some(name) = def
            .parameters()
            .and_then(|p| p.block())
            .and_then(|b| b.name())
        else {
            return;
        };
        let name = name.as_slice();
        let Some(body) = def.body() else {
            return;
        };
        if shadowed(&body, name) {
            return;
        }
        // `(send (lvar name) :call ...)` and `(lvasgn name ...)` anywhere in
        // the body, nested scopes included.
        let mut search = Search {
            name,
            ancestors: Vec::new(),
            calls: Vec::new(),
            assigned: false,
            block_pass: false,
        };
        walk(&mut search, &body);
        if search.assigned || search.block_pass {
            return;
        }
        let message = format!(
            "Use `yield` instead of `{}.call`.",
            file.reference_source(name)
        );
        for call in search.calls {
            let (line, col) = file.line_col(call.range.start);
            let correction = cx
                .corrections_requested()
                .then(|| {
                    let mut replacement = String::from("yield");
                    if !call.arguments.is_empty() {
                        replacement.push(if call.parentheses { '(' } else { ' ' });
                        let mut sources = Vec::new();
                        for argument in &call.arguments {
                            sources.push(std::str::from_utf8(&file.bytes[argument.clone()]).ok()?);
                        }
                        replacement.push_str(&sources.join(", "));
                        if call.parentheses {
                            replacement.push(')');
                        }
                    }
                    Some(Correction {
                        range: call.range.clone(),
                        replacement,
                    })
                })
                .flatten();
            out.push(Offense {
                cop: self.name(),
                severity: self.severity(),
                line,
                col,
                end_line: file.line_of(call.range.end.saturating_sub(1).max(call.range.start)),
                message: message.clone(),
                correction,
            });
        }
    }
}

/// A `block.call` to report: its range, its arguments' ranges, and whether
/// it has parentheses.
struct BlockCall {
    range: std::ops::Range<usize>,
    arguments: Vec<std::ops::Range<usize>>,
    parentheses: bool,
}

struct Search<'a, 'pr> {
    name: &'a [u8],
    ancestors: Vec<Node<'pr>>,
    calls: Vec<BlockCall>,
    /// `(lvasgn name ...)` somewhere: the parameter may hold another proc.
    assigned: bool,
    /// One of the calls passes a block argument.
    block_pass: bool,
}

impl<'pr> NodeVisitor<'pr> for Search<'_, 'pr> {
    fn enter(&mut self, node: Node<'pr>) {
        if let Some(call) = node.as_call_node()
            && call.name().as_slice() == b"call"
            && !call.is_safe_navigation()
            && call
                .receiver()
                .and_then(|r| r.as_local_variable_read_node())
                .is_some_and(|r| r.name().as_slice() == self.name)
        {
            match call.block() {
                Some(Node::BlockArgumentNode { .. }) => self.block_pass = true,
                // `block_literal?`: the send of a literal block.
                Some(_) => {}
                None => self.calls.push(BlockCall {
                    range: node.location().start_offset()..node.location().end_offset(),
                    arguments: ast::call_arguments(&call)
                        .iter()
                        .map(|a| a.location().start_offset()..a.location().end_offset())
                        .collect(),
                    parentheses: call.opening_loc().is_some(),
                }),
            }
        }
        // The getter of a compound assignment (`block.call += 1`), which
        // Prism fuses into the write.
        if let Some(getter) = ast::compound_call_getter(&node)
            && let Some(selector) = getter.message_loc
            && getter.name.as_slice() == b"call"
            && !getter.safe_navigation
            && getter
                .receiver
                .as_ref()
                .and_then(|r| r.as_local_variable_read_node())
                .is_some_and(|r| r.name().as_slice() == self.name)
        {
            self.calls.push(BlockCall {
                range: node.location().start_offset()..selector.end_offset(),
                arguments: Vec::new(),
                parentheses: false,
            });
        }
        if self.assigns(&node) {
            self.assigned = true;
        }
        self.ancestors.push(node);
    }

    fn leave(&mut self) {
        self.ancestors.pop();
    }
}

impl Search<'_, '_> {
    /// An `lvasgn` of the name in RuboCop's AST: a local write, or a
    /// multiple-assignment, `for` or `rescue =>` target; a pattern or named
    /// capture binds a `match_var` or `match_with_lvasgn` instead.
    fn assigns(&self, node: &Node<'_>) -> bool {
        let name = match node {
            Node::LocalVariableWriteNode { .. } => {
                node.as_local_variable_write_node().unwrap().name()
            }
            Node::LocalVariableOrWriteNode { .. } => {
                node.as_local_variable_or_write_node().unwrap().name()
            }
            Node::LocalVariableAndWriteNode { .. } => {
                node.as_local_variable_and_write_node().unwrap().name()
            }
            Node::LocalVariableOperatorWriteNode { .. } => {
                node.as_local_variable_operator_write_node().unwrap().name()
            }
            Node::LocalVariableTargetNode { .. } => {
                let owner =
                    self.ancestors.iter().rev().find(|p| {
                        !matches!(p, Node::SplatNode { .. } | Node::MultiTargetNode { .. })
                    });
                if !matches!(
                    owner,
                    Some(
                        Node::MultiWriteNode { .. }
                            | Node::ForNode { .. }
                            | Node::RescueNode { .. }
                    )
                ) {
                    return false;
                }
                node.as_local_variable_target_node().unwrap().name()
            }
            _ => return false,
        };
        name.as_slice() == self.name
    }
}

/// `shadowed_block_argument?`: the body is one `block` (not a numblock or
/// itblock) one of whose parameters has the name as its source.
fn shadowed(body: &Node<'_>, name: &[u8]) -> bool {
    let body = match body.as_statements_node() {
        Some(statements) => {
            let mut iter = statements.body().iter();
            match (iter.next(), iter.next()) {
                (Some(only), None) => only,
                _ => return false,
            }
        }
        None => return false,
    };
    let parameters = match &body {
        Node::LambdaNode { .. } => body.as_lambda_node().unwrap().parameters(),
        _ if ast::has_literal_block(&body) => {
            let block = match &body {
                Node::CallNode { .. } => body.as_call_node().unwrap().block(),
                Node::SuperNode { .. } => body.as_super_node().unwrap().block(),
                _ => body
                    .as_forwarding_super_node()
                    .unwrap()
                    .block()
                    .map(|b| b.as_node()),
            };
            block.and_then(|b| b.as_block_node()?.parameters())
        }
        _ => return false,
    };
    let Some(parameters) = parameters.and_then(|p| p.as_block_parameters_node()) else {
        // None, or a numblock's or itblock's implicit parameters.
        return false;
    };
    let mut sources: Vec<Node<'_>> = parameters.locals().iter().collect();
    if let Some(list) = parameters.parameters() {
        sources.extend(list.requireds().iter());
        sources.extend(list.optionals().iter());
        sources.extend(list.rest());
        sources.extend(list.posts().iter());
        sources.extend(list.keywords().iter());
        sources.extend(list.keyword_rest());
        sources.extend(list.block().map(|b| b.as_node()));
    }
    sources.iter().any(|p| p.location().as_slice() == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32, String)> {
        correction_offenses(&RedundantBlockCall, source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    const MSG: &str = "Use `yield` instead of `block.call`.";

    #[test]
    fn rewrites_block_call_as_yield() {
        // Ported from rubocop-performance's redundant_block_call_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for (before, after) in [
            (
                "def method(&block)\n  block.call\nend\n",
                "def method(&block)\n  yield\nend\n",
            ),
            (
                "def method(&block)\n  block.call()\nend\n",
                "def method(&block)\n  yield\nend\n",
            ),
            (
                "def self.method(&block)\n  block.call\nend\n",
                "def self.method(&block)\n  yield\nend\n",
            ),
            (
                "def method(&block)\n  block.call 1, 2\nend\n",
                "def method(&block)\n  yield 1, 2\nend\n",
            ),
            (
                "def method(&block)\n  block.call(a, b)\nend\n",
                "def method(&block)\n  yield(a, b)\nend\n",
            ),
            (
                "def method(&block)\n  ->(i) { puts i }.then do |_block|\n    block.call(1)\n  end\nend\n",
                "def method(&block)\n  ->(i) { puts i }.then do |_block|\n    yield(1)\n  end\nend\n",
            ),
            (
                "def method(&block)\n  each_with_object({}) do |(key, value), acc|\n    acc.merge!(block.call(key) => rhs[value])\n  end\nend\n",
                "def method(&block)\n  each_with_object({}) do |(key, value), acc|\n    acc.merge!(yield(key) => rhs[value])\n  end\nend\n",
            ),
            // Arguments are joined, `.()` has parentheses.
            (
                "def m(&block)\n  block.(*a,\n    **b)\nend\n",
                "def m(&block)\n  yield(*a, **b)\nend\n",
            ),
        ] {
            assert_eq!(found(before).len(), 1, "{before}");
            assert_correction(&RedundantBlockCall, before, after);
        }
        assert_eq!(
            found("def method(&block)\n  block.call 1\n  block.call 2\nend\n"),
            [(2, 3, MSG.to_owned()), (3, 3, MSG.to_owned())]
        );
        assert_eq!(
            found("def method(&func)\n  func.call(1)\nend\n"),
            [(2, 3, "Use `yield` instead of `func.call`.".to_owned())]
        );
    }

    #[test]
    fn accepts_other_blocks_and_reassigned_parameters() {
        // Ported from rubocop-performance's redundant_block_call_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        for source in [
            "def method(&block)\n something.call\nend\n",
            "def method(&block)\nend\n",
            "def method(&block)\n  block.call(&some_proc)\nend\n",
            "def method(&block)\n  block.call { do_something }\nend\n",
            "def method(&block)\n  block.call { _1.do_something }\nend\n",
            "def method(&block)\n  block.call { it.do_something }\nend\n",
            "def method(&block)\n  block.call(1, &some_proc)\nend\n",
            "def method(&block)\n  block.call(1, &some_proc)\n  block.call(2)\nend\n",
            "def method(&block)\n  block ||= ->(i) { puts i }\n  block.call(1)\nend\n",
            "def method(&block)\n  block = ->(i) { puts i }\n  block.call(1)\nend\n",
            "def method(&block)\n  ->(i) { puts i }.then do |block|\n    block.call(1)\n  end\nend\n",
            // Also: other assignments, a shadowing lambda, safe navigation,
            // an anonymous block parameter.
            "def m(&block)\n  block, x = 1\n  block.call\nend\n",
            "def m(&block)\n  block.call\nrescue => block\nend\n",
            "def m(&block)\n  for block in []; end\n  block.call\nend\n",
            "def m(&block)\n  -> (a, block) { block.call }\nend\n",
            "def m(&block)\n  x { |a; block| block.call }\nend\n",
            "def m(&block)\n  block&.call\nend\n",
            "def m(&)\n  x(&)\nend\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn only_a_sole_block_body_shadows_and_patterns_do_not_assign() {
        let shadow_later = "def m(&block)\n  x\n  y do |block|\n    block.call\n  end\nend\n";
        assert_eq!(found(shadow_later), [(4, 5, MSG.to_owned())]);
        let pattern = "def m(&block)\n  case 1\n  in block then nil\n  end\n  block.call\nend\n";
        assert_eq!(found(pattern), [(5, 3, MSG.to_owned())]);
        let capture = "def m(&block)\n  /(?<block>.)/ =~ x\n  block.call\nend\n";
        assert_eq!(found(capture), [(3, 3, MSG.to_owned())]);
        let numblock = "def m(&block)\n  x { _1; block.call }\nend\n";
        assert_eq!(found(numblock), [(2, 11, MSG.to_owned())]);
        // The getter of a compound assignment is a send in RuboCop's AST.
        for op in ["+=", "||=", "&&="] {
            let source = format!("def m(&block)\n  block::call {op} 1\nend\n");
            assert_eq!(found(&source), [(2, 3, MSG.to_owned())], "{source}");
        }
    }
}
