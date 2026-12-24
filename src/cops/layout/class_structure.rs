//! `Layout/ClassStructure` (opt-in) — the definitions of a class body follow
//! the fixed expected order.
//!
//! Port of upstream's `on_class`/`on_sclass` over the parser AST that RuboCop
//! builds from Prism, at the pinned defaults with no knob: `Categories` is
//! `module_inclusion: [include, prepend, extend]` and `ExpectedOrder` is
//! `module_inclusion, constants, public_class_methods, initializer,
//! public_methods, protected_methods, private_class_methods, private_methods`.
//!
//! The class elements are the class's statement list (a parser `begin`: two
//! or more statements, or a sole parenthesized one), with every `begin ...
//! end` block (`kwbegin`) flattened into it recursively; a sole other
//! statement is the only element, and a body with `rescue`/`ensure` is one
//! `rescue`/`ensure` element. Each element is classified as upstream:
//!
//! - a send (no safe navigation; a block argument is an argument) by its
//!   method name, `include`/`prepend`/`extend` as `module_inclusion`: a def
//!   modifier (`private def`, `protected memoize def`, nil receivers down to
//!   the def) gives `<name>_methods` or, for `*_class_method`, `<name>s`;
//!   otherwise `<visibility>_<category or name>` when that is in the order,
//!   else the category or name itself;
//! - a literal block (never a numbered or `it` block) as its send, whose
//!   visibility is always public (its siblings are the block's);
//! - `def initialize` as `initializer`, another `def` as
//!   `<visibility>_methods`: the last right sibling `private`/`protected`/
//!   `public` naming it by symbol, else the nearest left bare modifier, else
//!   public;
//! - `def self.x`/`def obj.x` as `private_class_methods` or
//!   `public_class_methods` after the last right sibling
//!   `private_class_method`/`public_class_method` naming it, else public (a
//!   bare `private` never reaches it);
//! - a constant assignment (`X =`, `A::X =`) as `constants`, ignored when an
//!   unqualified one is named by symbol in a `private_constant` send of the
//!   same statement list;
//! - anything else (nested classes, modules, singleton classes, other
//!   assignments and nodes) as its node type, which is not in the order.
//!
//! Siblings are those of the element's own statement list, so a section or
//! `private_constant` outside a `begin` block does not reach into it.
//! Elements not in the order are skipped. An element is reported when its
//! category is expected before the highest-priority category seen so far,
//! naming that category, unless it continues the previous element's category
//! (a group is reported once, on its first element).
//!
//! The correction (`SafeAutoCorrect: false`) moves the element, with the
//! elements of its category that directly follow it, before the first left
//! sibling whose category is expected later. A constant assigned from a call
//! does not move and nothing moves across it; what depends on the visibility
//! section does not move across a bare modifier.
//!
//! The cop is opt-in as upstream (`Enabled: false`): only its exact name in
//! `--only` or its own `enabled = true` enables it, never a department
//! selection, so the accepted `Layout` compositions keep their results.
use std::ops::Range;

use ruby_prism::{CallNode, DefNode, Node};

use crate::{
    cops::{Cop, NodeContext, ast},
    offense::{Correction, Offense},
    source::SourceFile,
};

pub struct ClassStructure;

/// The pinned `ExpectedOrder`, highest priority first.
const EXPECTED_ORDER: [&str; 8] = [
    "module_inclusion",
    "constants",
    "public_class_methods",
    "initializer",
    "public_methods",
    "protected_methods",
    "private_class_methods",
    "private_methods",
];

/// The pinned `Categories`: macro names mapped to a category.
const CATEGORIES: [(&str, &[&[u8]]); 1] =
    [("module_inclusion", &[b"include", b"prepend", b"extend"])];

const VISIBILITY_SCOPES: [&[u8]; 3] = [b"private", b"protected", b"public"];

const CLASS_METHOD_MODIFIERS: [&[u8]; 2] = [b"private_class_method", b"public_class_method"];

