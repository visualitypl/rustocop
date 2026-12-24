//! `Style/SingleLineMethods` — endless definitions are fine, and empty ones
//! too unless `allow_if_method_is_empty` is `false`.
use crate::{
    cops::{
        Companions, Cop, NodeContext, ast,
        policy::RubyVersion,
        settings::{Kind, Setting, Values},
        walk::{NodeVisitor, walk},
    },
    corrections::Edit,
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::{ArgumentsNode, DefNode, Location, Node};
#[derive(Clone, Copy)]
pub struct SingleLineMethods {
    endless: bool,
    allow_empty: bool,
}
impl Default for SingleLineMethods {
    fn default() -> Self {
        Self {
            endless: true,
            allow_empty: true,
        }
    }
}
impl Cop for SingleLineMethods {
    fn name(&self) -> &'static str {
        "Style/SingleLineMethods"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn settings(&self) -> &'static [Setting] {
        const ALLOW_EMPTY: Setting = Setting {
            name: "allow_if_method_is_empty",
            kind: Kind::Flag,
        };
        &[ALLOW_EMPTY]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(Self {
            allow_empty: values
                .flag("allow_if_method_is_empty")
                .unwrap_or(self.allow_empty),
            ..*self
        }))
    }
    fn with_companions(&self, companions: &Companions) -> Option<Box<dyn Cop>> {
        Some(Box::new(Self {
            endless: companions.endless_method,
            ..*self
        }))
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
        if def.equal_loc().is_some() || (self.allow_empty && def.body().is_none()) {
            return;
        }
        let (line, col) = file.line_col(def.location().start_offset());
        if line != file.last_line_of(def.location()) {
            return;
        }
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: "Avoid single-line method definitions.".into(),
            line,
            col,
            end_line: line,
            correction: cx
                .corrections_requested()
                .then(|| rewrite(&def, cx, file, self.endless))
                .flatten(),
        });
    }
}

fn text<'a>(file: &'a SourceFile, loc: &Location<'_>) -> Option<&'a str> {
    std::str::from_utf8(&file.bytes[loc.start_offset()..loc.end_offset()]).ok()
}

/// RuboCop's corrector: an endless definition where `correct_to_endless?`,
/// else one of several lines.
fn rewrite(
    def: &DefNode<'_>,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
    endless: bool,
) -> Option<Correction> {
    let loc = def.location();
    let body = def.body();
    let name = def.name();
    let setter = name.as_slice().ends_with(b"=") && !comparison(name.as_slice());
    let statements = body.as_ref().and_then(|b| b.as_statements_node());
    let sole = statements
        .as_ref()
        .filter(|s| s.body().len() == 1)
        .and_then(|s| s.body().first());
    if endless
        && file.ruby_version() >= RubyVersion(3, 0)
        && !setter
        && let Some(body) = sole.filter(|body| endless_body(body, cx, file))
    {
        // `correct_to_endless`
        let receiver = match crate::cops::ast::def_receiver(def) {
            Some(receiver) => format!("{}.", text(file, &receiver.location())?),
            None => String::new(),
        };
        let arguments = match (def.parameters(), def.lparen_loc(), def.rparen_loc()) {
            (None, ..) => "()".to_owned(),
            (Some(_), Some(open), Some(close)) => {
                std::str::from_utf8(&file.bytes[open.start_offset()..close.end_offset()])
                    .ok()?
                    .to_owned()
            }
            (Some(parameters), ..) => format!("({})", text(file, &parameters.location())?),
        };
        return Some(Correction {
            range: loc.start_offset()..loc.end_offset(),
            replacement: format!(
                "def {receiver}{}{arguments} = {}",
                text(file, &def.name_loc())?,
                body_source(&body, file)?
            ),
        });
    }
    // `correct_to_multiline`
    let indentation = " ".repeat(file.line_col(loc.start_offset()).1 as usize - 1);
    let mut edits: Vec<_> = match (&statements, &body) {
        (Some(statements), _) => statements
            .body()
            .iter()
            .map(|n| n.location().start_offset()..n.location().end_offset())
            .collect(),
        (None, Some(body)) => vec![clause_start(body).map(|at| at..at)?],
        (None, None) => Vec::new(),
    }
    .into_iter()
    .map(|part| Edit::Before(part, format!("\n{indentation}  ")))
    .collect();
    let end = def.end_keyword_loc()?;
    edits.push(Edit::Before(
        end.start_offset()..end.end_offset(),
        format!("\n{indentation}"),
    ));
    // `move_comment`
    let line = file.line_of(loc.start_offset());
    let comments = file.comments();
    if let Some(comment) = comments
        .get(comments.partition_point(|c| c.start < file.line_start(line)))
        .filter(|c| file.line_of(c.start) == line)
    {
        let comment = comment.clone();
        let source = std::str::from_utf8(&file.bytes[comment.clone()]).ok()?;
        edits.push(Edit::Before(
            loc.start_offset()..loc.end_offset(),
            format!("{}\n{indentation}", source.trim_end_matches('\r')),
        ));
        edits.push(Edit::Replace(comment, String::new()));
    }
    Correction::from_edits(file, edits)
}

