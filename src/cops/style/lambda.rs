//! `Style/Lambda`: `->` or `lambda`, by `enforced_style`:
//! `line_count_dependent` (the default: `->` on one line, `lambda` over
//! several), `lambda` or `literal` (`->`) for all lambdas.
use crate::{
    cops::{
        Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    corrections::Edit,
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Style {
    #[default]
    LineCountDependent,
    Lambda,
    Literal,
}
#[derive(Default)]
pub struct Lambda {
    style: Style,
}
impl Cop for Lambda {
    fn name(&self) -> &'static str {
        "Style/Lambda"
    }
    fn settings(&self) -> &'static [Setting] {
        const STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["line_count_dependent", "lambda", "literal"]),
        };
        &[STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        let style = match values.choice("enforced_style") {
            Some("lambda") => Style::Lambda,
            Some("literal") => Style::Literal,
            Some(_) => Style::LineCountDependent,
            None => self.style,
        };
        Some(Box::new(Lambda { style }))
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let (selector, opening, closing, literal) = if let Some(lambda) = node.as_lambda_node() {
            if in_pattern(node, cx)
                || (command_argument(node, cx) && implicit_rescue(lambda.body()))
            {
                return;
            }
            (
                lambda.operator_loc(),
                lambda.opening_loc(),
                lambda.closing_loc(),
                true,
            )
        } else if let Some(call) = node.as_call_node() {
            if !lambda_call(node) {
                return;
            }
            let block = call.block().and_then(|b| b.as_block_node()).unwrap();
            (
                call.message_loc().unwrap(),
                block.opening_loc(),
                block.closing_loc(),
                false,
            )
        } else {
            return;
        };
        // `BlockNode#multiline?` compares the lines of the delimiters.
        let multiline =
            file.line_of(opening.start_offset()) != file.line_of(closing.start_offset());
        // `OFFENDING_SELECTORS`: the literal is reported in the `lambda`
        // style and over several lines; the method in the `literal` style
        // and on one line.
        let offending = match self.style {
            Style::LineCountDependent => multiline == literal,
            Style::Lambda => literal,
            Style::Literal => !literal,
        };
        if !offending {
            return;
        }
        let modifier = match self.style {
            Style::LineCountDependent if multiline => "multiline",
            Style::LineCountDependent => "single line",
            _ => "all",
        };
        let (line, col) = file.line_col(selector.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            line,
            col,
            end_line: line,
            message: if literal {
                format!("Use the `lambda` method for {modifier} lambdas.")
            } else {
                format!("Use the `-> {{ ... }}` lambda literal syntax for {modifier} lambdas.")
            },
            correction: cx
                .corrections_requested()
                .then(|| {
                    let edits = if literal {
                        literal_to_method(node, cx, file)
                    } else {
                        method_to_literal(node)
                    };
                    Correction::from_edits(file, edits?)
                })
                .flatten(),
        });
    }
}

/// RuboCop's `autocorrect_method_to_literal`.
fn method_to_literal(node: &Node<'_>) -> Option<Vec<Edit>> {
    let call = node.as_call_node()?;
    let block = call.block()?.as_block_node()?;
    let selector = call.message_loc()?;
    let mut edits = vec![edit(
        selector.start_offset()..selector.end_offset(),
        "->".into(),
    )];
    let parameters = block
        .parameters()
        .and_then(|p| p.as_block_parameters_node());
    if let Some(parameters) = parameters
        && let Some(arguments) = parameter_string(&parameters, false)?
    {
        edits.push(Edit::After(
            selector.start_offset()..selector.end_offset(),
            format!("({arguments})"),
        ));
        edits.push(edit(
            block.opening_loc().end_offset()..parameters.closing_loc()?.end_offset(),
            String::new(),
        ));
    }
    Some(edits)
}

fn edit(range: std::ops::Range<usize>, text: String) -> Edit {
    Edit::Replace(range, text)
}

fn lambda_call(node: &Node<'_>) -> bool {
    node.as_call_node().is_some_and(|call| {
        call.name().as_slice() == b"lambda"
            && call.receiver().is_none()
            && call.arguments().is_none()
            && call.opening_loc().is_none()
            && call.block().is_some_and(|b| b.as_block_node().is_some())
    })
}

