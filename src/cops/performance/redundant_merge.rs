//! `Performance/RedundantMerge`: `hash.merge!(a: 1)` whose result is not
//! used is `hash[:a] = 1`. Ported from rubocop-performance (MIT License,
//! Copyright (c) 2012-26 Bozhidar Batsov).
use ruby_prism::Node;

use crate::{
    cops::{
        Cop, NodeContext, ast,
        basic_literal::is_basic_literal,
        settings::{Kind, Setting, Values},
        style::correction::{leading_spaces, value_used},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

/// Layout/IndentationWidth's `Width`, which rustocop fixes at 2.
const INDENT: &str = "  ";

pub struct RedundantMerge {
    /// `MaxKeyValuePairs`.
    max_pairs: usize,
}

impl Default for RedundantMerge {
    fn default() -> Self {
        RedundantMerge { max_pairs: 2 }
    }
}

impl Cop for RedundantMerge {
    fn name(&self) -> &'static str {
        "Performance/RedundantMerge"
    }

    // `Safe: false`: the receiver may not be a Hash.
    fn unsafe_fixes(&self) -> bool {
        true
    }

    fn settings(&self) -> &'static [Setting] {
        &[Setting {
            name: "max_key_value_pairs",
            kind: Kind::Size,
        }]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(RedundantMerge {
            max_pairs: values
                .count("max_key_value_pairs")
                .unwrap_or(self.max_pairs),
        }))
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
        // `(send $!nil? :merge! [(hash $...) !kwsplat_type?])`.
        let Some(call) = node.as_call_node() else {
            return;
        };
        // A literal block uses the value: it is the send's parent.
        if call.name().as_slice() != b"merge!"
            || call.is_safe_navigation()
            || ast::has_literal_block(node)
        {
            return;
        }
        let Some(receiver) = call.receiver() else {
            return;
        };
        let [hash] = &ast::call_arguments(&call)[..] else {
            return;
        };
        let elements: Vec<Node<'pr>> = if let Some(hash) = hash.as_hash_node() {
            hash.elements().iter().collect()
        } else if let Some(hash) = hash.as_keyword_hash_node() {
            hash.elements().iter().collect()
        } else {
            return;
        };
        // `non_redundant_merge?`: no pairs, too many, a double splat (an
        // anonymous `**` makes RuboCop raise), or a used value.
        let Some(pairs) = elements
            .iter()
            .map(|e| e.as_assoc_node())
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        if pairs.is_empty()
            || pairs.len() > 1 && !ast::is_pure(&receiver)
            || pairs.len() > self.max_pairs
        {
            return;
        }
        let ancestors: Vec<&Node<'pr>> = cx.ancestors().collect();
        if value_used(node, cx.ancestors()) && !built_by_each_with_object(&receiver, &ancestors) {
            return;
        }

        let range = node.location().start_offset()..ast::source_end(node);
        let bytes =
            |n: &Node<'_>| &file.bytes[n.location().start_offset()..n.location().end_offset()];
        // `to_assignments`: `receiver[key] = value` for each pair, as raw
        // bytes.
        let assignments: Vec<Vec<u8>> = pairs
            .iter()
            .map(|pair| {
                let key = pair.key();
                let colon = pair.operator_loc().is_none();
                // A `key:` label's own source has no colon.
                let mut key_source = bytes(&key);
                if colon {
                    key_source = key_source.strip_suffix(b":").unwrap_or(key_source);
                }
                let value = pair.value();
                let value_source = if value.as_implicit_node().is_some() {
                    key_source
                } else {
                    bytes(&value)
                };
                let mut out = bytes(&receiver).to_vec();
                out.push(b'[');
                if key.as_symbol_node().is_some() && colon && is_basic_literal(&key, file) {
                    out.push(b':');
                }
                out.extend_from_slice(key_source);
                out.extend_from_slice(b"] = ");
                out.extend_from_slice(value_source);
                out
            })
            .collect();
        let message = format!(
            "Use `{}` instead of `{}`.",
            assignments
                .iter()
                .map(|a| file.reference_source(a))
                .collect::<Vec<_>>()
                .join("; "),
            file.reference_source(&file.bytes[range.clone()])
        );
        let correction = cx
            .corrections_requested()
            .then(|| {
                let assignments = assignments
                    .iter()
                    .map(|a| std::str::from_utf8(a).ok())
                    .collect::<Option<Vec<_>>>()?;
                let new_source = assignments.join("\n");
                // The program's only statement has no parent.
                let root = matches!(
                    ancestors[..],
                    [statements @ Node::StatementsNode { .. }, Node::ProgramNode { .. }]
                        if statements.as_statements_node().unwrap().body().len() == 1
                );
                if root || pairs.len() == 1 {
                    return Some(Correction {
                        range: range.clone(),
                        replacement: new_source,
                    });
                }
                let leading = leading_spaces(file, range.start);
                if let Some(modifier) = modifier_parent(&ancestors) {
                    let text =
                        |l: ruby_prism::Location<'pr>| std::str::from_utf8(l.as_slice()).ok();
                    let body = new_source.replace('\n', &format!("\n{INDENT}{leading}"));
                    return Some(Correction {
                        range: modifier.node.location().start_offset()
                            ..modifier.node.location().end_offset(),
                        replacement: format!(
                            "{} {}\n{leading}{INDENT}{body}\n{leading}end",
                            text(modifier.keyword)?,
                            text(modifier.condition.location())?
                        ),
                    });
                }
                Some(Correction {
                    range: range.clone(),
                    replacement: new_source.replace('\n', &format!("\n{leading}")),
                })
            })
            .flatten();
        let (line, col) = file.line_col(range.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: file.line_of(range.end.saturating_sub(1).max(range.start)),
            message,
            correction,
        });
    }
}

