//! `Gemspec/RequireMFA`: `on_block` for every parser `block` node (a call,
//! lambda or `super` with a literal block, not a numbered or `it` block)
//! whose subtree contains a `Gem::Specification.new do |x| ... end` block.
//! The first `metadata = $_` or `metadata['rubygems_mfa_required'] = $_` send
//! below it (parser pre-order, any receiver) gives the metadata value; a
//! `str` value, or else the first `rubygems_mfa_required` pair inside it,
//! gives the MFA value. A value other than `'true'` is reported at the
//! value; no value at all is reported at the block. Offenses at a range
//! already reported are not added again.
use std::collections::HashSet;

use ruby_prism::{CallNode, Node, ParseResult};

use super::help::specification;
use crate::{
    cops::{
        Cop,
        basic_literal::is_basic_literal,
        bundler::declarations::{parser_order_nodes, str_value},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

pub struct RequireMFA;

const MSG: &str = "`metadata['rubygems_mfa_required']` must be set to `'true'`.";
const KEY: &[u8] = b"rubygems_mfa_required";

type Span = (usize, usize);

fn span(node: &Node<'_>) -> Span {
    let location = node.location();
    (location.start_offset(), location.end_offset())
}

/// One node of interest, in parser pre-order.
struct Item<'pr> {
    span: Span,
    /// Enclosing parser blocks (their spans), outermost first.
    blocks: Vec<Span>,
    /// A parser `block` node: whether it is a specification block (its
    /// variable), and where its closing `end`/`}` starts.
    block: Option<(Option<Vec<u8>>, usize)>,
    /// `metadata(node)`'s send: its captured value.
    metadata: Option<Node<'pr>>,
    /// `metadata_assignment(node)`.
    assignment: bool,
}

impl Cop for RequireMFA {
    fn name(&self) -> &'static str {
        "Gemspec/RequireMFA"
    }

    fn safe_fixes(&self) -> bool {
        true
    }

    fn check_parse(&self, result: &ParseResult<'_>, file: &SourceFile, out: &mut Vec<Offense>) {
        let root = result.node();
        let items = parser_order_nodes(&root, |node, ancestors| item(node, ancestors, file));
        let mut reported = HashSet::new();
        for (index, block) in items.iter().enumerate() {
            let Some((_, closing)) = &block.block else {
                continue;
            };
            let inside = |item: &Item<'_>| item.blocks.contains(&block.span);
            // `gem_specification(node)` includes the block itself; only its
            // first yield can add an offense (the rest repeat its range).
            let Some(variable) = items[index..]
                .iter()
                .filter(|item| item.span == block.span || inside(item))
                .find_map(|item| item.block.as_ref()?.0.clone())
            else {
                continue;
            };
            let metadata = items[index + 1..]
                .iter()
                .filter(|item| inside(item))
                .find_map(|item| item.metadata.as_ref());
            let value = metadata.and_then(|metadata| mfa_value(metadata, file));
            let (range, edit) = if let Some(value) = &value {
                if str_value(value, file).as_deref() == Some(b"true") {
                    continue;
                }
                (span(value), Some((span(value), "'true'".to_string())))
            } else {
                (
                    block.span,
                    match metadata {
                        Some(metadata) => metadata.as_hash_node().map(|hash| complete(&hash)),
                        None => {
                            let directive = format!(
                                "{}.metadata['rubygems_mfa_required'] = 'true'",
                                String::from_utf8_lossy(&variable)
                            );
                            let last = items[index + 1..]
                                .iter()
                                .rev()
                                .find(|item| inside(item) && item.assignment);
                            Some(match last {
                                Some(last) => {
                                    ((last.span.1, last.span.1), format!("\n{directive}"))
                                }
                                None => ((*closing, *closing), format!("{directive}\n")),
                            })
                        }
                    },
                )
            };
            if !reported.insert(range) {
                continue;
            }
            let (line, col) = file.reference_line_col(range.0);
            let correction = edit.map(|((start, end), replacement)| Correction {
                range: start..end,
                replacement,
            });
            out.push(Offense {
                cop: self.name(),
                severity: self.severity(),
                line,
                col,
                end_line: file.line_of(range.1.saturating_sub(1).max(range.0)),
                message: MSG.into(),
                correction,
            });
        }
    }
}