/// RuboCop's `arg_to_unparenthesized_call?`: the lambda is an argument, or
/// the value of a pair in one, of a call without parentheses. An index call
/// has none.
fn command_argument(node: &Node<'_>, cx: &NodeContext<'_, '_>) -> bool {
    let mut parents = cx.ancestors().peekable();
    let mut child = node;
    if parents.peek().is_some_and(|p| p.as_assoc_node().is_some()) {
        parents.next();
        child = match parents.next() {
            Some(hash) => hash,
            None => return false,
        };
    }
    if parents
        .next()
        .is_none_or(|p| p.as_arguments_node().is_none())
    {
        return false;
    }
    let Some(parent) = parents.next() else {
        return false;
    };
    crate::cops::ast::is_send_parent(parent, child)
        && parent
            .as_call_node()
            .and_then(|call| call.opening_loc())
            .is_none_or(|opening| opening.as_slice() != b"(")
}
fn implicit_rescue(body: Option<Node<'_>>) -> bool {
    body.and_then(|b| b.as_begin_node()).is_some_and(|b| {
        b.begin_keyword_loc().is_none()
            && (b.rescue_clause().is_some() || b.ensure_clause().is_some())
    })
}
pub(super) fn in_pattern(node: &Node<'_>, cx: &NodeContext<'_, '_>) -> bool {
    let mut child = node;
    for parent in cx.ancestors() {
        if matches!(
            parent,
            Node::PinnedExpressionNode { .. } | Node::BlockNode { .. } | Node::LambdaNode { .. }
        ) {
            return false;
        }
        let predicate = parent
            .as_if_node()
            .map(|n| n.predicate())
            .or_else(|| parent.as_unless_node().map(|n| n.predicate()));
        if predicate.is_some_and(|p| p.location().start_offset() == child.location().start_offset())
        {
            return false;
        }
        let pattern = parent
            .as_in_node()
            .map(|n| n.pattern())
            .or_else(|| parent.as_match_predicate_node().map(|n| n.pattern()))
            .or_else(|| parent.as_match_required_node().map(|n| n.pattern()));
        if let Some(pattern) = pattern {
            return pattern.location().start_offset() == child.location().start_offset();
        }
        child = parent;
    }
    false
}

/// RuboCop's `LambdaLiteralToMethodCorrector`.
fn literal_to_method(
    node: &Node<'_>,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
) -> Option<Vec<Edit>> {
    let lambda = node.as_lambda_node()?;
    let selector = lambda.operator_loc();
    let (opening, closing) = (lambda.opening_loc(), lambda.closing_loc());
    let selector_end = selector.end_offset();
    let (block_start, block_end) = (opening.start_offset(), opening.end_offset());
    let mut edits = vec![edit(selector.start_offset()..selector_end, "lambda".into())];
    let mut arguments = None;
    // Whether the parameters, if any, touch both `->` and the block.
    let mut tight = block_start == selector_end;
    if let Some(parameters) = lambda
        .parameters()
        .and_then(|p| p.as_block_parameters_node())
    {
        arguments = parameter_string(&parameters, true)?;
        let location = parameters.location();
        let (start, end) = (location.start_offset(), location.end_offset());
        if parameters.opening_loc().is_none() {
            edits.push(edit(selector_end..start, String::new()));
            if block_start - end > 1 {
                edits.push(edit(end..block_start, " ".into()));
            }
        } else {
            tight |= start == selector_end && end == block_start;
        }
        edits.push(edit(start..end, String::new()));
    } else if lambda.parameters().is_some() {
        // A numbered parameter or `it`, which has no parameter list.
        tight = false;
    }
    if tight {
        edits.push(Edit::Before(block_start..block_end, " ".into()));
    }
    let mut after = String::new();
    if opening.as_slice() == b"do" && command_argument(node, cx) {
        edits.push(edit(block_start..block_end, "{".into()));
        edits.push(edit(
            closing.start_offset()..closing.end_offset(),
            "}".into(),
        ));
        if !file.bytes[block_end].is_ascii_whitespace() && file.bytes[block_end] != b'\x0b' {
            after.push(' ');
        }
    }
    if let Some(arguments) = arguments {
        after.push_str(&format!(" |{arguments}|"));
    }
    if !after.is_empty() {
        edits.push(Edit::After(block_start..block_end, after));
    }
    Some(edits)
}

