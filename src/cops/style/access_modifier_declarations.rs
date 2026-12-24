//! `Style/AccessModifierDeclarations` — the `group` style (RuboCop's default;
//! its `inline` style is not offered); unsafe correction. A modifier applied
//! to symbols, to an `attr...` call or to an `alias_method` call is accepted
//! while `allow_modifiers_on_symbols`, `allow_modifiers_on_attrs` or
//! `allow_modifiers_on_alias_method` (all true by default) says so.

use crate::{
    cops::{
        Cop, NodeContext, ast,
        node_comments::{comments_of, range_with_comments},
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;

/// The `AllowModifiersOn...` flags, inverted so that the defaults are false.
#[derive(Clone, Copy, Default)]
pub struct AccessModifierDeclarations {
    no_symbols: bool,
    no_attrs: bool,
    no_alias_method: bool,
}
impl Cop for AccessModifierDeclarations {
    fn name(&self) -> &'static str {
        "Style/AccessModifierDeclarations"
    }
    fn settings(&self) -> &'static [Setting] {
        const fn flag(name: &'static str) -> Setting {
            Setting {
                name,
                kind: Kind::Flag,
            }
        }
        const SETTINGS: &[Setting] = &[
            flag("allow_modifiers_on_symbols"),
            flag("allow_modifiers_on_attrs"),
            flag("allow_modifiers_on_alias_method"),
        ];
        SETTINGS
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        let off = |name, own: bool| values.flag(name).map_or(own, |allow| !allow);
        Some(Box::new(AccessModifierDeclarations {
            no_symbols: off("allow_modifiers_on_symbols", self.no_symbols),
            no_attrs: off("allow_modifiers_on_attrs", self.no_attrs),
            no_alias_method: off("allow_modifiers_on_alias_method", self.no_alias_method),
        }))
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
        // Process sibling groups once, not a suffix scan for every modifier.
        // Singleton Statements and all argument lists are transparent in
        // RuboCop's AST. Class-like nodes own their singleton bodies; direct
        // single-statement if/block bodies have an exempt parent.
        let children: Vec<_> = if let Some(statements) = node.as_statements_node() {
            if statements.body().len() == 1
                && cx.parent().is_some_and(|parent| {
                    matches!(
                        parent,
                        Node::ClassNode { .. }
                            | Node::ModuleNode { .. }
                            | Node::SingletonClassNode { .. }
                            | Node::BlockNode { .. }
                            | Node::LambdaNode { .. }
                            | Node::IfNode { .. }
                            | Node::UnlessNode { .. }
                            | Node::ElseNode { .. }
                    )
                })
            {
                return;
            }
            if !super::method_call_with_args_parentheses::macro_scope(node, cx) {
                return;
            }
            statements.body().iter().collect()
        } else if let Some(class) = node.as_class_node() {
            class
                .superclass()
                .into_iter()
                .chain(singleton_body(class.body()))
                .collect()
        } else if let Some(module) = node.as_module_node() {
            singleton_body(module.body()).into_iter().collect()
        } else if let Some(class) = node.as_singleton_class_node() {
            std::iter::once(class.expression())
                .chain(singleton_body(class.body()))
                .collect()
        } else if super::method_call_with_args_parentheses::class_constructor(node) {
            let call = node.as_call_node().unwrap();
            call.receiver()
                .into_iter()
                .chain(ast::call_arguments(&call))
                .collect()
        } else {
            return;
        };
        // `node.each_ancestor(:class, :module, :sclass).first`'s `end`.
        let scope_end = std::iter::once(node)
            .chain(cx.ancestors())
            .find_map(|n| match n {
                Node::ClassNode { .. } => Some(n.as_class_node().unwrap().end_keyword_loc()),
                Node::ModuleNode { .. } => Some(n.as_module_node().unwrap().end_keyword_loc()),
                Node::SingletonClassNode { .. } => {
                    Some(n.as_singleton_class_node().unwrap().end_keyword_loc())
                }
                _ => None,
            })
            .map(|end| end.start_offset());
        let fix = cx.corrections_requested().then(|| Fix {
            scope_end,
            root: cx.ancestors().next_back().unwrap_or(node),
        });
        // A sole top-level statement has no parser parent, and upstream then
        // accepts a modifier of symbols.
        let orphan = node
            .as_statements_node()
            .is_some_and(|s| s.body().len() == 1)
            && cx.parent().is_some_and(|p| p.as_program_node().is_some());
        check_group(*self, &children, orphan, file, fix, out);
    }
}

