//! `Performance/AncestorsInclude`: `A.ancestors.include?(B)` is `A <= B`.
//! Ported from rubocop-performance (MIT License, Copyright (c) 2012-26
//! Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

const MSG: &str = "Use `<=` instead of `ancestors.include?`.";

#[derive(Default)]
pub struct AncestorsInclude;

impl Cop for AncestorsInclude {
    fn name(&self) -> &'static str {
        "Performance/AncestorsInclude"
    }

    // `Safe: false`: the receiver may not be a class.
    fn unsafe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(node, Node::CallNode { .. })
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `(send (send $_subclass :ancestors) :include? $_superclass)`, the
        // subclass a constant or none.
        let Some(include) = node.as_call_node() else {
            return;
        };
        if include.name().as_slice() != b"include?" || include.is_safe_navigation() {
            return;
        }
        let [superclass] = &ast::call_arguments(&include)[..] else {
            return;
        };
        let Some(ancestors_node) = include.receiver() else {
            return;
        };
        let Some(ancestors) = ancestors_node.as_call_node() else {
            return;
        };
        if ancestors.name().as_slice() != b"ancestors"
            || ancestors.is_safe_navigation()
            || !ast::call_arguments(&ancestors).is_empty()
            || ast::has_literal_block(&ancestors_node)
        {
            return;
        }
        let subclass = ancestors.receiver();
        if subclass.as_ref().is_some_and(|s| {
            !matches!(
                s,
                Node::ConstantReadNode { .. }
                    | Node::ConstantPathNode { .. }
                    | Node::SourceEncodingNode { .. }
            )
        }) {
            return;
        }
        let (Some(start), Some(end)) = (ancestors.message_loc(), include.message_loc()) else {
            return;
        };
        let correction = cx
            .corrections_requested()
            .then(|| {
                let text = |n: &Node<'_>| {
                    std::str::from_utf8(
                        &file.bytes[n.location().start_offset()..n.location().end_offset()],
                    )
                    .ok()
                };
                let subclass = match &subclass {
                    Some(s) => text(s)?,
                    None => "self",
                };
                Some(Correction {
                    range: node.location().start_offset()..ast::source_end(node),
                    replacement: format!("{subclass} <= {}", text(superclass)?),
                })
            })
            .flatten();
        let (line, col) = file.line_col(start.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(end.end_offset().saturating_sub(1)),
            message: MSG.to_owned(),
            correction,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cops::testing::{assert_correction, correction_offenses};

    fn found(source: &str) -> Vec<(u32, u32)> {
        correction_offenses(&AncestorsInclude, source)
            .into_iter()
            .map(|o| {
                assert_eq!(o.message, MSG);
                (o.line, o.col)
            })
            .collect()
    }

    #[test]
    fn rewrites_ancestors_include() {
        // Ported from rubocop-performance's ancestors_include_spec.rb (MIT
        // License, Copyright (c) 2012-26 Bozhidar Batsov).
        assert_eq!(found("Class.ancestors.include?(Kernel)\n"), [(1, 7)]);
        assert_correction(
            &AncestorsInclude,
            "Class.ancestors.include?(Kernel)\n",
            "Class <= Kernel\n",
        );
        assert_eq!(found("ancestors.include?(Klass)\n"), [(1, 1)]);
        assert_correction(
            &AncestorsInclude,
            "ancestors.include?(Klass)\n",
            "self <= Klass\n",
        );
        assert_correction(
            &AncestorsInclude,
            "A::B.ancestors.include?(c)\n",
            "A::B <= c\n",
        );
        for source in [
            "expect(object_one.ancestors.include?(object_two)).to eq(true)\n",
            "Class <= Kernel\n",
            "A.ancestors&.include?(B)\n",
            "A&.ancestors.include?(B)\n",
            "A.ancestors(1).include?(B)\n",
            "A.ancestors { }.include?(B)\n",
            "A.ancestors.include?(B, C)\n",
            "self.ancestors.include?(B)\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
    }
}