fn item<'pr>(node: &Node<'pr>, ancestors: &[Node<'pr>], file: &SourceFile) -> Option<Item<'pr>> {
    let block = parser_block(node);
    let (metadata, assignment) = node
        .as_call_node()
        .map_or((None, false), |call| metadata(&call, file));
    if block.is_none() && metadata.is_none() && !assignment {
        return None;
    }
    let blocks = ancestors
        .iter()
        .filter(|ancestor| parser_block(ancestor).is_some())
        .map(span)
        .collect();
    Some(Item {
        span: span(node),
        blocks,
        block,
        metadata,
        assignment,
    })
}

/// A parser `block` node (not `numblock`/`itblock`): whether it is a
/// specification block, with its variable, and where its closing starts.
fn parser_block(node: &Node<'_>) -> Option<(Option<Vec<u8>>, usize)> {
    let ordinary = |parameters: Option<Node<'_>>| {
        parameters.is_none_or(|p| {
            p.as_numbered_parameters_node().is_none() && p.as_it_parameters_node().is_none()
        })
    };
    let block = match node {
        Node::CallNode { .. } => {
            let call = node.as_call_node().unwrap();
            let block = call.block()?.as_block_node()?;
            if !ordinary(block.parameters()) {
                return None;
            }
            return Some((specification(&call), block.closing_loc().start_offset()));
        }
        Node::LambdaNode { .. } => {
            let lambda = node.as_lambda_node().unwrap();
            return ordinary(lambda.parameters())
                .then(|| (None, lambda.closing_loc().start_offset()));
        }
        Node::SuperNode { .. } => node.as_super_node().unwrap().block(),
        Node::ForwardingSuperNode { .. } => node
            .as_forwarding_super_node()
            .unwrap()
            .block()
            .map(|b| b.as_node()),
        _ => return None,
    };
    let block = block?.as_block_node()?;
    ordinary(block.parameters()).then(|| (None, block.closing_loc().start_offset()))
}

/// The pinned send's children after the method name: its arguments and a
/// block pass (a literal block is a separate `block` node).
fn send_arguments<'pr>(call: &CallNode<'pr>) -> Option<Vec<Node<'pr>>> {
    if call.block().is_some_and(|b| b.as_block_node().is_some()) {
        return None;
    }
    let mut arguments: Vec<_> = call
        .arguments()
        .iter()
        .flat_map(|a| a.arguments().iter())
        .collect();
    arguments.extend(call.block());
    Some(arguments)
}

/// `(str "rubygems_mfa_required")` or `(sym :rubygems_mfa_required)`.
fn mfa_key(node: &Node<'_>, file: &SourceFile) -> bool {
    str_value(node, file).as_deref() == Some(KEY)
        || node
            .as_symbol_node()
            .is_some_and(|s| is_basic_literal(node, file) && s.unescaped() == KEY)
}

/// `{str sym}`.
fn literal_key(node: &Node<'_>, file: &SourceFile) -> bool {
    str_value(node, file).is_some()
        || (node.as_symbol_node().is_some() && is_basic_literal(node, file))
}

/// The `metadata` capture and whether `metadata_assignment` matches:
/// `(send _ :metadata= $_)`, or
/// `(send (send _ :metadata) :[]= {(str KEY) (sym KEY)} $_)` (and, for the
/// assignment search, any `{str sym}` key).
fn metadata<'pr>(call: &CallNode<'pr>, file: &SourceFile) -> (Option<Node<'pr>>, bool) {
    if call.is_safe_navigation() {
        return (None, false);
    }
    let Some(mut arguments) = send_arguments(call) else {
        return (None, false);
    };
    match call.name().as_slice() {
        b"metadata=" if arguments.len() == 1 => (arguments.pop(), true),
        b"[]=" if arguments.len() == 2 => {
            let receiver = call.receiver().and_then(|r| r.as_call_node());
            if !receiver.is_some_and(|r| {
                !r.is_safe_navigation()
                    && r.name().as_slice() == b"metadata"
                    && send_arguments(&r).is_some_and(|a| a.is_empty())
            }) {
                return (None, false);
            }
            let assignment = literal_key(&arguments[0], file);
            let value = arguments.pop().unwrap();
            (mfa_key(&arguments[0], file).then_some(value), assignment)
        }
        _ => (None, false),
    }
}