/// `access_modifier_with_symbol?`: symbols, or one splat of a `%i` array, a
/// constant or a call.
fn symbol_arguments(args: &[Node<'_>]) -> bool {
    match args {
        [splat] if splat.as_splat_node().is_some() => splat
            .as_splat_node()
            .unwrap()
            .expression()
            .is_some_and(|e| {
                matches!(
                    e,
                    Node::ConstantReadNode { .. } | Node::ConstantPathNode { .. }
                ) || e.as_call_node().is_some_and(|c| !c.is_safe_navigation())
                    || e.as_array_node().is_some_and(|a| {
                        a.opening_loc().is_some_and(|o| {
                            o.as_slice().starts_with(b"%i") || o.as_slice().starts_with(b"%I")
                        })
                    })
            }),
        _ => !args.is_empty() && args.iter().all(|arg| arg.as_symbol_node().is_some()),
    }
}

impl AccessModifierDeclarations {
    /// `allowed?` for a modifier with arguments: a dynamic method list, or
    /// symbols, an `attr...` call or an `alias_method` call while allowed.
    fn allowed(&self, args: &[Node<'_>]) -> bool {
        let symbols = symbol_arguments(args);
        // Anonymous `*` is forwarded_restarg upstream, not a dynamic list splat.
        if !symbols
            && args.iter().any(|arg| {
                arg.as_splat_node()
                    .is_some_and(|splat| splat.expression().is_some())
            })
        {
            return true;
        }
        if symbols {
            return !self.no_symbols;
        }
        let [arg] = args else { return false };
        arg.as_call_node().is_some_and(|call| {
            call.receiver().is_none()
                && !call.is_safe_navigation()
                && match call.name().as_slice() {
                    b"attr" | b"attr_reader" | b"attr_writer" | b"attr_accessor" => {
                        !self.no_attrs && !ast::call_arguments(&call).is_empty()
                    }
                    b"alias_method" => {
                        !self.no_alias_method && ast::call_arguments(&call).len() == 2
                    }
                    _ => false,
                }
                && !call.block().is_some_and(|b| b.as_block_node().is_some())
        })
    }
}

/// `find_corresponding_def_nodes`: for symbols, the sibling `def`s of those
/// names, when there is one for each; otherwise the first argument.
fn corresponding<'a, 'pr>(children: &'a [Node<'pr>], args: &'a [Node<'pr>]) -> Vec<&'a Node<'pr>> {
    if !symbol_arguments(args) {
        return vec![&args[0]];
    }
    let names: Vec<Vec<u8>> = args
        .iter()
        .filter_map(|a| a.as_symbol_node().map(|s| s.unescaped().to_vec()))
        .collect();
    let defs: Vec<&Node<'pr>> = children
        .iter()
        .filter(|c| {
            c.as_def_node().is_some_and(|d| {
                d.receiver().is_none() && names.iter().any(|n| n == d.name().as_slice())
            })
        })
        .collect();
    if defs.len() == names.len() {
        defs
    } else {
        Vec::new()
    }
}

