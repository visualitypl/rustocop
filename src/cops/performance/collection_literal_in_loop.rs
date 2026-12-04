//! `Performance/CollectionLiteralInLoop`: an array or hash literal of basic
//! literals, receiving a non-mutating method inside a loop, is allocated on
//! every iteration. Ported from rubocop-performance (MIT License, Copyright
//! (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{
        Cop, NodeContext, ast,
        basic_literal::is_str,
        policy::RubyVersion,
        settings::{Kind, Setting, Values},
        walk::{NodeVisitor, walk},
    },
    offense::Offense,
    source::SourceFile,
};

/// `Enumerable.instance_methods + [:each]` of the Ruby RuboCop runs on
/// (3.2, with `set` loaded).
const ENUMERABLE_METHOD_NAMES: &[&str] = &[
    "all?",
    "any?",
    "chain",
    "chunk",
    "chunk_while",
    "collect",
    "collect_concat",
    "compact",
    "count",
    "cycle",
    "detect",
    "drop",
    "drop_while",
    "each",
    "each_cons",
    "each_entry",
    "each_slice",
    "each_with_index",
    "each_with_object",
    "entries",
    "filter",
    "filter_map",
    "find",
    "find_all",
    "find_index",
    "first",
    "flat_map",
    "grep",
    "grep_v",
    "group_by",
    "include?",
    "inject",
    "lazy",
    "map",
    "max",
    "max_by",
    "member?",
    "min",
    "min_by",
    "minmax",
    "minmax_by",
    "none?",
    "one?",
    "partition",
    "reduce",
    "reject",
    "reverse_each",
    "select",
    "slice_after",
    "slice_before",
    "slice_when",
    "sort",
    "sort_by",
    "sum",
    "take",
    "take_while",
    "tally",
    "to_a",
    "to_h",
    "to_set",
    "uniq",
    "zip",
];

const NONMUTATING_ARRAY_METHODS: &[&str] = &[
    "&",
    "*",
    "+",
    "-",
    "<=>",
    "==",
    "[]",
    "all?",
    "any?",
    "assoc",
    "at",
    "bsearch",
    "bsearch_index",
    "collect",
    "combination",
    "compact",
    "count",
    "cycle",
    "deconstruct",
    "difference",
    "dig",
    "drop",
    "drop_while",
    "each",
    "each_index",
    "empty?",
    "eql?",
    "fetch",
    "filter",
    "find_index",
    "first",
    "flatten",
    "hash",
    "include?",
    "index",
    "inspect",
    "intersection",
    "join",
    "last",
    "length",
    "map",
    "max",
    "min",
    "minmax",
    "none?",
    "one?",
    "pack",
    "permutation",
    "product",
    "rassoc",
    "reject",
    "repeated_combination",
    "repeated_permutation",
    "reverse",
    "reverse_each",
    "rindex",
    "rotate",
    "sample",
    "select",
    "shuffle",
    "size",
    "slice",
    "sort",
    "sum",
    "take",
    "take_while",
    "to_a",
    "to_ary",
    "to_h",
    "to_s",
    "transpose",
    "union",
    "uniq",
    "values_at",
    "zip",
    "|",
];

const NONMUTATING_HASH_METHODS: &[&str] = &[
    "<",
    "<=",
    "==",
    ">",
    ">=",
    "[]",
    "any?",
    "assoc",
    "compact",
    "dig",
    "each",
    "each_key",
    "each_pair",
    "each_value",
    "empty?",
    "eql?",
    "fetch",
    "fetch_values",
    "filter",
    "flatten",
    "has_key?",
    "has_value?",
    "hash",
    "include?",
    "inspect",
    "invert",
    "key",
    "key?",
    "keys?",
    "length",
    "member?",
    "merge",
    "rassoc",
    "rehash",
    "reject",
    "select",
    "size",
    "slice",
    "to_a",
    "to_h",
    "to_hash",
    "to_proc",
    "to_s",
    "transform_keys",
    "transform_values",
    "value?",
    "values",
    "values_at",
];