struct Modifier<'a, 'pr> {
    node: &'a Node<'pr>,
    keyword: ruby_prism::Location<'pr>,
    condition: Node<'pr>,
}

/// `modifier_flow_control?(node.parent)`: the node is the body of a
/// modifier `if`, `unless`, `while` or `until` (not `begin … end while`).
fn modifier_parent<'a, 'pr>(ancestors: &[&'a Node<'pr>]) -> Option<Modifier<'a, 'pr>> {
    let [statements, parent, ..] = ancestors else {
        return None;
    };
    if statements.as_statements_node()?.body().len() != 1 {
        return None;
    }
    let (keyword, condition) = match parent {
        Node::IfNode { .. } => {
            let n = parent.as_if_node()?;
            let keyword = n.if_keyword_loc()?;
            if keyword.as_slice() != b"if" || n.end_keyword_loc().is_some() {
                return None;
            }
            (keyword, n.predicate())
        }
        Node::UnlessNode { .. } => {
            let n = parent.as_unless_node()?;
            if n.end_keyword_loc().is_some() {
                return None;
            }
            (n.keyword_loc(), n.predicate())
        }
        Node::WhileNode { .. } => {
            let n = parent.as_while_node()?;
            if n.closing_loc().is_some() || n.is_begin_modifier() {
                return None;
            }
            (n.keyword_loc(), n.predicate())
        }
        Node::UntilNode { .. } => {
            let n = parent.as_until_node()?;
            if n.closing_loc().is_some() || n.is_begin_modifier() {
                return None;
            }
            (n.keyword_loc(), n.predicate())
        }
        _ => return None,
    };
    Some(Modifier {
        node: parent,
        keyword,
        condition,
    })
}

/// `EachWithObjectInspector#value_used?`: the receiver, past its chain of
/// sends, is the local named by the second block parameter of an
/// `each_with_object` block whose body is the node, alone or among others
/// (`parent`, or past a `begin` its parent).
fn built_by_each_with_object(receiver: &Node<'_>, ancestors: &[&Node<'_>]) -> bool {
    // `unwind`: `hash[:a].bar` is `hash`, past sends (not a `csend`, a
    // literal block's send or a folded `- 1`).
    let mut owned;
    let mut receiver = receiver;
    while let Some(call) = receiver.as_call_node()
        && !call.is_safe_navigation()
        && !ast::has_literal_block(receiver)
        && ast::negated_numeric_literal(receiver).is_none()
    {
        let Some(inner) = call.receiver() else {
            return false;
        };
        owned = inner;
        receiver = &owned;
    }
    let Some(name) = receiver.as_local_variable_read_node().map(|l| l.name()) else {
        return false;
    };
    // The block: `(block (send _ :each_with_object _) (args _ $_) ...)`.
    let block = match ancestors {
        [
            Node::StatementsNode { .. },
            block @ Node::BlockNode { .. },
            call,
            ..,
        ] => Some((*block, *call)),
        [
            Node::StatementsNode { .. },
            Node::ParenthesesNode { .. },
            statements @ Node::StatementsNode { .. },
            block @ Node::BlockNode { .. },
            call,
            ..,
        ] if statements.as_statements_node().unwrap().body().len() == 1 => Some((*block, *call)),
        _ => None,
    };
    let Some((block, call)) = block else {
        return false;
    };
    let Some(call) = call.as_call_node() else {
        return false;
    };
    if call.name().as_slice() != b"each_with_object"
        || call.is_safe_navigation()
        || ast::call_arguments(&call).len() != 1
    {
        return false;
    }
    let Some(parameters) = block
        .as_block_node()
        .and_then(|b| b.parameters())
        .and_then(|p| p.as_block_parameters_node())
    else {
        return false;
    };
    let mut names: Vec<Option<Vec<u8>>> = Vec::new();
    if let Some(list) = parameters.parameters() {
        let name = |n: &Node<'_>| -> Option<Vec<u8>> {
            let name = match n {
                Node::RequiredParameterNode { .. } => n.as_required_parameter_node()?.name(),
                Node::OptionalParameterNode { .. } => n.as_optional_parameter_node()?.name(),
                Node::RestParameterNode { .. } => n.as_rest_parameter_node()?.name()?,
                Node::RequiredKeywordParameterNode { .. } => {
                    n.as_required_keyword_parameter_node()?.name()
                }
                Node::OptionalKeywordParameterNode { .. } => {
                    n.as_optional_keyword_parameter_node()?.name()
                }
                Node::KeywordRestParameterNode { .. } => {
                    n.as_keyword_rest_parameter_node()?.name()?
                }
                Node::BlockParameterNode { .. } => n.as_block_parameter_node()?.name()?,
                // `(mlhs …)` has no name: RuboCop raises.
                _ => return None,
            };
            Some(name.as_slice().to_vec())
        };
        for n in list.requireds().iter().chain(list.optionals().iter()) {
            names.push(name(&n));
        }
        if let Some(rest) = list.rest()
            && rest.as_implicit_rest_node().is_none()
        {
            names.push(name(&rest));
        }
        for n in list.posts().iter().chain(list.keywords().iter()) {
            names.push(name(&n));
        }
        if let Some(rest) = list.keyword_rest() {
            names.push(name(&rest));
        }
        if let Some(block) = list.block() {
            names.push(name(&block.as_node()));
        }
    }
    for local in parameters.locals().iter() {
        names.push(
            local
                .as_block_local_variable_node()
                .map(|l| l.name().as_slice().to_vec()),
        );
    }
    let [_, Some(second)] = &names[..] else {
        return false;
    };
    second.as_slice() == name.as_slice()
}

#[cfg(test)]
mod tests;