/// The parameters joined by commas, and block-local variables after `;`;
/// `Some(None)` without any, and `None` when they are not UTF-8.
/// `to_method` puts parentheses around a default value that `|` would cut.
#[allow(clippy::option_option)]
fn parameter_string(
    block: &ruby_prism::BlockParametersNode<'_>,
    to_method: bool,
) -> Option<Option<String>> {
    let mut nodes = Vec::new();
    if let Some(p) = block.parameters() {
        nodes.extend(p.requireds().iter());
        nodes.extend(p.optionals().iter());
        nodes.extend(p.rest().filter(|n| n.as_implicit_rest_node().is_none()));
        nodes.extend(p.posts().iter());
        nodes.extend(p.keywords().iter());
        nodes.extend(p.keyword_rest());
        nodes.extend(p.block().map(|b| b.as_node()));
    }
    // Prism stores parameter categories in Ruby's grammatical source order.
    let mut strings = Vec::new();
    for n in &nodes {
        let loc = n.location();
        let text = std::str::from_utf8(loc.as_slice()).ok()?;
        let default = n
            .as_optional_parameter_node()
            .map(|p| p.value())
            .or_else(|| n.as_optional_keyword_parameter_node().map(|p| p.value()));
        strings.push(match default {
            Some(value) if to_method && needs_default_parens(&value) => {
                let start = value.location().start_offset() - loc.start_offset();
                format!("{}({})", &text[..start], &text[start..])
            }
            _ => text.into(),
        });
    }
    let mut result = strings.join(", ");
    let locals = block
        .locals()
        .iter()
        .map(|n| std::str::from_utf8(n.location().as_slice()).ok())
        .collect::<Option<Vec<_>>>()?;
    if !locals.is_empty() {
        result.push_str("; ");
        result.push_str(&locals.join(", "));
    }
    Some((!result.is_empty()).then_some(result))
}
fn needs_default_parens(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::RangeNode { .. }
            | Node::IfNode { .. }
            | Node::UnlessNode { .. }
            | Node::AndNode { .. }
            | Node::OrNode { .. }
    ) || node.as_call_node().is_some_and(|c| {
        c.name().as_slice() != b"[]" && crate::cops::ast::is_operator_method(c.name().as_slice())
    })
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's `spec/rubocop/cop/style/lambda_spec.rb`
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    fn offenses(source: &str) -> Vec<Offense> {
        crate::pipeline::lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Style/Lambda")
            .collect()
    }
    #[test]
    fn only_the_lines_of_the_block_count() {
        assert!(offenses("f = ->(a,\n       b) { a }\n").is_empty());
        assert_eq!(offenses("f = ->(a) {\n  a\n}\n").len(), 1);
    }
    #[test]
    fn exact_fixed_policy_positions_and_messages() {
        for source in [
            "f = lambda { |x| x }",
            "f = lambda { x }",
            "f = lambda { _1 }",
            "f = lambda { it }",
        ] {
            let found = offenses(source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col, found[0].end_line), (1, 5, 1));
            assert_eq!(
                found[0].message,
                "Use the `-> { ... }` lambda literal syntax for single line lambdas."
            );
        }
        for source in [
            "f = ->(x) do\n x\nend",
            "f = -> {\n _1\n}",
            "f = -> {\n it\n}",
        ] {
            let found = offenses(source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col, found[0].end_line), (1, 5, 1));
            assert_eq!(
                found[0].message,
                "Use the `lambda` method for multiline lambdas."
            );
        }
    }
    #[test]
    fn no_offense_lookalikes_and_pinned_rescue_exemptions() {
        for source in [
            "l = lambda do |x|\n x\nend",
            "l = lambda do\n _1\nend",
            "l = lambda do\n it\nend",
            "lambda = ->(x) { x }; lambda.(1)",
            "-> { _1 }",
            "-> { it }",
            "l = lambda.test",
            "self.lambda { 1 }",
            "Kernel.lambda { 1 }",
            "lambda() { 1 }",
            "proc { 1 }",
            "Proc.new { 1 }",
            "foo&.bar do |_|\n baz\nend",
            "do_something :foo, ->(x) do\n x.bar\nrescue\n nil\nend",
            "do_something :foo, ->(x) do\n x.bar\nensure\n x.baz\nend",
            "case value\nin -> {\n _1.positive?\n}\nend",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
    #[test]
    fn multiline_pattern_guards_and_pins_are_expressions_not_patterns() {
        for source in [
            "case value\nin x if -> {\n 1\n}.call\nend",
            "case value\nin x unless -> {\n 1\n}.call\nend",
            "case value\nin ^(-> {\n _1\n})\nend",
        ] {
            assert_eq!(offenses(source).len(), 1, "{source}");
        }
        for source in [
            "value in -> {\n _1\n}",
            "case v\nin [String, Hash | -> {\n _1\n}]\nend",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
    #[test]
    fn all_23_pinned_correction_pairs() {
        let pairs: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/lambda_corrections.json"
        ))
        .unwrap();
        assert_eq!(pairs.as_array().unwrap().len(), 23);
        for pair in pairs.as_array().unwrap() {
            crate::cops::testing::assert_correction(
                &Lambda::default(),
                pair["before"].as_str().unwrap(),
                pair["after"].as_str().unwrap(),
            );
        }
    }
    #[test]
    fn corrects_wherever_it_reports() {
        for (before, after) in [
            (
                "def lambda(&b); proc(&b); end\nf = lambda { |x| x }\n",
                "def lambda(&b); proc(&b); end\nf = ->(x) { x }\n",
            ),
            (
                "class C < BasicObject; def f; -> do\n 1\nend; end; end",
                "class C < BasicObject; def f; lambda do\n 1\nend; end; end",
            ),
            ("f = -> { lambda { _1 } }", "f = -> { -> { _1 } }"),
            (
                "case value\nin x if -> {\n 1\n}.call\nend",
                "case value\nin x if lambda {\n 1\n}.call\nend",
            ),
        ] {
            crate::cops::testing::assert_correction(&Lambda::default(), before, after);
        }
    }
    #[test]
    fn parameter_defaults_destructuring_shadow_locals_and_explicit_empty_scope() {
        for (before, after) in [
            (
                "f = lambda { |x; y| y = x; y }",
                "f = ->(x; y) { y = x; y }",
            ),
            (
                "f = ->(x; y) do\n y = x; y\nend",
                "f = lambda do |x; y|\n y = x; y\nend",
            ),
            (
                "f = lambda { |(a,b), *xs, flag: true, **kw, &blk| [a,b,xs,flag,kw,blk] }",
                "f = ->((a,b), *xs, flag: true, **kw, &blk) { [a,b,xs,flag,kw,blk] }",
            ),
            (
                "f = ->(x = y + z) do\n x\nend",
                "f = lambda do |x = (y + z)|\n x\nend",
            ),
            (
                "f = ->(x = ..y, key: y..) do\n x\nend",
                "f = lambda do |x = (..y), key: (y..)|\n x\nend",
            ),
            (
                "f = ->(x = y ? z : w) do\n x\nend",
                "f = lambda do |x = (y ? z : w)|\n x\nend",
            ),
            (
                "f = ->(x = !y) do\n x\nend",
                "f = lambda do |x = (!y)|\n x\nend",
            ),
            (
                "f = ->(x = unless y then z else w end) do\n x\nend",
                "f = lambda do |x = (unless y then z else w end)|\n x\nend",
            ),
            (
                "f = ->(x = y[1], key: (..y)) do\n x\nend",
                "f = lambda do |x = y[1], key: (..y)|\n x\nend",
            ),
        ] {
            crate::cops::testing::assert_correction(&Lambda::default(), before, after);
        }
    }
    #[test]
    fn literal_values_header_lines_comments_and_heredoc_defaults_never_move() {
        for (before, after) in [
            ("f = ->(\n x\n) do\n x\nend", "f = lambda do |x|\n x\nend"),
            (
                "f = ->(x = <<~TEXT) do\n a\nTEXT\n x\nend",
                "f = lambda do |x = <<~TEXT|\n a\nTEXT\n x\nend",
            ),
            (
                "f = ->(x = __LINE__) do # stays\n [x, __LINE__, 'do } |']\nend # end\np __LINE__\n",
                "f = lambda do |x = __LINE__| # stays\n [x, __LINE__, 'do } |']\nend # end\np __LINE__\n",
            ),
            (
                "f = lambda { |x = 'a,b;|', y: /[|,]/| [x,y] }",
                "f = ->(x = 'a,b;|', y: /[|,]/) { [x,y] }",
            ),
            (
                "f = -> do\n <<~TEXT\n  } end | # literal\nTEXT\nend\n",
                "f = lambda do\n <<~TEXT\n  } end | # literal\nTEXT\nend\n",
            ),
        ] {
            crate::cops::testing::assert_correction(&Lambda::default(), before, after);
        }
    }
    #[test]
    fn argument_and_keyword_association_detection() {
        for (source, col) in [
            (
                "has_many :kittens, -> do\n where(cats: Cat.young.where_values_hash)\nend, source: cats",
                20,
            ),
            ("do_something :foo, ->(x) do\n x.bar rescue nil\nend", 20),
            (
                "do_something(:foo, ->(x) do\n x.bar\nrescue\n nil\nend)",
                20,
            ),
            (
                "has_many opt: -> do\n where(cats: Cat.young.where_values_hash)\nend",
                15,
            ),
            ("has_many(opt: -> do\n x\nend)", 15),
        ] {
            let found = offenses(source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col), (1, col));
        }
    }

    #[test]
    fn lambda_and_literal_styles_cover_all_lambdas() {
        use super::{Lambda, Style};
        let found = |style, source: &str| -> Vec<String> {
            crate::pipeline::lint_str_with(&[&Lambda { style }], source)
                .into_iter()
                .map(|o| o.message)
                .collect()
        };
        assert_eq!(
            found(Style::Lambda, "f = ->(x) { x }\n"),
            ["Use the `lambda` method for all lambdas."]
        );
        assert_eq!(
            found(Style::Lambda, "f = lambda { |x| x }\n"),
            Vec::<String>::new()
        );
        assert_eq!(
            found(Style::Literal, "f = lambda do |x|\n  x\nend\n"),
            ["Use the `-> { ... }` lambda literal syntax for all lambdas."]
        );
        assert_eq!(
            found(Style::Literal, "f = ->(x) do\n  x\nend\n"),
            Vec::<String>::new()
        );
    }
}