fn listed(list: &[&str], name: &[u8]) -> bool {
    list.iter().any(|m| m.as_bytes() == name)
}

pub struct CollectionLiteralInLoop {
    /// `MinSize`.
    min_size: usize,
}

impl Default for CollectionLiteralInLoop {
    fn default() -> Self {
        CollectionLiteralInLoop { min_size: 1 }
    }
}

impl Cop for CollectionLiteralInLoop {
    fn name(&self) -> &'static str {
        "Performance/CollectionLiteralInLoop"
    }

    fn settings(&self) -> &'static [Setting] {
        &[Setting {
            name: "min_size",
            kind: Kind::Size,
        }]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(CollectionLiteralInLoop {
            min_size: values.count("min_size").unwrap_or(self.min_size),
        }))
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        matches!(
            node,
            Node::CallNode { .. }
                | Node::CallOperatorWriteNode { .. }
                | Node::CallOrWriteNode { .. }
                | Node::CallAndWriteNode { .. }
                | Node::IndexOperatorWriteNode { .. }
                | Node::IndexOrWriteNode { .. }
                | Node::IndexAndWriteNode { .. }
        )
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // `on_send`: a `send` (not a `csend`) to an array or hash literal;
        // also the getter of a compound assignment.
        let (receiver, method, arguments) = if let Some(call) = node.as_call_node() {
            if call.is_safe_navigation() {
                return;
            }
            (
                call.receiver(),
                call.name().as_slice().to_vec(),
                ast::call_arguments(&call),
            )
        } else if let Some(getter) = ast::compound_call_getter(node) {
            if getter.safe_navigation {
                return;
            }
            (getter.receiver, getter.name.as_slice().to_vec(), Vec::new())
        } else if let Some(getter) = ast::compound_index_getter(node) {
            if getter.safe_navigation {
                return;
            }
            (Some(getter.receiver), b"[]".to_vec(), getter.arguments)
        } else {
            return;
        };
        let Some(literal) = receiver else {
            return;
        };
        let method = method.as_slice();
        // `check_literal?`.
        let (class, size) = match &literal {
            Node::ArrayNode { .. }
                if listed(NONMUTATING_ARRAY_METHODS, method)
                    || listed(ENUMERABLE_METHOD_NAMES, method) =>
            {
                ("Array", literal.as_array_node().unwrap().elements().len())
            }
            Node::HashNode { .. }
                if listed(NONMUTATING_HASH_METHODS, method)
                    || listed(ENUMERABLE_METHOD_NAMES, method) =>
            {
                ("Hash", literal.as_hash_node().unwrap().elements().len())
            }
            _ => return,
        };
        if size < self.min_size || !ast::is_recursive_basic_literal(&literal) {
            return;
        }
        if class == "Array"
            && method == b"include?"
            && file.ruby_version() >= RubyVersion(3, 4)
            && optimized_include_argument(&arguments, file)
        {
            return;
        }
        // `parent_is_loop?`: an ancestor of the literal is a loop.
        let ancestors = std::iter::once(node).chain(cx.ancestors());
        if !ancestors.into_iter().any(|a| is_loop(a, &literal, file)) {
            return;
        }
        let location = literal.location();
        let (line, col) = file.line_col(location.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(location.end_offset().saturating_sub(1).max(location.start_offset())),
            message: format!(
                "Avoid immutable {class} literals in loops. It is better to extract it into a local variable or a constant."
            ),
            correction: None,
        });
    }
}

