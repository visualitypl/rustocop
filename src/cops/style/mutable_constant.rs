//! `Style/MutableConstant`: `enforced_style` `literals` (the default: a
//! mutable literal) or `strict` (any value that is not known to be
//! immutable); Recursive=false; unsafe correction.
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

#[derive(Default)]
pub struct MutableConstant {
    strict: bool,
}
impl Cop for MutableConstant {
    fn name(&self) -> &'static str {
        "Style/MutableConstant"
    }
    fn settings(&self) -> &'static [Setting] {
        const STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["literals", "strict"]),
        };
        &[STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(MutableConstant {
            strict: values
                .choice("enforced_style")
                .map_or(self.strict, |style| style == "strict"),
        }))
    }
    fn unsafe_fixes(&self) -> bool {
        true
    }
    fn check_node(
        &self,
        node: &Node<'_>,
        cx: &NodeContext<'_, '_>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let value = match node {
            Node::ConstantWriteNode { .. } => node.as_constant_write_node().unwrap().value(),
            Node::ConstantPathWriteNode { .. } => {
                node.as_constant_path_write_node().unwrap().value()
            }
            Node::ConstantOrWriteNode { .. } => node.as_constant_or_write_node().unwrap().value(),
            Node::ConstantPathOrWriteNode { .. } => {
                node.as_constant_path_or_write_node().unwrap().value()
            }
            _ => return,
        };
        let loc = value.location();
        if self.strict {
            if !strict_check(&value, file) {
                return;
            }
        } else {
            if !matches!(
                value,
                Node::ArrayNode { .. }
                    | Node::HashNode { .. }
                    | Node::StringNode { .. }
                    | Node::InterpolatedStringNode { .. }
                    | Node::XStringNode { .. }
                    | Node::InterpolatedXStringNode { .. }
            ) {
                return;
            }
            if frozen_or_shareable(&value, file) {
                return;
            }
        }
        let correction = cx
            .corrections_requested()
            .then(|| correction(&value, file))
            .flatten();
        let (line, col) = file.line_col(loc.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: "Freeze mutable objects assigned to constants.".into(),
            line,
            col,
            end_line: file.line_of(loc.end_offset().saturating_sub(1)),
            correction,
        });
    }
}

/// `frozen_string_literal?` or `shareable_constant_value?`.
fn frozen_or_shareable(value: &Node<'_>, file: &SourceFile) -> bool {
    let loc = value.location();
    let magic = file.mutable_constant_magic();
    let last_line = file.line_of(loc.end_offset().saturating_sub(1));
    magic.shareable_at(last_line) || (file.frozen_string_literals() && uninterpolated_string(value))
}

/// `strict_check`: whether the value may be mutable, as RuboCop's strict
/// style judges it.
fn strict_check(value: &Node<'_>, file: &SourceFile) -> bool {
    !(assignment(value)
        || immutable_literal(value)
        || produces_immutable_object(value)
        || frozen_or_shareable(value, file)
        || parenthesized_immutable_value(value, file))
}

/// rubocop-ast's `assignment?`: variable, constant, multiple and shorthand
/// assignments (`op_asgn`, `or_asgn`, `and_asgn`, attribute ones included).
fn assignment(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::LocalVariableWriteNode { .. }
            | Node::InstanceVariableWriteNode { .. }
            | Node::ClassVariableWriteNode { .. }
            | Node::GlobalVariableWriteNode { .. }
            | Node::ConstantWriteNode { .. }
            | Node::ConstantPathWriteNode { .. }
            | Node::MultiWriteNode { .. }
            | Node::LocalVariableOperatorWriteNode { .. }
            | Node::InstanceVariableOperatorWriteNode { .. }
            | Node::ClassVariableOperatorWriteNode { .. }
            | Node::GlobalVariableOperatorWriteNode { .. }
            | Node::ConstantOperatorWriteNode { .. }
            | Node::ConstantPathOperatorWriteNode { .. }
            | Node::CallOperatorWriteNode { .. }
            | Node::IndexOperatorWriteNode { .. }
            | Node::LocalVariableOrWriteNode { .. }
            | Node::InstanceVariableOrWriteNode { .. }
            | Node::ClassVariableOrWriteNode { .. }
            | Node::GlobalVariableOrWriteNode { .. }
            | Node::ConstantOrWriteNode { .. }
            | Node::ConstantPathOrWriteNode { .. }
            | Node::CallOrWriteNode { .. }
            | Node::IndexOrWriteNode { .. }
            | Node::LocalVariableAndWriteNode { .. }
            | Node::InstanceVariableAndWriteNode { .. }
            | Node::ClassVariableAndWriteNode { .. }
            | Node::GlobalVariableAndWriteNode { .. }
            | Node::ConstantAndWriteNode { .. }
            | Node::ConstantPathAndWriteNode { .. }
            | Node::CallAndWriteNode { .. }
            | Node::IndexAndWriteNode { .. }
    )
}