/// `mfa_value`: a `str` metadata value itself, or else the value of the
/// first `(pair {(str KEY) (sym KEY)} $_)` inside it.
fn mfa_value<'pr>(metadata: &Node<'pr>, file: &SourceFile) -> Option<Node<'pr>> {
    if str_value(metadata, file).is_some() {
        return Some(match metadata {
            Node::StringNode { .. } => metadata.as_string_node().unwrap().as_node(),
            _ => metadata.as_interpolated_string_node()?.as_node(),
        });
    }
    parser_order_nodes(metadata, |node, _| {
        let pair = node.as_assoc_node()?;
        mfa_key(&pair.key(), file).then(|| pair.value())
    })
    .into_iter()
    .next()
}

/// `correct_metadata`: the pair after the last one, or before the brace.
fn complete(hash: &ruby_prism::HashNode<'_>) -> (Span, String) {
    let pair = "'rubygems_mfa_required' => 'true'";
    let last = (hash
        .elements()
        .iter()
        .filter(|e| e.as_assoc_node().is_some()))
    .last();
    match last {
        Some(last) => ((span(&last).1, span(&last).1), format!(",\n{pair}")),
        None => {
            let end = hash.closing_loc().start_offset();
            ((end, end), pair.into())
        }
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's gemspec/require_mfa_spec.rb (MIT, Copyright (c)
    //! 2012-26 Bozhidar Batsov), plus lookalikes and the corrections.
    //! Spec corrections are replayed inside the closed inactive envelope.
    use super::*;
    use crate::pipeline::lint_path_with_corrections;

    fn offenses(path: &str, source: &str) -> Vec<Offense> {
        lint_path_with_corrections(&[&RequireMFA], path, source)
    }

    /// Sorted (line, col) findings; every message is the pinned one.
    fn found(source: &str) -> Vec<(u32, u32)> {
        let mut found: Vec<_> = offenses("my.gemspec", source)
            .into_iter()
            .map(|o| {
                assert_eq!(o.message, MSG);
                (o.line, o.col)
            })
            .collect();
        found.sort();
        found
    }

    fn fixed(source: &str) -> Option<String> {
        let found = offenses("my.gemspec", source);
        found.iter().any(|o| o.correction.is_some()).then(|| {
            let applied = crate::corrections::apply(source.as_bytes(), &found).unwrap();
            String::from_utf8(applied.bytes).unwrap()
        })
    }

    /// `if false` around every line, two spaces deeper.
    fn envelope(source: &str) -> String {
        let body: String = source
            .lines()
            .map(|l| {
                if l.is_empty() {
                    "\n".to_owned()
                } else {
                    format!("  {l}\n")
                }
            })
            .collect();
        format!("if false\n{body}end\n")
    }

    #[test]
    fn when_the_gemspec_is_blank() {
        assert!(found("").is_empty());
    }

    #[test]
    fn non_hash_metadata_is_reported_but_not_corrected() {
        let source = "Gem::Specification.new do |spec|\n  spec.metadata = Metadata.new\nend\n";
        assert_eq!(found(source), [(1, 1)]);
        assert_eq!(fixed(&envelope(source)), None);
    }

    #[test]
    fn other_metadata_keys_with_the_key_included() {
        for source in [
            "Gem::Specification.new do |spec|\n  spec.metadata = {\n    'foo' => 'bar',\n    'rubygems_mfa_required' => 'true',\n    'baz' => 'quux'\n  }\nend\n",
            "Gem::Specification.new do |spec|\n  spec.metadata = {\n    foo: 'bar',\n    rubygems_mfa_required: 'true',\n    baz: 'quux'\n  }\nend\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn key_assignment_with_the_key_included() {
        for source in [
            "Gem::Specification.new do |spec|\n  spec.metadata['foo'] = 'bar'\n  spec.metadata['rubygems_mfa_required'] = 'true'\nend\n",
            "Gem::Specification.new do |spec|\n  spec.metadata[:foo] = 'bar'\n  spec.metadata[:rubygems_mfa_required] = 'true'\nend\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn with_rubygems_mfa_required_true() {
        for source in [
            "Gem::Specification.new do |spec|\n  spec.metadata = {\n    'rubygems_mfa_required' => 'true'\n  }\nend\n",
            "Gem::Specification.new do |spec|\n  spec.metadata = {\n    rubygems_mfa_required: 'true'\n  }\nend\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
    }

    const SPEC: &str = "Gem::Specification.new do |spec|\n";

    #[test]
    fn metadata_shapes_follow_the_pinned_patterns() {
        // Any receiver, receiverless `metadata`, `:sym`, `"str"`, quoted
        // pair keys and nested pairs all count.
        for body in [
            "  foo.metadata['rubygems_mfa_required'] = 'true'\n",
            "  metadata['rubygems_mfa_required'] = 'true'\n",
            "  self.metadata = { 'rubygems_mfa_required' => 'true' }\n",
            "  spec.metadata[:\"rubygems_mfa_required\"] = 'true'\n",
            "  spec.metadata[%s(rubygems_mfa_required)] = 'true'\n",
            "  spec.metadata[\"rubygems_mfa_required\"] = \"true\"\n",
            "  spec.metadata = { 'rubygems_mfa_required': 'true' }\n",
            "  spec.metadata = { 'x' => { rubygems_mfa_required: 'true' } }\n",
            "  spec.metadata = 'true'\n",
            "  spec.metadata = Foo.new(rubygems_mfa_required: 'true')\n",
            "  spec.metadata.[]=('rubygems_mfa_required', 'true')\n",
            "  if x\n    spec.metadata['rubygems_mfa_required'] = 'true'\n  end\n",
        ] {
            assert!(found(&format!("{SPEC}{body}end\n")).is_empty(), "{body}");
        }
        // A non-'true' str value is reported at the value.
        for (body, at) in [
            ("  spec.metadata = 'false'\n", (2, 19)),
            (
                "  spec.metadata['rubygems_mfa_required'] = \"yes\"\n",
                (2, 44),
            ),
            ("  spec.metadata[:rubygems_mfa_required] = ''\n", (2, 43)),
            (
                "  spec.metadata = { 'x' => { rubygems_mfa_required: 'false' } }\n",
                (2, 53),
            ),
            (
                "  spec.metadata = { rubygems_mfa_required: true }\n",
                (2, 44),
            ),
            ("  spec.metadata = { rubygems_mfa_required: }\n", (2, 21)),
            (
                "  spec.metadata = { 'rubygems_mfa_required' => <<~E }\n    true\n  E\n",
                (2, 48),
            ),
        ] {
            assert_eq!(found(&format!("{SPEC}{body}end\n")), [at], "{body}");
        }
        // Not the pinned shapes: reported at the block.
        for body in [
            "",
            "  spec&.metadata = { 'rubygems_mfa_required' => 'true' }\n",
            "  spec&.metadata['rubygems_mfa_required'] = 'true'\n",
            "  spec.metadata(1)['rubygems_mfa_required'] = 'true'\n",
            "  spec.metadata['rubygems_mfa_required', 1] = 'true'\n",
            "  spec.metadata[\"rubygems_#{x}\"] = 'true'\n",
            "  spec.metadata['rubygems_mfa_required'] ||= 'true'\n",
            "  spec.metadata['rubygems_mfa_required'], x = 'true', 1\n",
            "  spec.metadata.store('rubygems_mfa_required', 'true')\n",
            "  spec.meta_data['rubygems_mfa_required'] = 'true'\n",
            "  spec.metadata['rubygems_mfa_required'] = true\n",
            "  spec.metadata = { 'x' => 'y' }\n  spec.metadata['rubygems_mfa_required'] = 'true'\n",
            "  spec.metadata = { \"rubygems_mfa_required\" \"\" => 'true' }\n",
        ] {
            assert_eq!(found(&format!("{SPEC}{body}end\n")), [(1, 1)], "{body}");
        }
    }

    #[test]
    fn every_parser_block_containing_a_specification_is_checked() {
        // Not `(args (arg $_))`, or not a `block` node: nothing.
        for source in [
            "Gem::Specification.new do\nend\n",
            "Gem::Specification.new do |a, b|\nend\n",
            "Gem::Specification.new { _1 }\n",
            "Gem::Specification.new { it }\n",
            "Gem::Specification.new(1) do |s|\nend\n",
            "Gem::Specification&.new do |s|\nend\n",
            "Foo::Gem::Specification.new do |s|\nend\n",
            "Gem::Specification.new(&b)\n",
            "foo do\nend\n",
        ] {
            assert!(found(source).is_empty(), "{source}");
        }
        assert_eq!(found("::Gem::Specification.new do |s|\nend\n"), [(1, 1)]);
        // An enclosing call, lambda or super block is reported too.
        for (source, at) in [
            (
                "foo do\n  Gem::Specification.new do |spec|\n  end\nend\n",
                [(1, 1), (2, 3)],
            ),
            (
                "-> do\n  Gem::Specification.new do |spec|\n  end\nend\n",
                [(1, 1), (2, 3)],
            ),
            (
                "def f\n  super do\n    Gem::Specification.new { |s| }\n  end\nend\n",
                [(2, 3), (3, 5)],
            ),
            (
                "x = Gem::Specification.new do |s|\nend.tap { |y| }\n",
                [(1, 5), (1, 5)],
            ),
        ] {
            assert_eq!(found(source), at, "{source}");
        }
        // Numbered and `it` blocks are not `block` nodes.
        assert_eq!(
            found(
                "foo { _1\n  Gem::Specification.new { |spec| }\n}\nbar { it; Gem::Specification.new { |s| } }\n"
            ),
            [(2, 3), (4, 11)]
        );
        // Each block searches its whole subtree, first match in pre-order.
        let source = "Gem::Specification.new do |a|\n  Gem::Specification.new do |b|\n    b.metadata['rubygems_mfa_required'] = 'true'\n  end\nend\n";
        assert!(found(source).is_empty());
        let source = "foo do\n  Gem::Specification.new do |b|\n    b.metadata['rubygems_mfa_required'] = 'false'\n  end\nend\n";
        assert_eq!(found(source), [(3, 43)]);
        let source = "unless x\n  y.metadata['rubygems_mfa_required'] = 'no'\nelse\n  y.metadata['rubygems_mfa_required'] = 'true'\nend\n";
        let source = format!("foo do\n{source}  Gem::Specification.new {{ |s| }}\nend\n");
        // parser's `unless` keeps its else branch first: the enclosing block
        // finds 'true'; the specification block has no metadata of its own.
        assert_eq!(found(&source), [(7, 3)], "{source}");
    }

    #[test]
    fn multi_line_block_findings_span_the_block() {
        let found = offenses(
            "my.gemspec",
            "Gem::Specification.new do |spec|\n  spec.name = 'x'\nend\n",
        );
        assert_eq!((found[0].line, found[0].end_line), (1, 3));
    }

    #[test]
    fn only_supplied_gemspecs() {
        let source = "Gem::Specification.new do |spec|\nend\n";
        for path in ["Gemfile", "x.rb", "gemspec", "gems.rb"] {
            assert!(offenses(path, source).is_empty(), "{path}");
        }
        assert_eq!(offenses("nested/.x.gemspec", source).len(), 1);
        let bom = format!("\u{feff}{}", source.replace('\n', "\r\n"));
        let found = offenses("x.gemspec", &bom);
        assert_eq!((found[0].line, found[0].col), (1, 2));
    }

    /// Wrapped in the envelope, the single finding keeps its bytes.
    #[test]
    fn inserts_after_the_last_pair_or_assignment() {
        for (before, after) in [
            (
                "Gem::Specification.new do |spec|\n  spec.metadata = { 'rubygems_mfa_required' => foo(1, # c\n    2) }\nend\n",
                "Gem::Specification.new do |spec|\n  spec.metadata = { 'rubygems_mfa_required' => 'true' }\nend\n",
            ),
            (
                "Gem::Specification.new do |spec|\n  spec.metadata['foo'] = 'bar' # c\nend\n",
                "Gem::Specification.new do |spec|\n  spec.metadata['foo'] = 'bar'\nspec.metadata['rubygems_mfa_required'] = 'true' # c\nend\n",
            ),
            (
                "Gem::Specification.new do |spec|\n  spec.metadata = {\n    'foo' => 'bar' # c\n  }\nend\n",
                "Gem::Specification.new do |spec|\n  spec.metadata = {\n    'foo' => 'bar',\n'rubygems_mfa_required' => 'true' # c\n  }\nend\n",
            ),
            (
                "Gem::Specification.new do |spec|\n  spec.metadata['foo'] = 'bar' if x\nend\n",
                "Gem::Specification.new do |spec|\n  spec.metadata['foo'] = 'bar'\nspec.metadata['rubygems_mfa_required'] = 'true' if x\nend\n",
            ),
            (
                "Gem::Specification.new do |spec| foo end\n",
                "Gem::Specification.new do |spec| foo spec.metadata['rubygems_mfa_required'] = 'true'\nend\n",
            ),
        ] {
            assert_eq!(fixed(before).unwrap(), after, "{before}");
        }
    }

    #[test]
    fn envelope_edits_in_other_safe_shapes() {
        // One-line blocks, an empty body, trailing comma, `;` statements.
        for (source, want) in [
            (
                "Gem::Specification.new { |spec| }\n",
                "Gem::Specification.new { |spec| spec.metadata['rubygems_mfa_required'] = 'true'\n}\n",
            ),
            (
                "Gem::Specification.new do |s|\n  s.metadata[:a] = 1; s.name = 'x'\nend\n",
                "Gem::Specification.new do |s|\n  s.metadata[:a] = 1\ns.metadata['rubygems_mfa_required'] = 'true'; s.name = 'x'\nend\n",
            ),
            (
                "Gem::Specification.new do |s|\n  s.metadata = { 'a' => 'b', }\nend\n",
                "Gem::Specification.new do |s|\n  s.metadata = { 'a' => 'b',\n'rubygems_mfa_required' => 'true', }\nend\n",
            ),
            (
                "Gem::Specification.new do |s|\n  s.metadata = { 'rubygems_mfa_required' => :no }\nend\n",
                "Gem::Specification.new do |s|\n  s.metadata = { 'rubygems_mfa_required' => 'true' }\nend\n",
            ),
            (
                "Gem::Specification.new do |s|\n  s.metadata = 'false'\nend\n",
                "Gem::Specification.new do |s|\n  s.metadata = 'true'\nend\n",
            ),
        ] {
            let source = format!("if false\n{source}end\n");
            let want = format!("if false\n{want}end\n");
            assert_eq!(fixed(&source).as_deref(), Some(want.as_str()), "{source}");
            assert_eq!(crate::parser::parse(want.as_bytes()).errors().count(), 0);
        }
    }

    #[test]
    fn edits_are_composed_in_the_correctors_order() {
        // An enclosing block and the specification block insert the same
        // pair at the same point: only one is applied.
        let source = "if false\nfoo do\n  Gem::Specification.new do |spec|\n    spec.metadata = {\n      'a' => 'b'\n    }\n  end\nend\nend\n";
        assert_eq!(offenses("my.gemspec", source).len(), 2);
        assert_eq!(
            fixed(source).unwrap(),
            source.replace(
                "'a' => 'b'\n",
                "'a' => 'b',\n'rubygems_mfa_required' => 'true'\n"
            )
        );
        // Two specification blocks each get their own directive.
        let source = "if false\nGem::Specification.new do |a|\nend\nGem::Specification.new do |b|\n  b.metadata['x'] = 'y'\nend\nend\n";
        assert_eq!(
            fixed(source).unwrap(),
            "if false\nGem::Specification.new do |a|\na.metadata['rubygems_mfa_required'] = 'true'\nend\nGem::Specification.new do |b|\n  b.metadata['x'] = 'y'\nb.metadata['rubygems_mfa_required'] = 'true'\nend\nend\n"
        );
    }
}