/// `optimized_array_include?` (Ruby 3.4 avoids the allocation): one
/// argument that is, past a chain of argument-less sends, a `str`, `self`,
/// a local, an instance variable or a receiverless send.
fn optimized_include_argument(arguments: &[Node<'_>], file: &SourceFile) -> bool {
    let [argument] = arguments else {
        return false;
    };
    let mut owned;
    let mut argument = argument;
    while let Some(call) = argument.as_call_node() {
        // A `send`: not a `csend`, a literal block's send or a folded `- 1`.
        if call.is_safe_navigation()
            || ast::has_literal_block(argument)
            || ast::negated_numeric_literal(argument).is_some()
        {
            return false;
        }
        if !ast::call_arguments(&call).is_empty() {
            return false;
        }
        match call.receiver() {
            Some(receiver) => {
                owned = receiver;
                argument = &owned;
            }
            None => return true,
        }
    }
    is_str(argument, file)
        || matches!(
            argument,
            Node::SelfNode { .. }
                | Node::LocalVariableReadNode { .. }
                | Node::ItLocalVariableReadNode { .. }
                | Node::InstanceVariableReadNode { .. }
        )
}

/// `loop?`: a `while`/`until` (modifier forms too) or `for`, a `loop`
/// block, or an `Enumerable` method's block that the literal is not part of
/// the receiver of.
fn is_loop(ancestor: &Node<'_>, literal: &Node<'_>, file: &SourceFile) -> bool {
    match ancestor {
        Node::WhileNode { .. } | Node::UntilNode { .. } | Node::ForNode { .. } => true,
        Node::CallNode { .. } => {
            let call = ancestor.as_call_node().unwrap();
            // `(block (send …) …)`: a `block`, not a numblock or itblock.
            if call.is_safe_navigation()
                || !call
                    .block()
                    .and_then(|b| b.as_block_node())
                    .is_some_and(|b| ast::plain_block_parameters(b.parameters()))
            {
                return false;
            }
            let name = call.name().as_slice();
            // `(send {nil? (const nil? :Kernel)} :loop)`.
            if name == b"loop"
                && ast::call_arguments(&call).is_empty()
                && call.receiver().is_none_or(|r| {
                    r.as_constant_read_node()
                        .is_some_and(|c| c.name().as_slice() == b"Kernel")
                })
            {
                return true;
            }
            // `receiver != node && !receiver&.descendants&.include?(node)`,
            // by structural equality.
            listed(ENUMERABLE_METHOD_NAMES, name)
                && call
                    .receiver()
                    .is_none_or(|receiver| !contains_equal(&receiver, literal, file))
        }
        _ => false,
    }
}

/// Whether `root` or a node below it equals `literal` as RuboCop's nodes
/// compare (structurally; keyword arguments are a `hash` too).
fn contains_equal(root: &Node<'_>, literal: &Node<'_>, file: &SourceFile) -> bool {
    // The literal itself is below `root`.
    let (outer, inner) = (root.location(), literal.location());
    if outer.start_offset() <= inner.start_offset() && inner.end_offset() <= outer.end_offset() {
        return true;
    }
    struct Find<'a> {
        shape: Option<(bool, usize)>,
        literal: ast::Fingerprint<'static>,
        file: &'a SourceFile,
        found: bool,
    }
    impl<'pr> NodeVisitor<'pr> for Find<'_> {
        fn enter(&mut self, node: Node<'pr>) {
            if !self.found
                && shape(&node) == self.shape
                && ast::fingerprint_for_detection(&node, self.file).into_owned() == self.literal
            {
                self.found = true;
            }
        }
    }
    let mut find = Find {
        shape: shape(literal),
        literal: ast::fingerprint_for_detection(literal, file).into_owned(),
        file,
        found: false,
    };
    walk(&mut find, root);
    find.found
}

/// Whether a node is an array (or a hash) and its element count, to skip
/// fingerprinting nodes that cannot be equal.
fn shape(node: &Node<'_>) -> Option<(bool, usize)> {
    match node {
        Node::ArrayNode { .. } => Some((true, node.as_array_node().unwrap().elements().len())),
        Node::HashNode { .. } => Some((false, node.as_hash_node().unwrap().elements().len())),
        Node::KeywordHashNode { .. } => {
            Some((false, node.as_keyword_hash_node().unwrap().elements().len()))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