/// Where the body of a definition with a `rescue` or `ensure` starts.
fn clause_start(body: &Node<'_>) -> Option<usize> {
    let begin = body.as_begin_node()?;
    begin
        .statements()
        .map(|s| s.location().start_offset())
        .or_else(|| begin.rescue_clause().map(|r| r.location().start_offset()))
        .or_else(|| begin.ensure_clause().map(|e| e.location().start_offset()))
}

/// `method_body_source`: a call with arguments gets parentheses.
fn body_source(body: &Node<'_>, file: &SourceFile) -> Option<String> {
    let Some(call) = body.as_call_node().filter(|_| gets_parentheses(body)) else {
        return text(file, &body.location()).map(str::to_owned);
    };
    let arguments = ast::call_arguments(&call)
        .iter()
        .map(|argument| text(file, &argument.location()))
        .collect::<Option<Vec<_>>>()?
        .join(", ");
    let name = call.name();
    let name = std::str::from_utf8(name.as_slice()).ok()?;
    Some(match call.receiver() {
        Some(receiver) => format!("{}.{name}({arguments})", text(file, &receiver.location())?),
        None => format!("{name}({arguments})"),
    })
}

/// `require_parentheses?`
fn gets_parentheses(body: &Node<'_>) -> bool {
    body.as_call_node().is_some_and(|call| {
        !call.is_safe_navigation()
            && !ast::has_literal_block(body)
            && !ast::is_match_with_lvasgn(&call)
            && !matches!(
                call.name().as_slice(),
                b"+" | b"-" | b"*" | b"/" | b"%" | b"**"
            )
            && !comparison(call.name().as_slice())
            && !ast::call_arguments(&call).is_empty()
    })
}

fn comparison(name: &[u8]) -> bool {
    matches!(name, b"==" | b"===" | b"!=" | b"<=" | b">=" | b">" | b"<")
}