impl Cop for ClassStructure {
    fn name(&self) -> &'static str {
        "Layout/ClassStructure"
    }

    fn unsafe_fixes(&self) -> bool {
        true
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let body = if let Some(class) = node.as_class_node() {
            class.body()
        } else if let Some(sclass) = node.as_singleton_class_node() {
            sclass.body()
        } else {
            return;
        };
        let mut lists = Vec::new();
        let mut elements = Vec::new();
        if let Some(statements) = body.as_ref().and_then(Node::as_statements_node) {
            let statements: Vec<_> = statements.body().iter().collect();
            if let [sole] = statements.as_slice() {
                // A sole statement is the only element (and cannot be out of
                // order) unless it is a parser `begin` (parentheses) or a
                // `kwbegin`.
                let inner = match sole.as_parentheses_node() {
                    Some(parentheses) => Some(statement_list(parentheses.body())),
                    None => kwbegin_statements(sole),
                };
                if let Some(inner) = inner {
                    flatten(inner, &mut lists, &mut elements);
                }
            } else {
                flatten(statements, &mut lists, &mut elements);
            }
        }
        // Otherwise the body is empty or a `rescue`/`ensure`: no elements.
        let mut max_index: Option<usize> = None;
        let mut previous: Option<usize> = None;
        // The offenses that move something, and all the edits that apply: the
        // offenses of a class are corrected in one pass.
        let mut moving = Vec::new();
        let mut edits: Vec<Edit> = Vec::new();
        let mut removals = Vec::new();
        for (list, index) in elements {
            let siblings: &[Node<'pr>] = &lists[list];
            let Some(order) = expected_position(siblings, index) else {
                continue;
            };
            if let Some(max) = max_index
                && order < max
                && previous != Some(order)
            {
                let offense = self.offense(&siblings[index], order, max, file);
                if let Some((insertions, removed)) = moves(siblings, index, order, cx, file)
                    && file.cop_enabled_for_lines(self.name(), offense.line, offense.end_line)
                {
                    moving.push(out.len());
                    edits.extend(insertions);
                    removals.extend(removed);
                }
                out.push(offense);
            }
            max_index = max_index.max(Some(order));
            previous = Some(order);
        }
        edits.extend(deletions(removals));
        if let Some(correction) = Correction::from_edits(file, edits) {
            for index in moving {
                out[index].correction = Some(correction.clone());
            }
        }
    }
}

type Edit = (Range<usize>, String);

/// The position in the expected order, or `None` for an element that is not
/// in it or is a private constant.
fn expected_position(siblings: &[Node<'_>], index: usize) -> Option<usize> {
    let element = &siblings[index];
    let category = classify(element, &siblings[..index], &siblings[index + 1..])?;
    let order = EXPECTED_ORDER.iter().position(|&c| c == category)?;
    (!private_constant(element, siblings)).then_some(order)
}

/// The insertions and deletions that move the element and the group that
/// follows it, or `None` when it stays.
fn moves(
    siblings: &[Node<'_>],
    index: usize,
    order: usize,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
) -> Option<(Vec<Edit>, Vec<Range<usize>>)> {
    let node = &siblings[index];
    if dynamic_constant(node) {
        return None;
    }
    let by_section = visibility_dependent(node);
    let barrier = siblings[..index].iter().rposition(|sibling| {
        dynamic_constant(sibling) || by_section && bare_visibility(sibling).is_some()
    });
    let anchor = (barrier.map_or(0, |at| at + 1)..index)
        .find(|&at| expected_position(siblings, at).is_some_and(|position| position > order))?;
    let anchor = range_with_comment(&siblings[anchor], cx, file)?.start;
    let mut insertions = Vec::new();
    let mut removals = Vec::new();
    for (at, sibling) in siblings.iter().enumerate().skip(index) {
        if at > index
            && (expected_position(siblings, at) != Some(order) || dynamic_constant(sibling))
        {
            break;
        }
        let range = range_with_comment(sibling, cx, file)?;
        insertions.push((anchor..anchor, file.text(range.clone())?.to_owned()));
        removals.push(range);
    }
    Some((insertions, removals))
}

/// Deletions, with those that overlap joined as RuboCop's corrector joins them.
fn deletions(mut ranges: Vec<Range<usize>>) -> impl Iterator<Item = (Range<usize>, String)> {
    ranges.sort_by_key(|range| range.start);
    let mut joined: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        match joined.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => joined.push(range),
        }
    }
    joined.into_iter().map(|range| (range, String::new()))
}

/// The lines of the element, from the line break before them and with the
/// comment lines above it, to the end of its last line or of its heredocs.
fn range_with_comment(
    node: &Node<'_>,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
) -> Option<Range<usize>> {
    let start = node.location().start_offset();
    let end = element_end(node);
    let mut first = file.line_of(start);
    let mut line = first - 1;
    while line > 0 && file.has_comment_in_lines(line..line + 1) {
        if file.line_text(line).trim_ascii_start().starts_with(b"#") {
            first = line;
        }
        line -= 1;
    }
    // Ruby strings end where a heredoc in them closes, below the element.
    let last = file
        .heredocs(cx.ancestors().next_back()?)
        .iter()
        .filter(|heredoc| (start..end).contains(&heredoc.opening.start))
        .map(|heredoc| file.line_of(heredoc.closing.start))
        .fold(file.line_of(end - 1), u32::max);
    let end = file.line_start(last + 1);
    let end = end - usize::from(file.bytes[..end].ends_with(b"\n"));
    Some(file.line_start(first).checked_sub(1)?..end)
}

