//! `Style/ArgumentsForwarding`: `...` for arguments that a method only passes
//! on, and otherwise anonymous `*`, `**` and `&`. `use_anonymous_forwarding =
//! false` keeps only `...`. Naming/BlockForwarding's `explicit` style leaves
//! out the anonymous `&`.

use std::collections::HashSet;

use ruby_prism::{DefNode, Node};

use crate::{
    cops::{
        Cop, NodeContext, ast,
        settings::{Kind, Setting, Values},
        style::correction::{add_call_parentheses, add_parameter_parentheses, attach_edits},
        variables::{binds_pattern, local_use},
        walk::{NodeVisitor, walk},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Default)]
pub struct ArgumentsForwarding {
    /// `UseAnonymousForwarding: false`.
    no_anonymous: bool,
    /// Naming/BlockForwarding is enabled with `EnforcedStyle: explicit`
    /// (upstream's `explicit_block_name?`).
    explicit_block: bool,
}
const ALL: &str = "Use shorthand syntax `...` for arguments forwarding.";
const PARTIAL: [&str; 3] = [
    "Use anonymous positional arguments forwarding (`*`).",
    "Use anonymous keyword arguments forwarding (`**`).",
    "Use anonymous block arguments forwarding (`&`).",
];
/// The parameter names that say nothing, after `*`, `**` and `&`.
const REDUNDANT: [(&[u8], &[&[u8]]); 3] = [
    (b"*", &[b"args", b"arguments"]),
    (b"**", &[b"kwargs", b"options", b"opts"]),
    (b"&", &[b"blk", b"block", b"proc"]),
];
type Span = (usize, usize);
fn span(node: &Node<'_>) -> Span {
    (node.location().start_offset(), node.location().end_offset())
}

impl Cop for ArgumentsForwarding {
    fn name(&self) -> &'static str {
        "Style/ArgumentsForwarding"
    }

    fn settings(&self) -> &'static [Setting] {
        const ANONYMOUS: Setting = Setting {
            name: "use_anonymous_forwarding",
            kind: Kind::Flag,
        };
        &[ANONYMOUS]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(ArgumentsForwarding {
            no_anonymous: values
                .flag("use_anonymous_forwarding")
                .map_or(self.no_anonymous, |anonymous| !anonymous),
            ..*self
        }))
    }

    fn with_companions(&self, companions: &crate::cops::Companions) -> Option<Box<dyn Cop>> {
        Some(Box::new(ArgumentsForwarding {
            explicit_block: companions.block_forwarding_explicit,
            ..*self
        }))
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_def_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(def) = node.as_def_node() else {
            return;
        };
        let (Some(parameters), Some(body)) = (def.parameters(), def.body()) else {
            return;
        };
        let parameters_and_names = [
            parameters
                .rest()
                .filter(|n| n.as_rest_parameter_node().is_some()),
            parameters
                .keyword_rest()
                .filter(|n| n.as_keyword_rest_parameter_node().is_some()),
            parameters.block().map(|n| n.as_node()),
        ]
        .into_iter()
        .zip(REDUNDANT);
        let mut forwardable = Vec::new();
        for (parameter, (sigil, names)) in parameters_and_names {
            forwardable.push(parameter.and_then(|node| {
                let name = node.location().as_slice().strip_prefix(sigil)?;
                (name.is_empty() || names.contains(&name)).then_some(Parameter {
                    node,
                    name,
                    referenced: false,
                })
            }));
        }
        if forwardable.iter().all(Option::is_none) {
            return;
        }
        let mut collector = Collector {
            only_statement: body
                .as_statements_node()
                .filter(|n| n.body().iter().count() == 1)
                .and_then(|n| n.body().first())
                .map(|n| span(&n)),
            body: span(&body),
            frames: vec![Frame {
                in_block: cx.ancestors().any(starts_block),
                ..Frame::default()
            }],
            calls: Vec::new(),
            referenced: HashSet::new(),
        };
        walk(&mut collector, node);
        for parameter in forwardable.iter_mut().flatten() {
            parameter.referenced =
                !parameter.name.is_empty() && collector.referenced.contains(parameter.name);
        }
        let classified: Vec<_> = collector
            .calls
            .iter()
            .filter_map(|(call, in_block)| classify(call, *in_block, &def, &forwardable))
            .collect();
        if classified.is_empty() {
            return;
        }
        let forward_all = classified.iter().all(|c| c.all)
            && !collector.calls.iter().any(|(call, _)| {
                !classified.iter().any(|c| std::ptr::eq(c.call, call))
                    && arguments(call).iter().any(|arg| {
                        arg.as_splat_node()
                            .is_some_and(|s| s.expression().is_none())
                            || hash_elements(arg).iter().any(|e| {
                                e.as_assoc_splat_node().is_some_and(|s| s.value().is_none())
                            })
                    })
            });
        let mut report = Report {
            cop: self,
            nested: cx.ancestors().any(|n| n.as_def_node().is_some()),
            first: out.len(),
            parenthesized: HashSet::new(),
            edits: Vec::new(),
            file,
            out,
        };
        if forward_all {
            for c in &classified {
                let first = match &c.forwards[0] {
                    Some(rest) => span(rest).0,
                    None => c.last_anonymous_rest,
                };
                let end = arguments(c.call).last().map_or(first, |arg| span(arg).1);
                report.add((first, end), ALL, "...", Some(Owner::Call(c.call)));
            }
            if let Some(first) = forwardable[..2].iter().flatten().next() {
                report.add(
                    (span(&first.node).0, parameters.location().end_offset()),
                    ALL,
                    "...",
                    Some(Owner::Def(&def)),
                );
            }
        } else if !self.no_anonymous {
            for c in &classified {
                for (kind, forwarded) in c.forwards.iter().enumerate() {
                    let Some(forwarded) = forwarded else { continue };
                    if kind == 2 && self.explicit_block {
                        continue;
                    }
                    // Upstream adds missing parentheses with the first of the
                    // edits to a call's arguments.
                    let parenthesize = kind == 0 || c.forwards[0].is_none();
                    let sigil = std::str::from_utf8(REDUNDANT[kind].0).unwrap();
                    let parameter = forwardable[kind].as_ref().map(|p| &p.node);
                    for (node, owner) in [
                        (parameter, Owner::Def(&def)),
                        (Some(forwarded), Owner::Call(c.call)),
                    ] {
                        let Some(node) = node else { continue };
                        if kind == 2 && node.location().as_slice() == b"&" {
                            continue;
                        }
                        let owner = parenthesize.then_some(owner);
                        report.add(span(node), PARTIAL[kind], sigil, owner);
                    }
                }
            }
        }
        let Report {
            first, edits, out, ..
        } = report;
        if cx.corrections_requested() {
            attach_edits(file, &mut out[first..], edits);
        }
    }
}