/// `immutable_literal?`: numbers, `true`, `false`, `nil` and symbols, and the
/// regexps and ranges that Ruby 3 freezes.
fn immutable_literal(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::IntegerNode { .. }
            | Node::FloatNode { .. }
            | Node::RationalNode { .. }
            | Node::ImaginaryNode { .. }
            | Node::SourceLineNode { .. }
            | Node::TrueNode { .. }
            | Node::FalseNode { .. }
            | Node::NilNode { .. }
            | Node::SymbolNode { .. }
            | Node::InterpolatedSymbolNode { .. }
            | Node::RegularExpressionNode { .. }
            | Node::InterpolatedRegularExpressionNode { .. }
            | Node::RangeNode { .. }
    )
}

/// A parser `send`: a call with neither safe navigation nor a literal block.
fn plain_send<'pr>(node: &Node<'pr>) -> Option<ruby_prism::CallNode<'pr>> {
    node.as_call_node().filter(|call| {
        !call.is_safe_navigation() && !call.block().is_some_and(|b| b.as_block_node().is_some())
    })
}

/// The arguments of a call as the parser counts them (a block pass is one).
fn arguments<'pr>(call: &ruby_prism::CallNode<'pr>) -> Vec<Node<'pr>> {
    let mut list: Vec<_> = call
        .arguments()
        .map_or_else(Vec::new, |a| a.arguments().iter().collect());
    list.extend(
        call.block()
            .filter(|b| b.as_block_argument_node().is_some()),
    );
    list
}

/// `(const {nil? cbase} :NAME)`.
fn top_constant(node: Option<Node<'_>>, name: &[u8]) -> bool {
    match node {
        Some(Node::ConstantReadNode { .. }) => {
            node.unwrap()
                .as_constant_read_node()
                .unwrap()
                .name()
                .as_slice()
                == name
        }
        Some(Node::ConstantPathNode { .. }) => {
            let path = node.unwrap().as_constant_path_node().unwrap();
            path.parent().is_none() && path.name().is_some_and(|n| n.as_slice() == name)
        }
        _ => false,
    }
}

/// `operation_produces_immutable_object?`.
fn produces_immutable_object(node: &Node<'_>) -> bool {
    // `__ENCODING__` is a constant path in the parser's AST.
    if matches!(
        node,
        Node::ConstantReadNode { .. }
            | Node::ConstantPathNode { .. }
            | Node::SourceEncodingNode { .. }
    ) {
        return true;
    }
    if let Some(or) = node.as_or_node() {
        return env_lookup(&or.left());
    }
    let Some(call) = node.as_call_node().filter(|c| !c.is_safe_navigation()) else {
        return false;
    };
    let name = call.name();
    let name = name.as_slice();
    // `(block (send ...) ...)` for these.
    let block_ok = matches!(name, b"new" | b"define" | b"count" | b"length" | b"size");
    if call.block().is_some_and(|b| b.as_block_node().is_some()) && !block_ok {
        return false;
    }
    let receiver = call.receiver();
    let args = arguments(&call);
    let number = |n: &Node<'_>| matches!(n, Node::IntegerNode { .. } | Node::FloatNode { .. });
    let literal_block = call.block().is_some_and(|b| b.as_block_node().is_some());
    match name {
        b"new" => top_constant(receiver, b"Struct"),
        b"define" => top_constant(receiver, b"Data"),
        b"count" | b"length" | b"size" => true,
        _ if literal_block => false,
        b"freeze" => args.is_empty(),
        b"+" | b"-" | b"*" | b"**" | b"/" | b"%" if args.len() == 1 => {
            receiver.as_ref().is_some_and(number) || number(&args[0])
        }
        b"<<" if args.len() == 1 => receiver.as_ref().is_some_and(number),
        b"==" | b"===" | b"!=" | b"<=" | b">=" | b"<" | b">" => args.len() == 1,
        b"[]" => env_lookup(node),
        _ => false,
    }
}

