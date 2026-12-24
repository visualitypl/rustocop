//! AST helpers for the cops of file and directory calls.
use crate::cops::ast;
use ruby_prism::{CallNode, Node};

/// A regular send, not a safe-navigation or a block expression. Literal
/// blocks are separate enclosing nodes in RuboCop's AST, unlike Prism's.
pub(super) fn send<'pr>(node: &Node<'pr>) -> Option<CallNode<'pr>> {
    let call = node.as_call_node()?;
    (!call.is_safe_navigation() && call.block().is_none_or(|b| b.as_block_node().is_none()))
        .then_some(call)
}

pub(super) fn argument<'pr>(call: &CallNode<'pr>) -> Option<Node<'pr>> {
    let mut args = ast::call_arguments(call);
    (args.len() == 1).then(|| args.remove(0))
}

pub(super) fn no_arguments(call: &CallNode<'_>) -> bool {
    ast::call_arguments(call).is_empty()
}

pub(super) fn integer(node: &Node<'_>, expected: u32) -> bool {
    node.as_integer_node().is_some_and(|n| {
        let value = n.value();
        let (negative, digits) = value.to_u32_digits();
        (!negative || expected == 0)
            && (digits == [expected] || (expected == 0 && digits.is_empty()))
    })
}

#[cfg(test)]
mod tests {
    use crate::cops::{
        Cop, Registry,
        policy::RubyVersion,
        select_active_for_version,
        style::{Dir, DirEmpty, FileEmpty},
    };

    #[test]
    fn fixed_ruby_34_activates_real_matchers_and_older_versions_do_not() {
        let registry = Registry::new();
        let config = crate::config::ResolvedConfig::default();
        for (cop, min) in [
            (&Dir as &dyn Cop, RubyVersion(2, 0)),
            (&DirEmpty, RubyVersion(2, 4)),
            (&FileEmpty, RubyVersion(2, 4)),
            (&crate::cops::style::NestedFileDirname, RubyVersion(3, 1)),
        ] {
            assert_eq!(cop.ruby_versions().minimum, Some(min));
            assert!(
                select_active_for_version(
                    &registry,
                    &config,
                    &[cop.name().into()],
                    &[],
                    RubyVersion(3, 4)
                )
                .iter()
                .any(|c| c.name() == cop.name())
            );
            assert!(
                select_active_for_version(
                    &registry,
                    &config,
                    &[cop.name().into()],
                    &[],
                    if min.1 == 0 {
                        RubyVersion(min.0 - 1, 9)
                    } else {
                        RubyVersion(min.0, min.1 - 1)
                    }
                )
                .is_empty()
            );
        }
    }
}