/// What the parentheses around forwarded arguments belong to.
enum Owner<'a, 'pr> {
    Def(&'a DefNode<'pr>),
    Call(&'a Node<'pr>),
}

struct Report<'a> {
    cop: &'a ArgumentsForwarding,
    /// Whether the method is in another, whose offenses may be the same.
    nested: bool,
    first: usize,
    parenthesized: HashSet<Span>,
    edits: Vec<Vec<Correction>>,
    file: &'a SourceFile,
    out: &'a mut Vec<Offense>,
}
impl Report<'_> {
    /// RuboCop's `add_offense`, which reports a range only once. `owner` gets
    /// parentheses if it has none.
    fn add(
        &mut self,
        (start, end): Span,
        message: &str,
        replacement: &str,
        owner: Option<Owner<'_, '_>>,
    ) {
        let (line, col) = self.file.line_col(start);
        let since = if self.nested { 0 } else { self.first };
        if self.out[since..].iter().any(|o| {
            (o.line, o.col) == (line, col)
                && o.cop == self.cop.name()
                && o.end_line == self.file.line_of(end.saturating_sub(1))
        }) {
            return;
        }
        self.out.push(Offense {
            cop: self.cop.name(),
            severity: self.cop.severity(),
            message: message.into(),
            line,
            col,
            end_line: self.file.line_of(end.saturating_sub(1)),
            correction: None,
        });
        let mut edits = vec![Correction {
            range: start..end,
            replacement: replacement.into(),
        }];
        match owner {
            Some(Owner::Def(def)) => {
                if def.lparen_loc().is_none()
                    && let Some(parameters) = def.parameters()
                    && self.parenthesized.insert(span(&def.as_node()))
                {
                    edits.extend(add_parameter_parentheses(&parameters, self.file));
                }
            }
            Some(Owner::Call(call)) => {
                if let Some(selector_end) = missing_parentheses(call)
                    && self.parenthesized.insert(span(call))
                {
                    let end = ast::send_end(call)
                        .unwrap_or(0)
                        .max(arguments(call).last().map_or(0, |arg| span(arg).1));
                    edits.extend(add_call_parentheses(selector_end, end));
                }
            }
            None => {}
        }
        self.edits.push(edits);
    }
}

/// The end of the selector of a call whose arguments have no parentheses and
/// may get them, unlike those of an operator, a setter or an index.
fn missing_parentheses(call: &Node<'_>) -> Option<usize> {
    if let Some(call) = call.as_call_node() {
        let name = call.name();
        let operator = ast::is_operator_method(name.as_slice());
        (call.closing_loc().is_none()
            && !call.is_attribute_write()
            && !(operator && call.call_operator_loc().is_none()))
        .then(|| call.message_loc().map(|l| l.end_offset()))
        .flatten()
    } else if let Some(call) = call.as_super_node() {
        (call.rparen_loc().is_none()).then(|| call.keyword_loc().end_offset())
    } else {
        let call = call.as_yield_node()?;
        (call.rparen_loc().is_none()).then(|| call.keyword_loc().end_offset())
    }
}

/// A parameter that may be made anonymous.
struct Parameter<'pr> {
    node: Node<'pr>,
    /// Empty when it already is.
    name: &'pr [u8],
    /// Whether the body reads the name other than to pass it on, or assigns
    /// it.
    referenced: bool,
}