/// `(send (const {nil? cbase} :ENV) :[] _)`.
fn env_lookup(node: &Node<'_>) -> bool {
    plain_send(node).is_some_and(|call| {
        call.name().as_slice() == b"[]"
            && top_constant(call.receiver(), b"ENV")
            && arguments(&call).len() == 1
    })
}

/// `parenthesized_immutable_value?`: `(value)` around one value that is not
/// an assignment and that the strict style accepts.
fn parenthesized_immutable_value(node: &Node<'_>, file: &SourceFile) -> bool {
    let Some(body) = node.as_parentheses_node().and_then(|p| p.body()) else {
        return false;
    };
    let inner = match body.as_statements_node() {
        Some(statements) if statements.body().len() == 1 => statements.body().iter().next(),
        Some(_) => None,
        None => Some(body),
    };
    inner.is_some_and(|inner| !assignment(&inner) && !strict_check(&inner, file))
}

/// `requires_parentheses?`: a range, `and`/`or`, a call without a dot or with
/// unparenthesized arguments, or a ternary.
fn requires_parentheses(node: &Node<'_>) -> bool {
    match node {
        Node::RangeNode { .. } | Node::AndNode { .. } | Node::OrNode { .. } => true,
        Node::IfNode { .. } => node.as_if_node().unwrap().if_keyword_loc().is_none(),
        Node::CallNode { .. } => {
            plain_send(node).is_some_and(|call| {
                call.call_operator_loc().is_none()
                    || (!arguments(&call).is_empty() && call.opening_loc().is_none())
            }) || node.as_call_node().is_some_and(|call| {
                call.is_safe_navigation()
                    && !call.block().is_some_and(|b| b.as_block_node().is_some())
                    && !arguments(&call).is_empty()
                    && call.opening_loc().is_none()
            })
        }
        _ => false,
    }
}

/// Upstream's `autocorrect`: append `.freeze`, bracketing an unbracketed
/// array or parenthesizing what needs it; an array of one splat becomes
/// `(value).to_a.freeze`.
fn correction(value: &Node<'_>, file: &SourceFile) -> Option<Correction> {
    let loc = value.location();
    let range = loc.start_offset()..loc.end_offset();
    if let Some(array) = value.as_array_node() {
        let elements: Vec<_> = array.elements().iter().collect();
        if let [element] = elements.as_slice()
            && let Some(splat) = element.as_splat_node()
            && let Some(inner) = splat.expression()
        {
            let source = String::from_utf8_lossy(inner.location().as_slice());
            let parenthesized_range = inner.as_parentheses_node().is_some_and(|p| {
                p.body()
                    .and_then(|b| b.as_statements_node())
                    .is_some_and(|s| {
                        s.body().len() == 1 && s.body().iter().all(|n| n.as_range_node().is_some())
                    })
            });
            let replacement = if parenthesized_range {
                format!("{source}.to_a.freeze")
            } else {
                format!("({source}).to_a.freeze")
            };
            return Some(Correction { range, replacement });
        }
        if array.opening_loc().is_none() {
            return Correction::from_edits(
                file,
                vec![
                    Edit::Before(range.clone(), "[".into()),
                    Edit::After(range.clone(), "]".into()),
                    Edit::After(range, ".freeze".into()),
                ],
            );
        }
    }
    if requires_parentheses(value) {
        return Correction::from_edits(
            file,
            vec![
                Edit::Before(range.clone(), "(".into()),
                Edit::After(range, ").freeze".into()),
            ],
        );
    }
    Correction::insert_after(file, range, ".freeze")
}

// Ruby 3.4 freezes ranges/regexps but not interpolated strings. Prism also
// represents adjacent static strings as InterpolatedStringNode containers.
fn uninterpolated_string(node: &Node<'_>) -> bool {
    node.as_string_node().is_some()
        || node
            .as_interpolated_string_node()
            .is_some_and(|s| s.parts().iter().all(|part| uninterpolated_string(&part)))
}