/// `endless_method_body?`, after `unsupported_endless_method_body?`.
fn endless_body(body: &Node<'_>, cx: &NodeContext<'_, '_>, file: &SourceFile) -> bool {
    let unsupported = match body {
        Node::IfNode { .. }
        | Node::UnlessNode { .. }
        | Node::WhileNode { .. }
        | Node::UntilNode { .. }
        | Node::ReturnNode { .. }
        | Node::BreakNode { .. }
        | Node::NextNode { .. }
        | Node::ParenthesesNode { .. }
        | Node::BeginNode { .. }
        | Node::RescueModifierNode { .. }
        | Node::MultiWriteNode { .. }
        | Node::MatchPredicateNode { .. }
        | Node::MatchRequiredNode { .. } => true,
        Node::AndNode { .. } => body.as_and_node().unwrap().operator_loc().as_slice() == b"and",
        Node::OrNode { .. } => body.as_or_node().unwrap().operator_loc().as_slice() == b"or",
        _ => false,
    };
    if unsupported {
        return false;
    }
    // `assigned_value`, of a setter call too.
    fn assigned<'pr>(node: &Node<'pr>) -> Option<Node<'pr>> {
        let setter = node.as_call_node().filter(|c| c.is_attribute_write());
        match setter {
            Some(call) => ast::call_arguments(&call).pop(),
            None => ast::assignment_value(node),
        }
    }
    let mut value = assigned(body);
    while let Some(next) = value.as_ref().and_then(|value| {
        value
            .as_rescue_modifier_node()
            .map(|rescue| rescue.expression())
            .or_else(|| assigned(value))
    }) {
        value = Some(next);
    }
    if value.is_some_and(|value| {
        value
            .as_array_node()
            .is_some_and(|array| array.opening_loc().is_none())
            || is_command(&value)
    }) {
        return false;
    }
    // `command_body_in_argument?`
    let argument = cx
        .parent()
        .and_then(|parent| parent.as_arguments_node())
        .filter(|_| {
            cx.ancestors()
                .nth(1)
                .is_some_and(|call| call.as_call_node().is_some())
        });
    if let Some(arguments) = argument
        && is_command(body)
        && !gets_parentheses(body)
        && (file.ruby_version() < RubyVersion(4, 0) || arguments.arguments().len() != 1)
    {
        return false;
    }
    // `negated_command_call?`
    if body.as_call_node().is_some_and(|call| {
        call.message_loc()
            .is_some_and(|name| name.as_slice() == b"!")
            && call.name().as_slice() == b"!"
            && call
                .receiver()
                .is_some_and(|receiver| is_command(&receiver))
    }) {
        return false;
    }
    let mut tail = Tail {
        end: body.location().end_offset(),
        found: false,
    };
    walk(&mut tail, body);
    !tail.found
}

/// `command_call?`: a call with arguments and without parentheses.
fn is_command(node: &Node<'_>) -> bool {
    let arguments = |arguments: Option<ArgumentsNode<'_>>, block: Option<Node<'_>>| {
        arguments.is_some() || block.is_some_and(|b| b.as_block_argument_node().is_some())
    };
    if let Some(call) = node.as_call_node() {
        return !ast::call_arguments(&call).is_empty()
            && call.closing_loc().is_none()
            && !ast::is_operator_method(call.name().as_slice())
            && !call.is_attribute_write()
            && !ast::is_match_with_lvasgn(&call);
    }
    if let Some(node) = node.as_super_node() {
        return node.rparen_loc().is_none() && arguments(node.arguments(), node.block());
    }
    node.as_yield_node()
        .is_some_and(|node| node.rparen_loc().is_none() && node.arguments().is_some())
}

/// Finds what `endless_method_body?` looks for in the whole body.
struct Tail {
    end: usize,
    found: bool,
}

