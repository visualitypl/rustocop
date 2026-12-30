//! What `Performance/RedundantSortBlock` and `Performance/SortReverse`
//! share: a `sort` whose block compares its two parameters. Ported from
//! rubocop-performance's `SortBlock` (MIT License, Copyright (c) 2012-26
//! Bozhidar Batsov).
use std::ops::Range;

use ruby_prism::{CallNode, Node};

use crate::cops::ast;

/// `sort { |a, b| a <=> b }` or `sort { _1 <=> _2 }` (with `b <=> a` and
/// `_2 <=> _1` when `reverse`), without arguments: the call, and the range
/// from its name to the end of the block.
pub(super) fn sort_with_block<'pr>(
    node: &Node<'pr>,
    reverse: bool,
) -> Option<(CallNode<'pr>, Range<usize>)> {
    let call = node.as_call_node()?;
    if call.name().as_slice() != b"sort" || call.arguments().is_some() {
        return None;
    }
    let block = call.block()?.as_block_node()?;
    let (mut a, mut b): (&[u8], &[u8]) = match block.parameters()? {
        Node::NumberedParametersNode { .. } => (b"_1", b"_2"),
        _ => {
            let (a, b) = ast::two_block_parameters(&block)?;
            (a.name().as_slice(), b.name().as_slice())
        }
    };
    if reverse {
        std::mem::swap(&mut a, &mut b);
    }
    if !ast::is_operation_on(&ast::only_statement(&block)?, a, b"<=>", b) {
        return None;
    }
    let range = call.message_loc()?.start_offset()..block.closing_loc().end_offset();
    Some((call, range))
}