/// Cache the pinned magic-comment policy in one forward physical-line scan.
/// Upstream uses the last valid shareable directive through the value's last
/// line, globally (not lexical Ruby scope). Index transitions, never rescan all
/// preceding lines per constant as upstream does.
#[derive(Default)]
pub(crate) struct MagicState {
    /// The value of the first `frozen_string_literal` comment among the
    /// leading lines, false when it is neither `true` nor `false`.
    pub(crate) frozen_strings: Option<bool>,
    /// One of them is `false`.
    pub(crate) frozen_strings_disabled: bool,
    shareable: Vec<(u32, bool)>,
}
impl MagicState {
    pub(crate) fn build(file: &SourceFile) -> Self {
        use super::magic_comment::{MagicComment, leading_end};
        let first_code_line = file.line_of(leading_end(file));
        let mut result = Self::default();
        for line in 1..=file.line_count() as u32 {
            // A leading BOM is a part of its line, as in RuboCop.
            let comment = MagicComment::parse_line(file.line_text(line));
            if line < first_code_line
                && let Some(value) = comment.setting("frozen_string_literal")
            {
                result
                    .frozen_strings
                    .get_or_insert(value.eq_ignore_ascii_case(b"true"));
                result.frozen_strings_disabled |= value.eq_ignore_ascii_case(b"false");
            }
            if let Some(enabled) = comment.shareable_constants() {
                result.shareable.push((line, enabled));
            }
        }
        result
    }
    fn shareable_at(&self, line: u32) -> bool {
        let index = self.shareable.partition_point(|(at, _)| *at <= line);
        index > 0 && self.shareable[index - 1].1
    }
}

/// MutableConstant's fixed magic policy, indexed once rather than per write.
pub(crate) static MUTABLE_CONSTANT_MAGIC: crate::source::Fact<MagicState> =
    crate::source::Fact::new();