struct Classification<'a, 'pr> {
    call: &'a Node<'pr>,
    all: bool,
    forwards: [Option<Node<'pr>>; 3],
    /// Where the last anonymous `*` argument starts.
    last_anonymous_rest: usize,
}

/// RuboCop's `SendNodeClassifier`.
fn classify<'a, 'pr>(
    call: &'a Node<'pr>,
    in_block: bool,
    def: &DefNode<'pr>,
    forwardable: &[Option<Parameter<'pr>>],
) -> Option<Classification<'a, 'pr>> {
    let args = arguments(call);
    let passes = |value: Option<Node<'pr>>, kind: usize| {
        let Some(parameter) = &forwardable[kind] else {
            return kind == 2 && value.is_none();
        };
        match value {
            None => kind == 2,
            Some(value) => {
                !parameter.referenced
                    && value
                        .as_local_variable_read_node()
                        .is_some_and(|v| v.name().as_slice() == parameter.name)
            }
        }
    };
    let rest = args.iter().find_map(|arg| {
        let splat = arg.as_splat_node()?;
        passes(splat.expression(), 0).then(|| splat.as_node())
    });
    let mut only_keyword = false;
    let keywords = args.iter().find_map(|arg| {
        let elements = hash_elements(arg);
        only_keyword = elements.len() == 1;
        elements.into_iter().find(|e| {
            e.as_assoc_splat_node()
                .is_some_and(|s| passes(s.value(), 1))
        })
    });
    let block_referenced = forwardable[2].as_ref().is_some_and(|p| p.referenced);
    let block = args.iter().find_map(|arg| {
        let block = arg.as_block_argument_node()?;
        (!block_referenced && passes(block.expression(), 2)).then(|| block.as_node())
    });
    if rest.is_none() && keywords.is_none() && block.is_none() {
        return None;
    }
    let parameters = def.parameters()?;
    let anonymous = |kind: usize| {
        forwardable[kind]
            .as_ref()
            .is_some_and(|p| p.name.is_empty())
    };
    let all_anonymous = !in_block
        && def.receiver().is_none()
        && parameters.posts().is_empty()
        && parameters.keywords().is_empty()
        && (0..3).all(anonymous)
        && call.as_call_node().is_some_and(|c| !c.is_safe_navigation())
        && matches!(&args[..], [.., rest, keywords, block]
            if rest.as_splat_node().is_some_and(|s| s.expression().is_none())
                && matches!(&hash_elements(keywords)[..], [only]
                    if only.as_assoc_splat_node().is_some_and(|s| s.value().is_none()))
                && block.as_block_argument_node().is_some_and(|b| b.expression().is_none()));
    let no_post_rest = rest.as_ref().is_some_and(|rest| {
        let next = args.iter().skip_while(|arg| span(arg) != span(rest)).nth(1);
        next.is_none_or(|arg| {
            matches!(
                arg,
                Node::HashNode { .. }
                    | Node::KeywordHashNode { .. }
                    | Node::BlockArgumentNode { .. }
            )
        })
    });
    let no_additional = parameters.requireds().is_empty()
        && parameters.optionals().is_empty()
        && parameters.posts().is_empty()
        && args.len() == forwardable.iter().flatten().count();
    let all = all_anonymous
        || !forwardable.iter().flatten().any(|p| p.referenced)
            && rest.is_some()
            && keywords.is_some()
            && !ast::has_literal_block(call)
            && forwardable[2].is_some()
            && block.is_some()
            && parameters.keywords().is_empty()
            && only_keyword
            && (no_additional || no_post_rest);
    let last_anonymous_rest = args
        .iter()
        .rev()
        .find(|arg| {
            arg.as_splat_node()
                .is_some_and(|s| s.expression().is_none())
        })
        .map_or(0, |arg| span(arg).0);
    Some(Classification {
        call,
        all,
        forwards: [rest, keywords, block],
        last_anonymous_rest,
    })
}

/// Collects the calls of a method and the locals of its body that are used
/// other than to pass them on.
struct Collector<'pr> {
    /// The body when it is one statement; RuboCop looks only below it.
    only_statement: Option<Span>,
    body: Span,
    frames: Vec<Frame>,
    calls: Vec<(Node<'pr>, bool)>,
    referenced: HashSet<&'pr [u8]>,
}
#[derive(Clone, Copy, Default)]
struct Frame {
    in_block: bool,
    in_body: bool,
    pattern: bool,
    /// A splat, a double splat or a block argument.
    forwards: bool,
}
/// Whether `node` is a `block` in RuboCop's AST: a lambda, or a call with a
/// block, whose receiver and arguments are in the block too.
fn starts_block(node: &Node<'_>) -> bool {
    node.as_lambda_node().is_some() || ast::has_literal_block(node)
}
impl<'pr> NodeVisitor<'pr> for Collector<'pr> {
    fn enter(&mut self, node: Node<'pr>) {
        let parent = self.frames.last().copied().unwrap_or_default();
        let frame = Frame {
            in_block: parent.in_block || starts_block(&node),
            in_body: parent.in_body || self.frames.len() == 2 && span(&node) == self.body,
            pattern: binds_pattern(&node, parent.pattern),
            forwards: matches!(
                node,
                Node::SplatNode { .. }
                    | Node::AssocSplatNode { .. }
                    | Node::BlockArgumentNode { .. }
            ),
        };
        self.frames.push(frame);
        if frame.in_body
            && let Some((name, _)) = local_use(&node, frame.pattern)
        {
            let read = matches!(
                node,
                Node::LocalVariableReadNode { .. } | Node::ItLocalVariableReadNode { .. }
            );
            let whole_body = (read || node.as_local_variable_write_node().is_some())
                && self.frames.len() == 4
                && self.only_statement == Some(span(&node));
            if !whole_body && !(read && parent.forwards) {
                self.referenced.insert(name);
            }
        }
        if matches!(
            node,
            Node::CallNode { .. }
                | Node::SuperNode { .. }
                | Node::YieldNode { .. }
                | Node::IndexOperatorWriteNode { .. }
                | Node::IndexOrWriteNode { .. }
                | Node::IndexAndWriteNode { .. }
                | Node::IndexTargetNode { .. }
        ) {
            self.calls.push((node, frame.in_block));
        }
    }
    fn leave(&mut self) {
        self.frames.pop();
    }
}