/// An unqualified constant assigned from a call, other than a frozen literal.
fn dynamic_constant(node: &Node<'_>) -> bool {
    let Some(call) = node
        .as_constant_write_node()
        .and_then(|constant| constant.value().as_call_node())
    else {
        return false;
    };
    is_send(&call)
        && !(call.name().as_slice() == b"freeze"
            && call
                .receiver()
                .is_some_and(|receiver| ast::is_recursive_basic_literal(&receiver)))
}

/// Whether the section around the element decides its category.
fn visibility_dependent(node: &Node<'_>) -> bool {
    if let Some(def) = node.as_def_node() {
        return def.receiver().is_none();
    }
    let Some(call) = node.as_call_node() else {
        return false;
    };
    if !is_send(&call) || def_modifier(&call) {
        return false;
    }
    let name = call.name();
    let name = String::from_utf8_lossy(name.as_slice());
    let key = find_category(name.as_bytes()).unwrap_or(&name);
    ["private", "protected", "public"]
        .iter()
        .any(|scope| EXPECTED_ORDER.contains(&format!("{scope}_{key}").as_str()))
}

impl ClassStructure {
    fn offense(
        &self,
        element: &Node<'_>,
        order: usize,
        previous: usize,
        file: &SourceFile,
    ) -> Offense {
        let start = element.location().start_offset();
        let end = element_end(element);
        let (line, col) = file.line_col(start);
        Offense {
            correction: None,
            cop: self.name(),
            severity: self.severity(),
            message: format!(
                "`{}` is supposed to appear before `{}`.",
                EXPECTED_ORDER[order], EXPECTED_ORDER[previous]
            ),
            line,
            end_line: file.line_of(end.saturating_sub(1).max(start)),
            col,
        }
    }
}

/// A literal block belongs to the element; a send stops at its arguments (a
/// heredoc body is never part of an expression).
fn element_end(element: &Node<'_>) -> usize {
    if ast::has_literal_block(element) {
        element.location().end_offset()
    } else {
        ast::source_end(element)
    }
}

fn statement_list<'pr>(body: Option<Node<'pr>>) -> Vec<Node<'pr>> {
    match body {
        Some(body) => match body.as_statements_node() {
            Some(statements) => statements.body().iter().collect(),
            None => vec![body],
        },
        None => Vec::new(),
    }
}

/// Record the elements of one statement list in source order, as
/// `(list, position)`; each `kwbegin` in it is replaced by its own elements,
/// whose siblings are those of its own list.
fn flatten<'pr>(
    statements: Vec<Node<'pr>>,
    lists: &mut Vec<Vec<Node<'pr>>>,
    elements: &mut Vec<(usize, usize)>,
) {
    let list = lists.len();
    let nested: Vec<_> = statements.iter().map(kwbegin_statements).collect();
    lists.push(statements);
    for (index, nested) in nested.into_iter().enumerate() {
        match nested {
            Some(inner) => flatten(inner, lists, elements),
            None => elements.push((list, index)),
        }
    }
}

/// The children of a `begin ... end` block (`kwbegin`), or `None` for
/// another node. With `rescue`/`ensure` its only child is that clause, a
/// single unordered element, so it contributes nothing.
fn kwbegin_statements<'pr>(node: &Node<'pr>) -> Option<Vec<Node<'pr>>> {
    let begin = node.as_begin_node()?;
    begin.begin_keyword_loc()?;
    if begin.rescue_clause().is_some() || begin.ensure_clause().is_some() {
        return Some(Vec::new());
    }
    Some(statement_list(begin.statements().map(|s| s.as_node())))
}

/// The element's category, or `None` for a node type never in the order.
fn classify(node: &Node<'_>, left: &[Node<'_>], right: &[Node<'_>]) -> Option<String> {
    if let Some(call) = node.as_call_node() {
        if call.is_safe_navigation() {
            return None;
        }
        return match call.block() {
            Some(block) => match block.as_block_node() {
                Some(block)
                    if matches!(
                        block.parameters(),
                        Some(Node::NumberedParametersNode { .. } | Node::ItParametersNode { .. })
                    ) =>
                {
                    None
                }
                // The block's send has no siblings of its own: public.
                Some(_) => Some(send_category(&call, b"public")),
                None => Some(send_category(&call, visibility_section(left))),
            },
            None => Some(send_category(&call, visibility_section(left))),
        };
    }
    if let Some(def) = node.as_def_node() {
        let name = def.name().as_slice();
        let category = if def.receiver().is_some() {
            class_method_category(&def, right)
        } else if name == b"initialize" {
            "initializer".to_owned()
        } else {
            let visibility =
                inline_visibility(name, right).unwrap_or_else(|| visibility_section(left));
            format!("{}_methods", String::from_utf8_lossy(visibility))
        };
        return Some(find_category(category.as_bytes()).map_or(category, str::to_owned));
    }
    if node.as_constant_write_node().is_some() || node.as_constant_path_write_node().is_some() {
        return Some(
            find_category(b"constants")
                .unwrap_or("constants")
                .to_owned(),
        );
    }
    None
}