impl crate::source::SourceFile {
    pub(crate) fn mutable_constant_magic(&self) -> &MagicState {
        MUTABLE_CONSTANT_MAGIC.get(self, || MagicState::build(self))
    }
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's style/mutable_constant_spec.rb (MIT License,
    //! Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::pipeline::lint_str;
    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Style/MutableConstant")
            .collect()
    }
    fn assert_at(source: &str, positions: &[(u32, u32)]) {
        let found = offenses(source);
        assert_eq!(
            found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
            positions,
            "{source}"
        );
        for o in found {
            assert_eq!(o.message, "Freeze mutable objects assigned to constants.");
            assert!(o.correction.is_none());
        }
    }
    #[test]
    fn mutable_literals_with_plain_and_or_assignment() {
        for literal in [
            "[1, 2, 3]",
            "%w(a b c)",
            "%W(a #{b})",
            "%i(a b)",
            "{ a: 1, b: 2 }",
            "'str'",
            "\"top#{1 + 2}\"",
            "YYY, ZZZ",
            "*1..10",
            "*(1..10)",
            "`echo value`",
            "`echo #{value}`",
        ] {
            assert_at(&format!("CONST = {literal}\n"), &[(1, 9)]);
            if literal != "YYY, ZZZ" && !literal.starts_with('*') {
                assert_at(&format!("CONST ||= {literal}\n"), &[(1, 11)]);
            }
        }
    }
    #[test]
    fn immutable_and_nonliteral_values() {
        for value in [
            "1",
            "1.5",
            "1r",
            "1i",
            ":sym",
            ":\"#{x}\"",
            "nil",
            "true",
            "false",
            "FOO + BAR",
            "FOO - BAR",
            "'foo' + 'bar'",
            "ENV['foo']",
            "::ENV['foo']",
            "Something.new",
            "OTHER_CONST",
            "Namespace::OTHER_CONST",
            "Struct.new(:a)",
            "Data.define(:a)",
            "[1].freeze",
            "[{ a: [] }].freeze",
            "/regexp/",
            "/#{x}/",
            "1..99",
            "(1...99)",
            "([])",
            "(bar = [])",
            "bar = []",
            "if x; []; else; {}; end",
        ] {
            assert_at(&format!("CONST = {value}\n"), &[]);
            assert_at(&format!("CONST ||= {value}\n"), &[]);
        }
    }
    #[test]
    fn frozen_header_only_exempts_uninterpolated_strings() {
        for header in [
            "# frozen_string_literal: true",
            "# frozen-string-literal: TRUE",
            "# -*- encoding: utf-8; frozen_string_literal: true -*-",
        ] {
            assert_at(&format!("{header}\nCONST = 'str'\n"), &[]);
            assert_at(&format!("{header}\nCONST = \"#{{x}}\"\n"), &[(2, 9)]);
            assert_at(&format!("{header}\nCONST = [1]\n"), &[(2, 9)]);
            assert_at(&format!("{header}\nCONST = 'foo' \\\n 'bar'\n"), &[]);
        }
        assert_at("# frozen_string_literal: false\nCONST = 'str'\n", &[(2, 9)]);
        assert_at(
            "# frozen_string_literal: true\nCONST = <<~HERE\n  foo #{x}\nHERE\n",
            &[(2, 9)],
        );
        assert_at(
            "# frozen_string_literal: true\nCONST = <<~HERE\n  foo\nHERE\n",
            &[],
        );
    }
    #[test]
    fn shareable_magic_values_and_resets() {
        for mode in ["literal", "experimental_everything", "experimental_copy"] {
            assert_at(
                &format!("# shareable_constant_value: {mode}\nCONST = [1]\n"),
                &[],
            );
        }
        assert_at(
            "# shareable_constant_value: literal\nX = []\n# shareable_constant_value: none\nY = []\n# shareable_constant_value: experimental_everything\nZ = []\n",
            &[(4, 5)],
        );
        assert_at(
            "X = [1, 2, 3] # shareable_constant_value: literal\nY = [4, 5, 6]\n",
            &[(1, 5), (2, 5)],
        );
    }
    #[test]
    fn inline_emacs_shareable_enabling_and_resets() {
        for mode in [
            "literal",
            "experimental_everything",
            "experimental_copy",
            "LITERAL",
        ] {
            assert_at(
                &format!("A = [] # -*- shareable_constant_value: {mode} -*-\nB = {{}}\n"),
                &[],
            );
        }
        assert_at(
            "A = [] # -*- shareable_constant_value: literal -*-\nB = {} # -*- shareable_constant_value: none -*-\nC = []\n",
            &[(2, 5), (3, 5)],
        );
        assert_at(
            "A = [] # -*- shareable_constant_value: literal -*-\nB = {} # shareable_constant_value: none\nC = []\n",
            &[],
        );
        // The pinned Emacs search is unanchored even outside Ruby comments.
        assert_at(
            "A = '-*- shareable_constant_value: literal -*-'\nB = {}\n",
            &[],
        );
    }
    #[test]
    fn mixed_magic_keys_and_header_precedence() {
        assert_at("# frozen-string_literal: true\nCONST = 'str'\n", &[]);
        assert_at("# shareable_constant-value: literal\nCONST = []\n", &[]);
        for header in [
            "# frozen_string_literal: false\n# frozen_string_literal: true",
            "# frozen_string_literal: invalid\n# frozen_string_literal: true",
            "# vim: frozen_string_literal=true",
        ] {
            assert_at(
                &format!("{header}\nCONST = 'str'\n"),
                &[(header.lines().count() as u32 + 1, 9)],
            );
        }
        assert_at(
            "# preliminary\n\n# frozen_string_literal: true\nCONST = 'str'\n",
            &[],
        );
        assert_at(
            "x = 1\n# frozen_string_literal: true\nCONST = 'str'\n",
            &[(3, 9)],
        );
        assert_at(
            "# frozen_string_literal: true\nCONST = `echo value`\n",
            &[(2, 9)],
        );
        assert_at(
            "# shareable_constant_value: literal\n# shareable_constant_value: invalid\nCONST = []\n",
            &[],
        );
        // Simple shareable values are case-sensitive; Emacs values are not.
        assert_at(
            "# shareable_constant_value: LITERAL\nCONST = []\n",
            &[(2, 9)],
        );
        assert_at(
            "# -*- shareable_constant_value: LITERAL -*-\nCONST = []\n",
            &[],
        );
    }
    #[test]
    fn constant_paths_nesting_reopens_singletons_and_other_writes() {
        assert_at(
            "module Outer\n  A = []\n  module Inner\n    B ||= {}\n  end\nend\nmodule Outer::Inner\n  C = 'x'\nend\nclass << self\n  D = []\nend\n::Outer::E ||= []\nobject::F = {}\n",
            &[(2, 7), (4, 11), (8, 7), (11, 7), (13, 16), (14, 13)],
        );
        assert_at("A, B = [], {}\n::A += []\nN::B &&= {}\n", &[]);
        assert_at(
            "class C\n  private\n  X = []\n  private_constant :X\nend\nclass C\n  X ||= []\nend\n",
            &[(3, 7), (7, 9)],
        );
        assert_at(
            "module M; include X; A = []; extend Y; B = {}; end\n",
            &[(1, 26), (1, 44)],
        );
    }
    #[test]
    fn shareable_policy_uses_source_order_not_lexical_scope() {
        assert_at(
            "module M\n# shareable_constant_value: literal\nX = []\nend\nY = []\n# shareable_constant_value: none\nZ = []\n",
            &[(7, 5)],
        );
        // The pinned cop searches through the RHS's last physical line.
        assert_at(
            "X = [\n# shareable_constant_value: literal\n1]\nY = []\n",
            &[],
        );
    }
    #[test]
    fn heredoc_interpolation_concat_bom_crlf_and_data_positions() {
        assert_at(
            "\u{feff}# coding: utf-8\r\nCONST = <<~HERE\r\n  café\r\nHERE\r\n__END__\r\nCONST = []\r\n",
            &[(2, 9)],
        );
        assert_at(
            "# frozen_string_literal: true\nCONST = \"#{foo}\" \\\n 'bar'\n",
            &[(2, 9)],
        );
        assert_at(
            "# frozen_string_literal: true\nCONST = \"#@foo\"\nCONST2 = \"#$foo\"\nCONST3 = \"#{'x'}\"\n",
            &[(2, 9), (3, 10), (4, 10)],
        );
    }
    #[test]
    fn magic_index_is_cached_and_scales_with_lines_not_constants_times_lines() {
        let mut source = String::new();
        for i in 0..2000 {
            source.push_str(&format!(
                "# shareable_constant_value: {}\nC{i} = []\n",
                if i % 2 == 0 { "literal" } else { "none" }
            ));
        }
        let file = SourceFile::new("x.rb".into(), source.into_bytes());
        let index = file.mutable_constant_magic();
        assert!(std::ptr::eq(index, file.mutable_constant_magic()));
        assert_eq!(index.shareable.len(), 2000);
        for i in 0..2000 {
            assert_eq!(index.shareable_at(2 * i + 2), i % 2 == 0);
        }
    }
    #[test]
    fn only_outer_literal_and_inner_chained_constant() {
        assert!(!MutableConstant::default().safe_fixes());
        assert_at("CONST = [{ a: [], b: 'foo' }]\n", &[(1, 9)]);
        assert_at("FOO = BAR = 'baz'\n", &[(1, 13)]);
        assert_at("CONST += []\nCONST &&= {}\nx = []\n@x = []\n", &[]);
    }

    #[test]
    fn strict_style_reports_any_value_not_known_to_be_immutable() {
        let cop = MutableConstant { strict: true };
        let found = |source: &str| crate::pipeline::lint_str_with(&[&cop], source).len();
        for source in [
            "A = Foo.new\n",
            "A = foo\n",
            "A = [1].first\n",
            "A = (1; 2)\n",
        ] {
            assert_eq!(found(source), 1, "{source}");
        }
        for source in [
            "A = 1\n",
            "A = :a\n",
            "A = 1..2\n",
            "A = B\n",
            "A = Struct.new(:a)\n",
            "A = foo.freeze\n",
            "A = 1 + x\n",
            "A = x == y\n",
            "A = ENV['X']\n",
            "A = ENV['X'] || 'y'\n",
            "A = list.size\n",
            "A = (1)\n",
            "A = b = []\n",
        ] {
            assert_eq!(found(source), 0, "{source}");
        }
        crate::cops::testing::assert_correction(&cop, "A = foo\n", "A = (foo).freeze\n");
        crate::cops::testing::assert_correction(&cop, "A = Foo.new\n", "A = Foo.new.freeze\n");
    }
}