fn hash_elements<'pr>(node: &Node<'pr>) -> Vec<Node<'pr>> {
    if let Some(hash) = node.as_hash_node() {
        hash.elements().iter().collect()
    } else if let Some(hash) = node.as_keyword_hash_node() {
        hash.elements().iter().collect()
    } else {
        vec![]
    }
}
fn arguments<'pr>(node: &Node<'pr>) -> Vec<Node<'pr>> {
    let (arguments, block) = if let Some(call) = node.as_call_node() {
        (call.arguments(), call.block())
    } else if let Some(call) = node.as_super_node() {
        (call.arguments(), call.block())
    } else if let Some(call) = node.as_yield_node() {
        (call.arguments(), None)
    } else if let Some(call) = node.as_index_operator_write_node() {
        (call.arguments(), call.block().map(|b| b.as_node()))
    } else if let Some(call) = node.as_index_or_write_node() {
        (call.arguments(), call.block().map(|b| b.as_node()))
    } else if let Some(call) = node.as_index_and_write_node() {
        (call.arguments(), call.block().map(|b| b.as_node()))
    } else if let Some(call) = node.as_index_target_node() {
        (call.arguments(), call.block().map(|b| b.as_node()))
    } else {
        return vec![];
    };
    let mut args: Vec<_> = arguments
        .map(|a| a.arguments().iter().collect())
        .unwrap_or_default();
    if let Some(block) = block.filter(|b| b.as_block_argument_node().is_some()) {
        args.push(block)
    }
    args
}