/// `find_send_node_category`.
fn send_category(call: &CallNode<'_>, visibility: &[u8]) -> String {
    let name = call.name().as_slice();
    let key = find_category(name)
        .map_or_else(|| String::from_utf8_lossy(name).into_owned(), str::to_owned);
    let visibility_key = if def_modifier(call) {
        let name = String::from_utf8_lossy(name);
        if name.ends_with("_class_method") {
            format!("{name}s")
        } else {
            format!("{name}_methods")
        }
    } else {
        format!("{}_{key}", String::from_utf8_lossy(visibility))
    };
    if EXPECTED_ORDER.contains(&visibility_key.as_str()) {
        visibility_key
    } else {
        key
    }
}

fn find_category(name: &[u8]) -> Option<&'static str> {
    CATEGORIES
        .iter()
        .find(|(_, names)| names.contains(&name))
        .map(|&(category, _)| category)
}

/// rubocop-ast's `def_modifier?`: a send with no receiver whose first
/// argument is a `def`/`defs`, or another such send.
fn def_modifier(call: &CallNode<'_>) -> bool {
    if call.receiver().is_some() {
        return false;
    }
    match ast::call_arguments(call).first() {
        Some(Node::DefNode { .. }) => true,
        Some(argument) => argument
            .as_call_node()
            .filter(|inner| is_send(inner))
            .is_some_and(|inner| def_modifier(&inner)),
        None => false,
    }
}

/// A parser `send`: neither safe navigation nor a literal block.
fn is_send(call: &CallNode<'_>) -> bool {
    !call.is_safe_navigation()
        && call
            .block()
            .is_none_or(|block| block.as_block_node().is_none())
}

/// The nearest left bare `private`/`protected`/`public`, else public.
fn visibility_section(left: &[Node<'_>]) -> &'static [u8] {
    left.iter()
        .rev()
        .find_map(bare_visibility)
        .unwrap_or(b"public")
}

fn bare_visibility(node: &Node<'_>) -> Option<&'static [u8]> {
    let call = node.as_call_node()?;
    if call.receiver().is_some() || call.arguments().is_some() || call.block().is_some() {
        return None;
    }
    VISIBILITY_SCOPES
        .into_iter()
        .find(|&scope| scope == call.name().as_slice())
}

/// The last right sibling send with no receiver named one of `methods`
/// whose arguments include the symbol `name`.
fn naming_modifier(
    name: &[u8],
    right: &[Node<'_>],
    methods: &[&'static [u8]],
) -> Option<&'static [u8]> {
    right.iter().rev().find_map(|sibling| {
        let call = sibling.as_call_node()?;
        if call.receiver().is_some() || !is_send(&call) {
            return None;
        }
        let method = methods
            .iter()
            .copied()
            .find(|&m| m == call.name().as_slice())?;
        ast::call_arguments(&call)
            .iter()
            .any(|argument| {
                argument
                    .as_symbol_node()
                    .is_some_and(|symbol| symbol.unescaped() == name)
            })
            .then_some(method)
    })
}

fn inline_visibility(name: &[u8], right: &[Node<'_>]) -> Option<&'static [u8]> {
    naming_modifier(name, right, &VISIBILITY_SCOPES)
}

fn class_method_category(def: &DefNode<'_>, right: &[Node<'_>]) -> String {
    match naming_modifier(def.name().as_slice(), right, &CLASS_METHOD_MODIFIERS) {
        Some(modifier) => format!("{}s", String::from_utf8_lossy(modifier)),
        None => "public_class_methods".to_owned(),
    }
}

/// An unqualified constant named by symbol in a `private_constant` send
/// (any receiver) of the same statement list.
fn private_constant(element: &Node<'_>, siblings: &[Node<'_>]) -> bool {
    let Some(constant) = element.as_constant_write_node() else {
        return false;
    };
    let name = constant.name().as_slice();
    siblings.iter().any(|sibling| {
        sibling.as_call_node().is_some_and(|call| {
            is_send(&call)
                && call.name().as_slice() == b"private_constant"
                && ast::call_arguments(&call).iter().any(|argument| {
                    argument
                        .as_symbol_node()
                        .is_some_and(|symbol| symbol.unescaped() == name)
                })
        })
    })
}

#[cfg(test)]
mod tests;