impl<'pr> NodeVisitor<'pr> for Tail {
    fn enter(&mut self, node: Node<'pr>) {
        // `ends_with_omitted_hash_value?`, `ends_with_anonymous_argument?`
        let omitted = if let Some(pair) = node.as_assoc_node() {
            pair.value().as_implicit_node().is_some()
        } else if let Some(splat) = node.as_splat_node() {
            splat.expression().is_none()
        } else if let Some(splat) = node.as_assoc_splat_node() {
            splat.value().is_none()
        } else if let Some(block) = node.as_block_argument_node() {
            block.expression().is_none()
        } else {
            false
        };
        self.found |= omitted && node.location().end_offset() == self.end;
        // A command with a `do` block.
        let block = if let Some(call) = node.as_call_node() {
            call.block()
        } else {
            node.as_super_node().and_then(|node| node.block())
        };
        self.found |= block
            .and_then(|block| block.as_block_node())
            .is_some_and(|block| block.opening_loc().as_slice() == b"do")
            && is_command(&node);
    }
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's style/single_line_methods_spec.rb (MIT License,
    //! Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str};
    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Style/SingleLineMethods")
            .collect()
    }
    #[test]
    fn pinned_offenses_and_empty_endless_lookalikes() {
        for source in [
            "def some_method; body end",
            "def link_to(name, url); {:name => name}; end",
            "def @table.columns; super; end",
            "private def f(x); x; end",
            "def self.[]=(k,v); @x = v; end",
            "def +(other); other; end",
        ] {
            let found = offenses(source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!(
                (found[0].line, found[0].col),
                (1, if source.starts_with("private") { 9 } else { 1 })
            );
            assert_eq!(found[0].message, "Avoid single-line method definitions.");
        }
        for source in [
            "def no_op; end",
            "def self.resource_class=(klass); end",
            "def @table.columns; end",
            "def NoSnakeCase\nend",
            "def f\n body\nend",
            "def f() = x",
            "def f = [\n1]\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
    #[test]
    fn pinned_allow_single_line_endless_corrections() {
        for (before, after) in [
            ("def some_method; body end", "def some_method() = body"),
            (
                "def self.some_method; body end",
                "def self.some_method() = body",
            ),
            (
                "def foo.some_method; body end",
                "def foo.some_method() = body",
            ),
            (
                "def some_method; body end # comment",
                "def some_method() = body # comment",
            ),
            (
                "def some_method(a, b, c) body end",
                "def some_method(a, b, c) = body",
            ),
            (
                "def some_method a, b = nil; body end",
                "def some_method(a, b = nil) = body",
            ),
            ("def some_method; 42 end", "def some_method() = 42"),
            ("def index() head(:ok) end", "def index() = head(:ok)"),
            ("def index() head :ok end", "def index() = head(:ok)"),
            ("def some_method() body end", "def some_method() = body"),
            ("def foo; bar && baz; end", "def foo() = bar && baz"),
            ("def foo; @foo = [1, 2]; end", "def foo() = @foo = [1, 2]"),
            (
                "private def a(x); bar :baz, x; end",
                "private def a(x) = bar(:baz, x)",
            ),
        ] {
            assert_correction(&SingleLineMethods::default(), before, after);
        }
        for op in ["==", "!=", "===", "<", "<=", ">", ">="] {
            assert_correction(
                &SingleLineMethods::default(),
                &format!("def {op}(other) self {op} other end"),
                &format!("def {op}(other) = self {op} other"),
            );
        }
        for op in ["<=>", "=~", "!~"] {
            assert_correction(
                &SingleLineMethods::default(),
                &format!("def {op}(other) self {op} other end"),
                &format!("def {op}(other) = self.{op}(other)"),
            );
        }
        for op in ["+", "-", "*", "/", "%", "**"] {
            assert_correction(
                &SingleLineMethods::default(),
                &format!("def foo() bar {op} baz end"),
                &format!("def foo() = bar {op} baz"),
            );
        }
    }
    #[test]
    fn pinned_low_precedence_assignment_setter_and_multi_statement_expansion() {
        for body in [
            "bar if baz",
            "bar unless baz",
            "bar while baz",
            "bar until baz",
            "bar and baz",
            "bar or baz",
            "x => Integer",
            "x in Integer",
            "begin bar end while baz",
            "a, b = bar",
            "@foo = 1, 2",
            "@foo = *bar",
            "@foo = bar baz",
            "!obj.do_something bar",
            "return bar(argument)",
        ] {
            assert_correction(
                &SingleLineMethods::default(),
                &format!("def foo; {body}; end"),
                &format!("def foo; \n  {body}; \nend"),
            );
        }
        assert_correction(
            &SingleLineMethods::default(),
            "def foo=(foo) @foo = foo end",
            "def foo=(foo) \n  @foo = foo \nend",
        );
        assert_correction(
            &SingleLineMethods::default(),
            "def some_method; foo; bar end",
            "def some_method; \n  foo; \n  bar \nend",
        );
    }
    #[test]
    fn setter_bodies_with_commands_or_unbracketed_arrays_never_become_invalid_endless_bodies() {
        for body in ["obj.x = bar baz", "obj[k] = 1, 2", "obj.x = *values"] {
            assert_correction(
                &SingleLineMethods::default(),
                &format!("def f; {body}; end\n"),
                &format!("def f; \n  {body}; \nend\n"),
            );
        }
    }
    #[test]
    fn multiline_body_literals_and_comments_are_never_reindented_or_split() {
        assert_correction(
            &SingleLineMethods {
                endless: false,
                ..SingleLineMethods::default()
            },
            "def f; a = %q(x; y); (a); end\n",
            "def f; \n  a = %q(x; y); \n  (a); \nend\n",
        );
        assert_correction(
            &SingleLineMethods {
                endless: false,
                ..SingleLineMethods::default()
            },
            "def f; return 1 rescue 2; end\n",
            "def f; \n  return 1 rescue 2; \nend\n",
        );
    }
    #[test]
    fn pinned_multiline_corrections() {
        // Pinned examples explicitly disable EndlessMethod.
        for (before, after) in [
            (
                "def some_method; body end",
                "def some_method; \n  body \nend",
            ),
            (
                "def link_to(name, url); {:name => name}; end",
                "def link_to(name, url); \n  {:name => name}; \nend",
            ),
            (
                "def @table.columns; super; end",
                "def @table.columns; \n  super; \nend",
            ),
            (
                "def foo() (do_something) end",
                "def foo() \n  (do_something) \nend",
            ),
            (
                "  def some_method; body end # Cmnt\n",
                "  # Cmnt\n  def some_method; \n    body \n  end \n",
            ),
            (
                "  def self.some_method() body end",
                "  def self.some_method() \n    body \n  end",
            ),
            (
                "  def some_method(arg) body end",
                "  def some_method(arg) \n    body \n  end",
            ),
            (
                "  def some_method arg; body end",
                "  def some_method arg; \n    body \n  end",
            ),
            (
                "  def some_method; b1; b2; end",
                "  def some_method; \n    b1; \n    b2; \n  end",
            ),
        ] {
            assert_correction(
                &SingleLineMethods {
                    endless: false,
                    ..SingleLineMethods::default()
                },
                before,
                after,
            );
        }
    }

    #[test]
    fn empty_methods_can_be_reported() {
        let cop = super::SingleLineMethods {
            allow_empty: false,
            ..super::SingleLineMethods::default()
        };
        assert_eq!(
            crate::pipeline::lint_str_with(&[&cop], "def foo; end\n").len(),
            1
        );
        crate::cops::testing::assert_correction(&cop, "def foo; end\n", "def foo; \nend\n");
        assert!(
            crate::pipeline::lint_str_with(
                &[&super::SingleLineMethods::default()],
                "def foo; end\n"
            )
            .is_empty()
        );
    }

    #[test]
    fn corrects_as_rubocop_does() {
        for (before, after) in [
            (
                "def f; 1; 2; end #!/usr/bin/ruby -n\nputs f\n",
                "#!/usr/bin/ruby -n\ndef f; \n  1; \n  2; \nend \nputs f\n",
            ),
            (
                "class A\n  private def f; 1; 2; end # b\nend\n",
                "class A\n  private # b\n          def f; \n            1; \n            2; \n          end \nend\n",
            ),
            ("def a; b 1, 2; end # c\n", "def a() = b(1, 2) # c\n"),
            ("def a; b << 1; end\n", "def a() = b.<<(1)\n"),
            ("def self.a b; @c = b; end\n", "def self.a(b) = @c = b\n"),
            ("def a; b ||= c d; end\n", "def a; \n  b ||= c d; \nend\n"),
            ("def a; b.c = 1, 2; end\n", "def a; \n  b.c = 1, 2; \nend\n"),
            ("def a; return 1; end\n", "def a; \n  return 1; \nend\n"),
            ("def a; b c:; end\n", "def a; \n  b c:; \nend\n"),
            ("def a(*) b(*); end\n", "def a(*) = b(*)\n"),
            (
                "def a; b c do d end; end\n",
                "def a; \n  b c do d end; \nend\n",
            ),
            ("def a; !b c; end\n", "def a; \n  !b c; \nend\n"),
            (
                "def a; b; rescue; c; end\n",
                "def a; \n  b; rescue; c; \nend\n",
            ),
            ("def a; b and c; end\n", "def a; \n  b and c; \nend\n"),
            (
                "private def a; super b; end\n",
                "private def a; \n          super b; \n        end\n",
            ),
            (
                "def a; b; c; end # frozen_string_literal: true\n",
                "# frozen_string_literal: true\ndef a; \n  b; \n  c; \nend \n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(
                    &super::SingleLineMethods::default(),
                    before
                ),
                after,
                "{before}"
            );
        }
    }
}