/// The methods that can see parameter names, for Style/SuperArguments.
pub(super) fn observer(name: &[u8]) -> bool {
    matches!(
        name,
        b"local_variables"
            | b"binding"
            | b"eval"
            | b"class_eval"
            | b"module_eval"
            | b"instance_eval"
            | b"method"
            | b"public_method"
            | b"singleton_method"
            | b"instance_method"
            | b"public_instance_method"
            | b"parameters"
            | b"arity"
            | b"source_location"
            | b"set_trace_func"
            | b"send"
            | b"__send__"
            | b"public_send"
            | b"to_proc"
            | b"enum_for"
            | b"to_enum"
            | b"alias_method"
            | b"const_get"
            | b"load"
            | b"require"
            | b"require_relative"
            | b"method_added"
            | b"singleton_method_added"
            | b"inherited"
            | b"method_missing"
            | b"respond_to_missing?"
    )
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's `spec/rubocop/cop/style/arguments_forwarding_spec.rb`
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).

    use crate::{offense::Offense, pipeline::lint_str};

    fn offenses(source: &str) -> Vec<Offense> {
        assert_eq!(
            ruby_prism::parse(source.as_bytes()).errors().count(),
            0,
            "{source}"
        );
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Style/ArgumentsForwarding")
            .collect()
    }

    #[test]
    fn every_applicable_pinned_correction_pair_is_accounted_for() {
        // All 88 matching expect_correction calls at the pin, deduplicated to
        // 80 exact pairs. spec_lines identify every original correction call.
        let pairs: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/arguments_forwarding_corrections.json"
        ))
        .unwrap();
        let pairs = pairs.as_array().unwrap();
        assert_eq!(pairs.len(), 80);
        assert_eq!(
            pairs
                .iter()
                .map(|p| p["spec_lines"].as_array().unwrap().len())
                .sum::<usize>(),
            88
        );
        for pair in pairs {
            let before = pair["before"].as_str().unwrap();
            let after = pair["after"].as_str().unwrap();
            crate::cops::testing::assert_correction(
                &super::ArgumentsForwarding::default(),
                before,
                after,
            );
        }
    }

    #[test]
    fn canonical_safe_corrections_are_atomic_and_parenthesize_commands() {
        use crate::cops::testing::assert_correction;
        for (before, after) in [
            (
                "def foo(*args, **kwargs, &block)\n  bar(*args, **kwargs, &block)\nend\n",
                "def foo(...)\n  bar(...)\nend\n",
            ),
            (
                "def foo(*args, **kwargs, &block); -> { bar(*args, **kwargs, &block) }.call; end\n",
                "def foo(...); -> { bar(...) }.call; end\n",
            ),
            (
                "def foo *args, &block\n  bar *args, &block\nend\n",
                "def foo(*, &)\n  bar(*, &)\nend\n",
            ),
            (
                "def foo(**kwargs)\n  bar(**kwargs)\nend\n",
                "def foo(**)\n  bar(**)\nend\n",
            ),
            (
                "def foo(&block)\n  bar(&block)\nend\n",
                "def foo(&)\n  bar(&)\nend\n",
            ),
            (
                "def foo(*, **, &)\n  bar(*, **, &)\nend\n",
                "def foo(...)\n  bar(...)\nend\n",
            ),
        ] {
            assert_correction(&super::ArgumentsForwarding::default(), before, after);
            let found = crate::cops::testing::correction_offenses(
                &super::ArgumentsForwarding::default(),
                before,
            );
            assert!(found.iter().all(|o| o.correction.is_some()));
        }
    }

    #[test]
    fn nested_commands_and_grouped_arguments_keep_all_delimiters() {
        crate::cops::testing::assert_correction(
            &super::ArgumentsForwarding::default(),
            "def foo(*args, &block)\n outer *args, (inner &block)\nend\n",
            "def foo(*, &)\n outer(*, (inner(&)))\nend\n",
        );
    }

    #[test]
    fn operator_commands_are_parenthesized_but_infix_setter_and_index_syntax_is_not() {
        use crate::cops::testing::assert_correction;
        for operator in ["+", "==", "===", "<=", ">=", "!=", "=~", "!~", "[]"] {
            let before = format!("def foo(*args); obj.{operator} *args; end\n");
            let after = format!("def foo(*); obj.{operator}(*); end\n");
            assert_correction(&super::ArgumentsForwarding::default(), &before, &after);
        }
        for call in [
            "obj << {**kwargs}",
            "obj.foo = {**kwargs}",
            "obj[key] = {**kwargs}",
            "obj&.foo = {**kwargs}",
        ] {
            let before = format!("def foo(**kwargs); {call}; end\n");
            assert_correction(
                &super::ArgumentsForwarding::default(),
                &before,
                &before.replace("**kwargs", "**"),
            );
        }
    }

    #[test]
    fn partial_forwarding_keeps_positional_keyword_and_block_semantics_separate() {
        for (param, message) in [
            (
                "*args",
                "Use anonymous positional arguments forwarding (`*`).",
            ),
            (
                "**kwargs",
                "Use anonymous keyword arguments forwarding (`**`).",
            ),
            ("&block", "Use anonymous block arguments forwarding (`&`)."),
        ] {
            let source = format!("def foo({param})\n  bar({param})\nend\n");
            let found = offenses(&source);
            assert_eq!(found.len(), 2, "{source}");
            for (offense, position) in found.iter().zip([(1, 9), (2, 7)]) {
                assert_eq!((offense.line, offense.col), position);
                assert_eq!(offense.message, message);
            }
        }
    }

    #[test]
    fn forwarding_in_parameter_defaults_is_collected_in_the_method_scope() {
        // Names before their parameter declaration are method calls, not
        // reads of that later keyword-rest/block parameter.
        for (source, expected) in [
            (
                "def foo(*args, x: bar(*args))\n  baz(*args)\nend\n",
                vec![(1, 9, 0), (1, 23, 0), (2, 7, 0)],
            ),
            (
                "def foo(x = bar(**kwargs), **kwargs)\n  baz(**kwargs)\nend\n",
                vec![(1, 28, 1), (2, 7, 1)],
            ),
            (
                "def foo(x = bar(&block), &block)\n  baz(&block)\nend\n",
                vec![(1, 26, 2), (2, 7, 2)],
            ),
        ] {
            let found = offenses(source);
            assert_eq!(found.len(), expected.len(), "{source}");
            for (offense, (line, col, kind)) in found.iter().zip(expected) {
                assert_eq!((offense.line, offense.col), (line, col), "{source}");
                assert_eq!(offense.message, super::PARTIAL[kind], "{source}");
            }
        }
        // Only the body is searched for other uses of the name.
        crate::cops::testing::assert_correction(
            &super::ArgumentsForwarding::default(),
            "def foo(*args, x: args.size); baz(*args); end",
            "def foo(*, x: args.size); baz(*); end",
        );
    }

    #[test]
    fn compound_and_multiple_index_assignments_forward_arguments() {
        for param in ["*args", "**kwargs"] {
            let message = super::PARTIAL[usize::from(param == "**kwargs")];
            // Ruby 3.4 forbids keyword arguments in index assignment, but
            // keyword forwarding inside a positional hash remains legal.
            let (index, col) = if param == "**kwargs" {
                ("{**kwargs}", 8)
            } else {
                (param, 7)
            };
            for call in [
                format!("obj[{index}] += 1"),
                format!("obj[{index}] ||= 1"),
                format!("obj[{index}] &&= 1"),
                format!("obj[{index}], other = values"),
            ] {
                let source = format!("def foo({param})\n  {call}\nend\n");
                let found = offenses(&source);
                assert_eq!(found.len(), 2, "{source}");
                for (offense, position) in found.iter().zip([(1, 9), (2, col)]) {
                    assert_eq!((offense.line, offense.col), position, "{source}");
                    assert_eq!(offense.message, message, "{source}");
                }
                let used = source.replace("end\n", "  args.inspect; kwargs.inspect\nend\n");
                assert!(offenses(&used).is_empty(), "{used}");
            }
        }
        for source in [
            "def foo(*args); obj[args] += 1; end",
            "def foo(*args); args = []; obj[*args] ||= 1; end",
            "def foo(*args); obj[*args], args = values; end",
            "def foo(**kwargs); obj[{**kwargs}] &&= kwargs.size; end",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn a_name_that_a_pattern_binds_is_not_a_use() {
        for binding in [
            "[7] in [*args]",
            "case [7]; in [*args]; end",
            "items.each { |args| [7] in [*args] }",
            "nil => args",
        ] {
            crate::cops::testing::assert_correction(
                &super::ArgumentsForwarding::default(),
                &format!("def foo(*args)\n  {binding}\n  bar(*args)\nend\n"),
                &format!("def foo(*)\n  {binding}\n  bar(*)\nend\n"),
            );
        }
    }

    #[test]
    fn spaced_parameter_spellings_are_not_in_the_fixed_redundant_name_lists() {
        assert!(
            offenses("def foo(* args, ** kwargs, & block); bar(*args, **kwargs, &block); end")
                .is_empty()
        );
    }

    #[test]
    fn ignores_unforwarded_meaningful_used_or_reassigned_parameters() {
        for source in [
            "def foo(*args, **kwargs, &block); end",
            "def foo(*items, **settings, &callback); bar(*items, **settings, &callback); end",
            "def foo(*args); args; bar(*args); end",
            "def foo(*args); args = []; bar(*args); end",
            "def foo(*args); args += []; bar(*args); end",
            "def foo(*args); args, x = []; bar(*args); end",
            "def foo(**kwargs); kwargs[:x]; bar(**kwargs); end",
            "def foo(&block); block.call; bar(&block); end",
            "def foo(*args); bar(*arguments); end",
            "def foo(...); bar(...); end",
            "def foo(*, **); bar(*, **); end",
            "def foo(*, x, **, &); bar(x, *, **, &); end",
            "def foo(*, k:, **, &); bar(*, **, &); end",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn forwards_all_anonymous_only_when_every_call_can_keep_all_channels() {
        for (signature, call, positions) in [
            ("foo(*, **, &)", "bar(*, **, &)", [(1, 9), (2, 7)]),
            (
                "foo(m, *, **, &)",
                "bar(self, *, **, &).baz",
                [(1, 12), (2, 13)],
            ),
            (
                "self.foo(*args, **opts, &)",
                "obj&.bar(*args, **opts, &)",
                [(1, 14), (2, 12)],
            ),
        ] {
            let source = format!("def {signature}\n  {call}\nend\n");
            let found = offenses(&source);
            assert_eq!(found.len(), 2, "{source}");
            for (o, pos) in found.iter().zip(positions) {
                assert_eq!((o.line, o.col), pos, "{source}");
                assert_eq!(o.message, super::ALL);
            }
        }
        for body in [
            "bar(*, **, &); baz(*)",
            "bar(*, **, &); baz(**)",
            "bar(*, **, &); baz(*, **)",
            "items.each { bar(*, **, &) }",
        ] {
            let source = format!("def foo(*, **, &); {body}; end");
            assert!(offenses(&source).is_empty(), "{source}");
        }
    }

    #[test]
    fn leading_arguments_allow_complete_forwarding_but_trailing_values_and_keywords_do_not() {
        for (signature, call, all, count) in [
            (
                "foo(x, y = 42, *args, **kwargs, &block)",
                "bar(effect(), x, y, *args, **kwargs, &block)",
                true,
                2,
            ),
            (
                "foo(*args, **kwargs, &block)",
                "bar(*args, effect(), **kwargs, &block)",
                false,
                6,
            ),
            (
                "foo(*args, first:, **kwargs, &block)",
                "bar(*args, **kwargs, &block)",
                false,
                6,
            ),
            (
                "foo(*args, first: nil, **kwargs, &block)",
                "bar(*args, first: first, **kwargs, &block)",
                false,
                6,
            ),
            (
                "foo(*args, **kwargs, &block)",
                "bar(*args, extra: effect(), **kwargs, &block)",
                false,
                6,
            ),
            (
                "foo(*args, **kwargs, &block)",
                "bar(*args, **kwargs, extra: effect(), &block)",
                false,
                6,
            ),
            ("foo((x, y), **kwargs)", "bar(x, y, **kwargs)", false, 2),
            ("foo(x = 1, *args, y)", "bar(*args, y, effect())", false, 2),
        ] {
            let source = format!("def {signature}\n  {call}\nend\n");
            let found = offenses(&source);
            assert_eq!(found.len(), count, "{source}");
            assert_eq!(
                found.iter().all(|o| o.message == super::ALL),
                all,
                "{source}"
            );
        }
    }

    #[test]
    fn independent_usage_or_writes_only_exempt_the_affected_parameter() {
        for (usage, absent) in [
            ("args.inspect", 0),
            ("args = []", 0),
            ("kwargs = {}", 1),
            ("block.call", 2),
            ("block = nil", 2),
        ] {
            let source = format!(
                "def foo(*args, **kwargs, &block)\n  {usage}\n  bar(*args, **kwargs, &block)\nend\n"
            );
            let found = offenses(&source);
            assert_eq!(found.len(), 4, "{source}");
            assert!(
                !found.iter().any(|o| o.message == super::PARTIAL[absent]),
                "{source}"
            );
        }
    }

    #[test]
    fn only_the_arguments_decide_on_forwarding_all() {
        for (before, after) in [
            (
                "def foo(*args, x, **kwargs, &block)\n  bar(x, *args, **kwargs, &block)\nend\n",
                "def foo(...)\n  bar(x, ...)\nend\n",
            ),
            (
                "def foo(*args, **kwargs, &block)\n  bar(*args, {**kwargs}, &block)\nend\n",
                "def foo(...)\n  bar(...)\nend\n",
            ),
        ] {
            crate::cops::testing::assert_correction(
                &super::ArgumentsForwarding::default(),
                before,
                after,
            );
        }
    }

    #[test]
    fn separate_calls_and_repeated_call_sites_report_the_signature_once() {
        let found = offenses(
            "def foo(*args, **kwargs, &block)\n  bar(first(*args), second(**kwargs), third(&block))\n  bar(*args)\nend\n",
        );
        assert_eq!(found.len(), 7);
        assert_eq!(found.iter().filter(|o| o.line == 1).count(), 3);
        assert_eq!(
            found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
            [(1, 9), (1, 16), (1, 26), (2, 13), (2, 28), (2, 45), (3, 7)]
        );
    }

    #[test]
    fn inherited_super_and_yield_and_index_setter_operator_calls() {
        for call in [
            "super(*args, **kwargs, &block)",
            "obj&.bar(*args, **kwargs, &block)",
            "obj.(*args, **kwargs, &block)",
        ] {
            let source = format!(
                "class C < Parent\n  def foo(*args, **kwargs, &block)\n    {call}\n    super\n  end\nend\n"
            );
            let found = offenses(&source);
            assert_eq!(found.len(), 2, "{source}");
            assert!(found.iter().all(|o| o.message == super::ALL));
        }
        for (param, call) in [
            ("*args", "yield(*args)"),
            ("**kwargs", "yield(**kwargs)"),
            ("*args", "bar[*args]"),
            ("*args", "bar[*args] = value"),
            ("**kwargs", "bar[key] = { x: 1, **kwargs }"),
            ("**kwargs", "obj&.bar = { x: 1, **kwargs }"),
            ("**kwargs", "obj << { x: 1, **kwargs }"),
            ("*args", "obj.+ *args"),
        ] {
            let source = format!("def foo({param})\n  {call}\nend\n");
            assert_eq!(offenses(&source).len(), 2, "{source}");
        }
    }

    #[test]
    fn blocks_capture_method_parameters_at_ruby_34_including_numbered_and_it_blocks() {
        for body in [
            "do_something { bar(*args, **kwargs, &block) }",
            "do_something { bar(*args, **kwargs, &block); baz(_1) }",
            "do_something { bar(*args, **kwargs, &block); baz(it) }",
            "-> { bar(*args, **kwargs, &block) }",
        ] {
            let source = format!("def foo(*args, **kwargs, &block)\n  {body}\nend\n");
            assert_eq!(offenses(&source).len(), 2, "{source}");
        }
        for body in [
            "bar(*args, **kwargs) { |x| x }",
            "items.each { bar(*args, **kwargs) }",
        ] {
            let source = format!("def foo(*args, **kwargs)\n  {body}\nend\n");
            assert_eq!(offenses(&source).len(), 4, "{source}");
        }
    }

    #[test]
    fn locals_are_compared_by_name_only() {
        for source in [
            "def foo(*args); items.each { args = []; bar(*args) }; end",
            "def foo(*args); def nested; args = []; bar(*args); end; end",
            "def foo(*args); class << Object.new; args = []; bar(*args); end; end",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
        for (before, after) in [
            (
                "def foo(*args); items.each { |*args| bar(*args) }; end",
                "def foo(*); items.each { |*args| bar(*) }; end",
            ),
            (
                "def foo(*args)\n  bar(*args)\n  items.each { |*args| args.inspect }\n  def inner(*args)\n    bar(*args)\n  end\nend\n",
                "def foo(*args)\n  bar(*args)\n  items.each { |*args| args.inspect }\n  def inner(*)\n    bar(*)\n  end\nend\n",
            ),
        ] {
            crate::cops::testing::assert_correction(
                &super::ArgumentsForwarding::default(),
                before,
                after,
            );
        }
    }

    #[test]
    fn ruby_gate_and_safe_fix_policy_use_the_real_matcher() {
        use crate::{
            config::ResolvedConfig,
            cops::{Cop, Registry, policy::RubyVersion, select_active_for_version},
            pipeline::lint_str_with,
        };
        let registry = Registry::new();
        let config = ResolvedConfig::default();
        let only = ["Style/ArgumentsForwarding".to_owned()];
        assert!(super::ArgumentsForwarding::default().default_enabled());
        assert!(super::ArgumentsForwarding::default().safe_fixes());
        for (version, count) in [
            (RubyVersion(2, 6), 0),
            (RubyVersion(2, 7), 2),
            (RubyVersion(3, 4), 2),
        ] {
            let active = select_active_for_version(&registry, &config, &only, &[], version);
            assert_eq!(
                lint_str_with(
                    &active,
                    "def foo(*args, **kwargs, &block); bar(*args, **kwargs, &block); end"
                )
                .len(),
                count
            );
        }
    }

    #[test]
    fn fixed_redundant_name_lists_are_exercised_independently() {
        for parameter in [
            "*args",
            "*arguments",
            "**kwargs",
            "**options",
            "**opts",
            "&blk",
            "&block",
            "&proc",
        ] {
            let source = format!("def self.foo {parameter}\n  bar {parameter}\nend\n");
            let found = offenses(&source);
            assert_eq!(found.len(), 2, "{source}");
            assert_eq!((found[0].line, found[0].col), (1, 14));
            assert_eq!((found[1].line, found[1].col), (2, 7));
            let sigil = if parameter.starts_with("**") {
                "**"
            } else if parameter.starts_with('*') {
                "*"
            } else {
                "&"
            };
            crate::cops::testing::assert_correction(
                &super::ArgumentsForwarding::default(),
                &source,
                &format!("def self.foo({sigil})\n  bar({sigil})\nend\n"),
            );
        }
        assert_eq!(offenses("def foo(*args, **nil); bar(*args); end").len(), 2);
        assert_eq!(
            offenses("def foo(*args, &callback); bar(*args, &callback); end").len(),
            2
        );
    }

    #[test]
    fn complete_forwarding_tracks_multiline_ranges_not_the_literal_block() {
        let source = "def foo(\n  *args,\n  **kwargs,\n  &block\n)\n  bar(\n    *args,\n    **kwargs,\n    &block\n  )\nend\n";
        let found = offenses(source);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].line, found[0].col, found[0].end_line), (2, 3, 4));
        assert_eq!((found[1].line, found[1].col, found[1].end_line), (7, 5, 9));
        let found = offenses(
            "def foo(*args, **kwargs)\n  bar(*args, **kwargs) do\n    effect\n  end\nend\n",
        );
        assert_eq!(found.len(), 4);
        assert!(found.iter().all(|o| o.end_line == o.line));
    }

    #[test]
    fn anonymous_partial_clean_methods_do_not_attempt_an_empty_rewrite() {
        for source in [
            "def foo(&); bar(&); end\n",
            "def foo(*, &); bar(*, &); end\n",
            "def foo(*, **, &); bar(*, **, &); baz(*); end\n",
            "def foo(*, **, &); bar(*, **, &); baz({**}); end\n",
        ] {
            assert!(
                crate::cops::testing::correction_offenses(
                    &super::ArgumentsForwarding::default(),
                    source
                )
                .is_empty()
            );
        }
    }

    #[test]
    fn complete_forwarding_reports_definition_and_each_call() {
        let found = offenses(
            "def foo(*args, **kwargs, &block)\n  bar(*args, **kwargs, &block)\n  baz(*args, **kwargs, &block)\nend\n",
        );
        assert_eq!(found.len(), 3);
        for (offense, position) in found.iter().zip([(1, 9), (2, 7), (3, 7)]) {
            assert_eq!((offense.line, offense.col), position);
            assert_eq!(
                offense.message,
                "Use shorthand syntax `...` for arguments forwarding."
            );
            assert!(offense.correction.is_none());
        }
    }

    #[test]
    fn anonymous_forwarding_can_be_left_out() {
        let found = |cop: super::ArgumentsForwarding, source: &str| -> Vec<String> {
            crate::pipeline::lint_str_with(&[&cop], source)
                .into_iter()
                .map(|o| o.message)
                .collect()
        };
        let anonymous = "def foo(*args)\n  bar(*args)\nend\n";
        assert_eq!(
            found(super::ArgumentsForwarding::default(), anonymous).len(),
            2
        );
        let cop = || super::ArgumentsForwarding {
            no_anonymous: true,
            ..Default::default()
        };
        assert_eq!(found(cop(), anonymous), Vec::<String>::new());
        // `...` is still suggested.
        let all = "def foo(*args, **kwargs, &block)\n  bar(*args, **kwargs, &block)\nend\n";
        assert_eq!(
            found(cop(), all),
            ["Use shorthand syntax `...` for arguments forwarding."; 2]
        );
    }

    #[test]
    fn explicit_block_forwarding_keeps_block_arguments_named() {
        use crate::cops::testing::{assert_correction, correction_offenses};
        let cop = || super::ArgumentsForwarding {
            explicit_block: true,
            ..Default::default()
        };
        let messages = |source: &str| -> Vec<String> {
            correction_offenses(&cop(), source)
                .into_iter()
                .map(|o| o.message)
                .collect()
        };
        // Only the block is forwarded: nothing to report.
        assert_eq!(
            messages("def foo(&block)\n  bar(&block)\nend\n"),
            Vec::<String>::new()
        );
        // The rest is still made anonymous, the block keeps its name.
        assert_eq!(
            messages("def foo(*args, &block)\n  bar(*args, &block)\nend\n"),
            ["Use anonymous positional arguments forwarding (`*`)."; 2]
        );
        assert_correction(
            &cop(),
            "def foo(*args, &block)\n  bar(*args, &block)\nend\n",
            "def foo(*, &block)\n  bar(*, &block)\nend\n",
        );
        assert_correction(
            &cop(),
            "def foo *args, &block\n  bar *args, &block if baz\nend\n",
            "def foo(*, &block)\n  bar(*, &block) if baz\nend\n",
        );
        // Complete forwarding is not about the block alone.
        assert_correction(
            &cop(),
            "def foo(*args, **kwargs, &block)\n  bar(*args, **kwargs, &block)\nend\n",
            "def foo(...)\n  bar(...)\nend\n",
        );
    }

    #[test]
    fn naming_block_forwarding_decides_the_explicit_block() {
        use crate::{config::ResolvedConfig, cops::Registry};
        let explicit = |toml: &str| {
            let registry = Registry::new();
            let config =
                ResolvedConfig::resolve(toml::from_str(toml).unwrap(), None, &registry).unwrap();
            let cop = crate::cops::select_active(
                &registry,
                &config,
                &["Style/ArgumentsForwarding".into()],
                &[],
            );
            crate::pipeline::lint_str_with(&cop, "def foo(&block)\n  bar(&block)\nend\n").is_empty()
        };
        let style = "[cops.\"Naming/BlockForwarding\"]\nenforced_style = \"explicit\"\n";
        assert!(explicit(style));
        // A pending cop counts as enabled (`!!'pending'`), as in RuboCop.
        assert!(explicit(&format!("new_cops = \"disable\"\n{style}")));
        assert!(!explicit(&format!("{style}enabled = false\n")));
        assert!(!explicit(
            "[cops.\"Naming/BlockForwarding\"]\nenforced_style = \"anonymous\"\n"
        ));
        assert!(!explicit(""));
    }
}