fn singleton_body(body: Option<Node<'_>>) -> Option<Node<'_>> {
    let statements = body?.as_statements_node()?;
    (statements.body().len() == 1)
        .then(|| statements.body().iter().next())
        .flatten()
}

#[derive(Clone, Copy)]
struct Fix<'a, 'pr> {
    scope_end: Option<usize>,
    root: &'a Node<'pr>,
}
type Edits = Vec<(std::ops::Range<usize>, String)>;

/// Returns the number of direct siblings examined, for bounded-work tests.
fn check_group(
    cop: AccessModifierDeclarations,
    children: &[Node<'_>],
    orphan: bool,
    file: &SourceFile,
    fix: Option<Fix<'_, '_>>,
    out: &mut Vec<Offense>,
) -> usize {
    let mut seen = [false; 4];
    let mut visited = 0;
    let first_offense = out.len();
    let mut all_edits = Vec::new();
    let mut merged = 0;
    let utf8 = fix.is_some() && std::str::from_utf8(&file.bytes).is_ok();
    for child in children.iter().rev() {
        visited += 1;
        let Some(call) = child.as_call_node() else {
            continue;
        };
        let Some(index) = [
            b"private".as_slice(),
            b"protected",
            b"public",
            b"module_function",
        ]
        .iter()
        .position(|name| *name == call.name().as_slice()) else {
            continue;
        };
        if call.receiver().is_some() || call.block().is_some_and(|b| b.as_block_node().is_some()) {
            continue;
        }
        let args = ast::call_arguments(&call);
        if args.is_empty() || cop.allowed(&args) || (orphan && symbol_arguments(&args)) {
            continue;
        }
        // `right_siblings_same_inline_method?`: a later modifier of the same
        // name that names its definitions takes the offense.
        let definitions = corresponding(children, &args);
        let blocked = seen[index];
        seen[index] |= !definitions.is_empty();
        if blocked {
            continue;
        }
        let edits = fix
            .filter(|_| !definitions.is_empty())
            .map(|fix| correction(children, child, &call, &definitions, fix, file));
        let (line, col) = file.line_col(call.message_loc().unwrap().start_offset());
        let mut correction = None;
        if let Some(edits) = edits {
            if utf8 {
                correction = Correction::from_edits(&file.bytes, edits.clone());
            }
            // The `end` is on a line that goes: RuboCop raises, and reports
            // nothing.
            if utf8 && correction.is_none() {
                continue;
            }
            if file.cop_enabled_for_lines(cop.name(), line, line) {
                all_edits.extend(edits);
                merged += 1;
            }
        }
        out.push(Offense {
            cop: cop.name(),
            severity: cop.severity(),
            message: format!(
                "`{}` should not be inlined in method definitions.",
                String::from_utf8_lossy(call.name().as_slice())
            ),
            line,
            col,
            end_line: line,
            correction,
        });
    }
    // RuboCop merges the corrections of one pass. Several that go before the
    // same `end` overlap here, so each offense gets all of them; what is moved
    // last comes first, which is the order of this loop.
    let (removals, mut all_edits): (Edits, Edits) =
        all_edits.into_iter().partition(|(_, text)| text.is_empty());
    let removals = removals.into_iter().map(|(range, _)| range).collect();
    all_edits.extend(super::correction::deletions(removals));
    if merged > 1
        && let Some(all) = Correction::from_edits(&file.bytes, all_edits)
    {
        for offense in &mut out[first_offense..] {
            offense.correction = offense.correction.take().map(|_| all.clone());
        }
    }
    visited
}

/// Upstream's `autocorrect_group_style`: the source of the definitions, after
/// the comments of the modifier, goes after a bare modifier of the same name, or before the
/// `end` of the enclosing class-like scope; else the call is replaced.
fn correction(
    children: &[Node<'_>],
    child: &Node<'_>,
    call: &ruby_prism::CallNode<'_>,
    definitions: &[&Node<'_>],
    fix: Fix<'_, '_>,
    file: &SourceFile,
) -> Edits {
    let text = |n: &Node<'_>| String::from_utf8_lossy(n.location().as_slice()).into_owned();
    let name = String::from_utf8_lossy(call.name().as_slice()).into_owned();
    let source = comments_of(fix.root, child, file)
        .iter()
        .map(|c| String::from_utf8_lossy(&file.bytes[c.clone()]).into_owned())
        .chain(definitions.iter().map(|d| text(d)))
        .collect::<Vec<_>>()
        .join("\n");
    let bare = children.iter().find_map(|sibling| {
        let other = sibling.as_call_node()?;
        (other.name().as_slice() == call.name().as_slice()
            && ast::call_arguments(&other).is_empty())
        .then(|| sibling.location().end_offset())
    });
    let insertion = match (bare, fix.scope_end) {
        (Some(at), _) => (at..at, format!("\n\n{source}")),
        (None, Some(at)) => (at..at, format!("{name}\n\n{source}\n")),
        (None, None) => {
            let whole = child.location();
            return vec![(
                whole.start_offset()..whole.end_offset(),
                format!("{name}\n\n{source}"),
            )];
        }
    };
    // `range_with_comments_and_lines` of the definitions and of the call.
    let removed = definitions.iter().copied().chain([child]).map(|node| {
        super::correction::whole_lines(file, range_with_comments(fix.root, node, file))
    });
    std::iter::once(insertion)
        .chain(super::correction::deletions(removed.collect()))
        .collect()
}

/// Parser's leading comments of a statement: the comments on lines of their
/// own before it, with only whitespace between. Returns the new start.
pub(super) fn leading_comments(
    mut start: usize,
    file: &SourceFile,
) -> (usize, Vec<std::ops::Range<usize>>) {
    let comments = file.comments();
    let mut found = Vec::new();
    let mut index = comments.partition_point(|c| c.end <= start);
    while let Some(comment) = index.checked_sub(1).map(|i| &comments[i]) {
        let own_line = file.bytes[file.line_start(file.line_of(comment.start))..comment.start]
            .iter()
            .all(|b| matches!(b, b' ' | b'\t'));
        if !own_line
            || !file.bytes[comment.end..start]
                .iter()
                .all(u8::is_ascii_whitespace)
        {
            break;
        }
        start = comment.start;
        found.push(comment.start..comment.end);
        index -= 1;
    }
    found.reverse();
    (start, found)
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's
    //! `spec/rubocop/cop/style/access_modifier_declarations_spec.rb`
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).
    use crate::{offense::Offense, pipeline::lint_str};

    const MODIFIERS: [&str; 4] = ["private", "protected", "public", "module_function"];
    fn offenses(source: &str) -> Vec<Offense> {
        let parsed = ruby_prism::parse(source.as_bytes());
        assert!(
            parsed.errors().next().is_none(),
            "invalid fixture: {source}"
        );
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Style/AccessModifierDeclarations")
            .collect()
    }
    fn assert_positions(source: &str, modifier: &str, positions: &[(u32, u32)]) {
        let found = offenses(source);
        assert_eq!(
            found.iter().map(|o| (o.line, o.col)).collect::<Vec<_>>(),
            positions,
            "{source}"
        );
        for offense in found {
            assert_eq!(offense.end_line, offense.line);
            assert_eq!(
                offense.message,
                format!("`{modifier}` should not be inlined in method definitions.")
            );
            assert!(offense.correction.is_none());
        }
    }
    #[test]
    fn accepts_group_symbols_dynamic_lists_attrs_and_aliases() {
        for modifier in MODIFIERS {
            for form in [
                "",
                " # hey",
                " :bar",
                " :bar, :baz",
                " *%i[bar baz]",
                " *%I[bar #{name}]",
                " *METHOD_NAMES",
                " *bar",
                "(*names)",
                "(*[:bar, :baz])",
                "(:bar, *names)",
                " attr_reader :foo",
                " attr_writer :bar, :baz",
                " attr_accessor :foo",
                " attr :qux",
                " alias_method :bar, :foo",
            ] {
                let source = format!("class Foo\n  names = []\n  {modifier}{form}\nend\n");
                assert_positions(&source, modifier, &[]);
            }
        }
    }
    #[test]
    fn anonymous_rest_forwarding_is_not_a_dynamic_method_list() {
        for modifier in MODIFIERS {
            for argument in ["*", ":foo, *"] {
                let source = format!("def f(*); Class.new({modifier}({argument})); end");
                assert_positions(&source, modifier, &[(1, 21)]);
            }
            for argument in ["*names", ":foo, *names", "*, *names"] {
                let source =
                    format!("def f(*); names = []; Class.new({modifier}({argument})); end");
                assert_positions(&source, modifier, &[]);
            }
        }
    }
    #[test]
    fn respects_direct_if_block_and_receiver_exemptions() {
        for modifier in MODIFIERS {
            for source in [
                format!("class Foo; bar(key: {modifier}); end"),
                format!("module M; methods.each {{ |method| {modifier}(method) }}; end"),
                format!("module M; methods.each {{ {modifier}(_1) }}; end"),
                format!("module M; methods.each {{ {modifier}(it) }}; end"),
                format!("class Foo; {modifier} name if condition; end"),
                format!("class Foo; if condition; {modifier} name; end; end"),
                format!("class Foo; unless condition; {modifier} name; end; end"),
                format!("class Foo; condition ? {modifier}(name) : other; end"),
                format!("class Foo; self.{modifier}(name); end"),
                format!("class Foo; Other&.{modifier}(name); end"),
                format!("{modifier}(name) {{ body }}"),
                "private_class_method def self.foo; end".to_string(),
                format!("def f; {modifier} name; end"),
                format!("# {modifier} def foo; end\n\"{modifier} def foo; end\""),
                format!("def {modifier}(name); name; end"),
            ] {
                assert_positions(&source, modifier, &[]);
            }
        }
    }
    #[test]
    fn reports_only_last_groupable_same_modifier_sibling() {
        for modifier in MODIFIERS {
            let source = format!(
                "class Test\n  {modifier} def foo; end\n  {modifier} def bar; end\n  def baz; end\n  QUX = ['qux']\nend\n"
            );
            assert_positions(&source, modifier, &[(3, 3)]);
            // A different visibility declaration, allowed attr/symbol, or
            // conditional does not reset or join upstream's sibling group.
            let source = format!(
                "class Test\n  {modifier} def foo; end\n  public\n  {modifier} :foo\n  {modifier} attr_reader :x\n  {modifier} name if condition\n  {modifier} def bar; end\nend\n"
            );
            assert_positions(&source, modifier, &[(7, 3)]);
            let source = format!(
                "class One\n  {modifier} def foo; end\nend\nclass Two\n  {modifier} def foo; end\nend\n"
            );
            assert_positions(&source, modifier, &[(2, 3), (5, 3)]);
        }
        let source = "module M\n  private def first; end\n  protected def second; end\n  public def third; end\n  private def fourth; end\n  module_function def fifth; end\nend\n";
        let found = offenses(source);
        assert_eq!(found.len(), 4);
        for (offense, (line, modifier)) in found.iter().zip([
            (3, "protected"),
            (4, "public"),
            (5, "private"),
            (6, "module_function"),
        ]) {
            assert_eq!(
                (offense.line, offense.col, offense.end_line),
                (line, 3, line)
            );
            assert_eq!(
                offense.message,
                format!("`{modifier}` should not be inlined in method definitions.")
            );
        }
    }
    #[test]
    fn detects_singleton_endless_and_visibility_scopes() {
        for modifier in MODIFIERS {
            for definition in [
                "def foo; end",
                "def self.foo; end",
                "def Other.foo; end",
                "def foo = 1",
                "def self.foo = 1",
            ] {
                for opening in [
                    "class Foo",
                    "class Foo < Parent",
                    "module Foo",
                    "class << self",
                    "class Outer::Foo",
                ] {
                    let source = format!("{opening}\n  {modifier} {definition}\nend\n");
                    assert_positions(&source, modifier, &[(2, 3)]);
                }
            }
            // Explicit grouping, and multi-statement conditional/block bodies,
            // have a begin parent rather than the exempt if/block parent.
            for source in [
                format!("class Foo\n  if condition\n    nil\n    {modifier} name\n  end\nend\n"),
                format!("class Foo\n  factory do\n    nil\n    {modifier} name\n  end\nend\n"),
                format!("class Foo\n  -> do\n    nil\n    {modifier} name\n  end\nend\n"),
            ] {
                assert_positions(&source, modifier, &[(4, 5)]);
            }
            assert_positions(
                &format!("class Foo\n  begin\n    {modifier} name\n  end\nend"),
                modifier,
                &[(3, 5)],
            );
            assert_positions(
                &format!("class Foo\n  factory {{ ({modifier} name) }}\nend"),
                modifier,
                &[(2, 14)],
            );
            for source in [
                format!("class Foo; while condition; nil; {modifier} name; end; end"),
                format!("class Foo; begin; {modifier} name; rescue; nil; end; end"),
                format!("class Foo; begin; nil; ensure; {modifier} name; end; end"),
                format!("class Foo; result = ({modifier} name); end"),
                format!("class Foo; consume({modifier} name); end"),
                format!("class Foo; case value; when 1; nil; {modifier} name; end; end"),
                format!("class Foo; if {modifier}(name); nil; end; end"),
            ] {
                assert_positions(&source, modifier, &[]);
            }
        }
    }
    #[test]
    fn constructors_and_class_children_have_shared_siblings() {
        assert_positions(
            "Class.new(private(name), private(other))",
            "private",
            &[(1, 26)],
        );
        assert_positions(
            "class C < private(name)\n  private(other)\nend",
            "private",
            &[(2, 3)],
        );
        assert_positions(
            "class << private(name)\n  private(other)\nend",
            "private",
            &[(2, 3)],
        );
        for constructor in ["Class.new", "::Module.new", "Struct.new", "::Data.define"] {
            let source = format!("def outer\n  {constructor}(private(name))\nend");
            assert_positions(&source, "private", &[(2, (constructor.len() + 4) as u32)]);
            let source = format!(
                "def outer\n  {constructor} do\n    nil\n    private def foo; end\n  end\nend"
            );
            assert_positions(&source, "private", &[(4, 5)]);
        }
        for constructor in ["Other::Class.new", "klass.new", "Class&.new"] {
            let source = format!(
                "def outer\n  {constructor} do\n    nil\n    private def foo; end\n  end\nend"
            );
            assert_positions(&source, "private", &[]);
        }
    }
    #[test]
    fn exact_argument_shapes_do_not_overextend_exemptions() {
        for modifier in MODIFIERS {
            for argument in [
                "name",
                "\"foo\"",
                "attr_reader",
                "attr_accessor()",
                "Other.attr_reader(:x)",
                "self.attr_writer(:x)",
                "alias_method(:x)",
                "alias_method(:x, :y, :z)",
                "Other.alias_method(:x, :y)",
                "attr_reader(:x) { body }",
                "&block",
                "**names",
                ":foo, name",
                "attr_reader(:x), :foo",
                ":\"#{name}\"",
            ] {
                let source = format!("class Foo\n  {modifier}({argument})\nend\n");
                assert_positions(&source, modifier, &[(2, 3)]);
            }
            // Block-pass is an argument; literal blocks instead exempt the send.
            assert_positions(
                &format!("{modifier}(attr_reader(:x, &block))"),
                modifier,
                &[],
            );
            assert_positions(
                &format!("{modifier}(attr_reader(:x), &block)"),
                modifier,
                &[(1, 1)],
            );
        }
    }
    #[test]
    fn comments_documentation_and_conditionals_keep_group_boundaries() {
        let source = "class Test\n  private name if condition\n  # Docs for foo.\n  private def foo\n    # Body comment.\n  end # trailing\n  private other if condition\nend\n";
        assert_positions(source, "private", &[(4, 3)]);
        let source = "class Test\n  private def foo; end\n  # Docs for bar.\n  private def bar; end # trailing\n  private\n  # Docs stay on baz.\n  def baz; end\nend\n";
        assert_positions(source, "private", &[(4, 3)]);
        assert_positions(
            "class TestOne\n  private\nend\nclass TestTwo\n  private def foo; end\nend\nclass TestThree\n  private def foo; end\nend\n",
            "private",
            &[(5, 3), (8, 3)],
        );
    }
    #[test]
    fn unsafe_group_corrections_move_definitions_after_a_bare_modifier() {
        use crate::cops::testing::fix_until_stable;
        for modifier in MODIFIERS {
            for (source, fixed) in [
                (
                    format!("{modifier} def foo; end\n"),
                    format!("{modifier}\n\ndef foo; end\n"),
                ),
                (
                    format!(
                        "class Foo\n  {modifier} def foo; end\n  {modifier} def bar; end\nend\n"
                    ),
                    format!("class Foo\n{modifier}\n\ndef foo; end\n\ndef bar; end\nend\n"),
                ),
                (
                    format!("class << self\n  # docs\n  {modifier} def foo = __LINE__\nend\n"),
                    format!("class << self\n{modifier}\n\n# docs\ndef foo = __LINE__\nend\n"),
                ),
            ] {
                assert_eq!(
                    fix_until_stable(&super::AccessModifierDeclarations::default(), &source),
                    fixed,
                    "{source}"
                );
            }
        }
        assert!(!crate::cops::Cop::safe_fixes(
            &super::AccessModifierDeclarations::default()
        ));
        assert!(crate::cops::Cop::unsafe_fixes(
            &super::AccessModifierDeclarations::default()
        ));
    }
    #[test]
    fn flat_sibling_work_is_linear_without_cross_scope_grouping() {
        let source = format!("{}private(name)\n", "private(other)\n".repeat(4000));
        let parsed = ruby_prism::parse(source.as_bytes());
        let children: Vec<_> = parsed
            .node()
            .as_program_node()
            .unwrap()
            .statements()
            .body()
            .iter()
            .collect();
        let file = crate::source::SourceFile::new("x.rb".into(), source.as_bytes().to_vec());
        let mut found = Vec::new();
        assert_eq!(
            super::check_group(
                super::AccessModifierDeclarations::default(),
                &children,
                false,
                &file,
                None,
                &mut found
            ),
            4001
        );
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (4001, 1));
        assert_positions(&source, "private", &[(4001, 1)]);
    }
    #[test]
    fn flags_inline_definitions_in_class_and_at_top_level() {
        for modifier in MODIFIERS {
            assert_positions(
                &format!("class Test\n  {modifier} def foo; end\nend\n"),
                modifier,
                &[(2, 3)],
            );
            assert_positions(&format!("{modifier} def foo; end\n"), modifier, &[(1, 1)]);
        }
    }

    #[test]
    fn allowances_can_be_turned_off() {
        let strict = super::AccessModifierDeclarations {
            no_symbols: true,
            no_attrs: true,
            no_alias_method: true,
        };
        let found = |cop: super::AccessModifierDeclarations, source: &str| {
            crate::pipeline::lint_str_with(&[&cop], source).len()
        };
        for source in [
            "class A\n  def foo; end\n  private :foo\nend\n",
            "class A\n  private attr_reader :foo\nend\n",
            "class A\n  private alias_method :a, :b\nend\n",
        ] {
            assert_eq!(
                found(super::AccessModifierDeclarations::default(), source),
                0,
                "{source}"
            );
            assert_eq!(found(strict, source), 1, "{source}");
        }
        crate::cops::testing::assert_correction(
            &strict,
            "class A\n  def foo; end\n  private :foo\nend\n",
            "class A\nprivate\n\ndef foo; end\nend\n",
        );
    }

    #[test]
    fn corrects_as_rubocop_does() {
        for (before, after) in [
            (
                "class A\n  private def a; end\n  # b\n  protected def b; end # c\nend\n",
                "class A\nprotected\n\n# b\ndef b; end\nprivate\n\ndef a; end\nend\n",
            ),
            (
                "class A; private def a; end; end\n",
                "class A; private def a; end; end\n",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(
                    &super::AccessModifierDeclarations::default(),
                    before
                ),
                after,
                "{before}"
            );
        }
    }
}
