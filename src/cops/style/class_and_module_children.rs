//! `Style/ClassAndModuleChildren`: `nested` (the default) flags a compact
//! `class Foo::Bar`, `compact` a class or module whose body is a single class
//! or module. `enforced_style_for_classes` and `enforced_style_for_modules`
//! override the style for one kind. Both corrections are unsafe.

use ruby_prism::Node;

use crate::{
    cops::{
        Cop, NodeContext, ast,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Style {
    #[default]
    Nested,
    Compact,
}

impl Style {
    fn parse(name: &str) -> Self {
        if name == "compact" {
            Self::Compact
        } else {
            Self::Nested
        }
    }
}

const NESTED_MSG: &str = "Use nested module/class definitions instead of compact style.";
const COMPACT_MSG: &str = "Use compact module/class definition instead of nested style.";

#[derive(Clone, Copy, Default)]
pub struct ClassAndModuleChildren {
    style: Style,
    /// `EnforcedStyleForClasses` and `EnforcedStyleForModules`; unset is
    /// `style`.
    classes: Option<Style>,
    modules: Option<Style>,
}

impl Cop for ClassAndModuleChildren {
    fn name(&self) -> &'static str {
        "Style/ClassAndModuleChildren"
    }
    fn settings(&self) -> &'static [Setting] {
        const STYLES: Kind = Kind::Choice(&["nested", "compact"]);
        const SETTINGS: &[Setting] = &[
            Setting {
                name: "enforced_style",
                kind: STYLES,
            },
            Setting {
                name: "enforced_style_for_classes",
                kind: STYLES,
            },
            Setting {
                name: "enforced_style_for_modules",
                kind: STYLES,
            },
        ];
        SETTINGS
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(ClassAndModuleChildren {
            style: values
                .choice("enforced_style")
                .map_or(self.style, Style::parse),
            classes: values
                .choice("enforced_style_for_classes")
                .map(Style::parse)
                .or(self.classes),
            modules: values
                .choice("enforced_style_for_modules")
                .map(Style::parse)
                .or(self.modules),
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
        if !matches!(node, Node::ClassNode { .. } | Node::ModuleNode { .. }) {
            return;
        }
        let ancestors: Vec<&Node<'pr>> = cx.ancestors().collect();
        let Some(identifier) = self.checked_identifier(node, &ancestors) else {
            return;
        };
        let root = || ancestors.last().copied().unwrap_or(node);
        let (message, correction) = match self.style_for(node) {
            Style::Nested => {
                // `compact_node_name?`.
                let Some(path) = identifier.as_constant_path_node() else {
                    return;
                };
                (
                    NESTED_MSG,
                    cx.corrections_requested()
                        .then(|| self.nest_definition(node, &path, cx, file))
                        .flatten(),
                )
            }
            Style::Compact => {
                let Some(inner) = compact_child(node) else {
                    return;
                };
                (
                    COMPACT_MSG,
                    cx.corrections_requested()
                        .then(|| self.compact_definition(node, &inner, &ancestors, file, root()))
                        .flatten(),
                )
            }
        };
        let location = identifier.location();
        let (line, col) = file.line_col(location.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: message.into(),
            line,
            col,
            end_line: file.last_line_of(location),
            correction,
        });
    }
}

impl ClassAndModuleChildren {
    /// `style_for_kind`.
    fn style_for(&self, node: &Node<'_>) -> Style {
        if node.as_class_node().is_some() {
            self.classes.unwrap_or(self.style)
        } else {
            self.modules.unwrap_or(self.style)
        }
    }

    /// The identifier of a class or module that `on_class`/`on_module` and
    /// `check_style` go on to check: not a class with a superclass unless
    /// classes are nested, a constant namespace without a leading `::`, and
    /// no class or module as the parser parent.
    fn checked_identifier<'pr>(
        &self,
        node: &Node<'pr>,
        ancestors: &[&Node<'pr>],
    ) -> Option<Node<'pr>> {
        let identifier = if let Some(class) = node.as_class_node() {
            if class.superclass().is_some() && self.style_for(node) != Style::Nested {
                return None;
            }
            class.constant_path()
        } else {
            node.as_module_node()?.constant_path()
        };
        if let Some(path) = identifier.as_constant_path_node() {
            // ::Foo alone has no namespace to split. ::Foo::Bar does.
            let mut namespace = path.parent()?;
            // Only constant namespaces qualify, never dynamic expression::Foo.
            loop {
                if namespace.as_constant_read_node().is_some() {
                    break;
                }
                let path = namespace.as_constant_path_node()?;
                let Some(parent) = path.parent() else {
                    break;
                };
                namespace = parent;
            }
        } else if identifier.as_constant_read_node().is_none() {
            return None;
        }
        // Parser omits a single-expression StatementsNode. Multiple statements
        // form a :begin parent, so merely having a class/module ancestor does
        // NOT exempt the definition (e.g. after include/private/another class).
        let parent = ancestors.iter().find(|ancestor| {
            !ancestor
                .as_statements_node()
                .is_some_and(|statements| statements.body().len() == 1)
        });
        if parent.is_some_and(|parent| {
            matches!(parent, Node::ClassNode { .. } | Node::ModuleNode { .. })
        }) {
            return None;
        }
        Some(identifier)
    }

    /// Whether the compact correction of `node` runs, so that RuboCop's
    /// `ignore_node` skips the corrections of definitions inside it.
    fn compacts<'pr>(&self, node: &Node<'pr>, ancestors: &[&Node<'pr>]) -> bool {
        self.style_for(node) == Style::Compact
            && self.checked_identifier(node, ancestors).is_some()
            && compact_child(node).is_some_and(|inner| self.style_for(&inner) != Style::Nested)
            && !self.inside_compacted(ancestors)
    }

    fn inside_compacted(&self, ancestors: &[&Node<'_>]) -> bool {
        ancestors.iter().enumerate().any(|(i, ancestor)| {
            matches!(ancestor, Node::ClassNode { .. } | Node::ModuleNode { .. })
                && self.compacts(ancestor, &ancestors[i + 1..])
        })
    }

    /// Upstream's `nest_definition`: the keyword becomes the namespace's
    /// (`class` when the previous sibling defines it as one, else `module`),
    /// the last `::` starts a nested definition, and a second `end` closes it.
    /// Nothing is corrected when that kind is to be compact.
    fn nest_definition(
        &self,
        node: &Node<'_>,
        path: &ruby_prism::ConstantPathNode<'_>,
        cx: &NodeContext<'_, '_>,
        file: &SourceFile,
    ) -> Option<Correction> {
        let (keyword, end) = match node.as_class_node() {
            Some(class) => (class.class_keyword_loc(), class.end_keyword_loc()),
            None => {
                let module = node.as_module_node()?;
                (module.module_keyword_loc(), module.end_keyword_loc())
            }
        };
        let namespace = path.parent()?;
        let class = left_sibling_defines_class(node, &namespace, cx, file);
        let namespace_style = if class {
            self.classes.unwrap_or(self.style)
        } else {
            self.modules.unwrap_or(self.style)
        };
        if namespace_style == Style::Compact {
            return None;
        }
        let namespace_keyword = if class { "class" } else { "module" };
        let start = node.location().start_offset();
        let leading = leading_spaces(file, start);
        let column = |offset: usize| file.line_col(offset).1 as usize - 1;
        // indentation(node) + leading_spaces(node), as upstream computes it.
        let padding = format!("{}  {leading}", " ".repeat(column(start)));
        let end_padding = padding.replacen(&" ".repeat(column(end.start_offset())), "", 1);
        let span = |l: &ruby_prism::Location<'_>| l.start_offset()..l.end_offset();
        Correction::from_edits(
            &file.bytes,
            vec![
                (span(&keyword), namespace_keyword.to_owned()),
                (
                    span(&path.delimiter_loc()),
                    format!(
                        "\n{padding}{} ",
                        String::from_utf8_lossy(keyword.as_slice())
                    ),
                ),
                (span(&end), format!("{end_padding}end\n{leading}end")),
            ],
        )
    }

    /// Upstream's `compact_definition`: the outer header and the inner one
    /// become `kind Outer::Inner` (after the comments that belong to the
    /// inner definition), the inner `end` goes, and the inner body moves
    /// left when it is indented past one step from the outer definition.
    fn compact_definition(
        &self,
        node: &Node<'_>,
        inner: &Node<'_>,
        ancestors: &[&Node<'_>],
        file: &SourceFile,
        root: &Node<'_>,
    ) -> Option<Correction> {
        if self.style_for(inner) == Style::Nested || self.inside_compacted(ancestors) {
            return None;
        }
        let outer = Definition::new(node)?;
        let inner_definition = Definition::new(inner)?;
        let mut name = const_name(&outer.identifier, file);
        name.push_str("::");
        name.push_str(&const_name(&inner_definition.identifier, file));
        let kind = if inner.as_class_node().is_some() {
            "class"
        } else {
            "module"
        };
        let mut replacement = String::new();
        for comment in inner_comments(&outer, inner, &inner_definition, file) {
            replacement.push_str(&String::from_utf8_lossy(&file.bytes[comment]));
            replacement.push('\n');
        }
        replacement.push_str(&format!("{kind} {name}"));
        let inner_identifier = inner_definition.identifier.location();
        let mut edits = vec![
            (
                outer.keyword.start..inner_identifier.end_offset(),
                replacement,
            ),
            (remove_end(file, inner, &inner_definition), String::new()),
        ];
        edits.extend(unindent(node, &inner_definition, file, root));
        Correction::from_edits(&file.bytes, edits)
    }
}

/// The class or module that is the whole body of `node`, if it is one.
fn compact_child<'pr>(node: &Node<'pr>) -> Option<Node<'pr>> {
    let body = match node {
        Node::ClassNode { .. } => node.as_class_node()?.body(),
        _ => node.as_module_node()?.body(),
    }?;
    let statements = body.as_statements_node()?;
    let mut list = statements.body().iter();
    let only = list.next()?;
    (list.next().is_none() && matches!(only, Node::ClassNode { .. } | Node::ModuleNode { .. }))
        .then_some(only)
}

/// The parts of a class or module definition the compact correction uses.
struct Definition<'pr> {
    keyword: std::ops::Range<usize>,
    identifier: Node<'pr>,
    /// The superclass, if any.
    superclass: Option<Node<'pr>>,
    body: Option<Node<'pr>>,
    end: std::ops::Range<usize>,
}

impl<'pr> Definition<'pr> {
    fn new(node: &Node<'pr>) -> Option<Self> {
        let span = |l: ruby_prism::Location<'_>| l.start_offset()..l.end_offset();
        if let Some(class) = node.as_class_node() {
            Some(Definition {
                keyword: span(class.class_keyword_loc()),
                identifier: class.constant_path(),
                superclass: class.superclass(),
                body: class.body(),
                end: span(class.end_keyword_loc()),
            })
        } else {
            let module = node.as_module_node()?;
            Some(Definition {
                keyword: span(module.module_keyword_loc()),
                identifier: module.constant_path(),
                superclass: None,
                body: module.body(),
                end: span(module.end_keyword_loc()),
            })
        }
    }
}

/// `const_name`: the constant's segments joined by `::`, without a leading
/// `::`; a dynamic namespace reads as empty.
fn const_name(node: &Node<'_>, file: &SourceFile) -> String {
    if let Some(path) = node.as_constant_path_node() {
        let name = String::from_utf8_lossy(path.name_loc().as_slice()).into_owned();
        match path.parent() {
            None => name,
            Some(parent)
                if parent.as_constant_read_node().is_some()
                    || parent.as_constant_path_node().is_some() =>
            {
                format!("{}::{name}", const_name(&parent, file))
            }
            Some(_) => format!("::{name}"),
        }
    } else {
        String::from_utf8_lossy(node.location().as_slice()).into_owned()
    }
}

/// `processed_source.ast_with_comments[node.body]`: the comments that
/// Parser's associator gives the inner definition: those after the outer
/// header's line before it, those after its own last statement (or header)
/// inside it, and those after its `end` on that line.
fn inner_comments(
    outer: &Definition<'_>,
    inner: &Node<'_>,
    definition: &Definition<'_>,
    file: &SourceFile,
) -> Vec<std::ops::Range<usize>> {
    let outer_header = file.last_line_of(outer.identifier.location());
    let inner_start = inner.location().start_offset();
    let inner_end = inner.location().end_offset();
    let header = definition
        .superclass
        .as_ref()
        .map_or_else(|| definition.identifier.location(), Node::location);
    let last_content = definition.body.as_ref().map_or_else(
        || file.last_line_of(header),
        |b| file.last_line_of(b.location()),
    );
    let inner_last = file.line_of(inner_end.saturating_sub(1).max(inner_start));
    file.comments()
        .iter()
        .filter(|c| {
            let line = file.line_of(c.start);
            (line > outer_header && c.end <= inner_start)
                || (line > last_content && c.start >= inner_start && c.end <= inner_end)
                || (line == inner_last && c.start >= inner_end)
        })
        .cloned()
        .collect()
}

/// `leading_spaces`: the whitespace that starts the line of `offset`.
fn leading_spaces(file: &SourceFile, offset: usize) -> String {
    let start = file.line_start(file.line_of(offset));
    file.bytes[start..]
        .iter()
        .take_while(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | b'\x0b'))
        .map(|&b| b as char)
        .collect()
}

/// Upstream's `remove_end` of the inner definition: back over the spaces and
/// one `;` before a same-line `end`, or the indentation of the inner header
/// before an `end` on its own line, through the newline after it.
fn remove_end(
    file: &SourceFile,
    inner: &Node<'_>,
    definition: &Definition<'_>,
) -> std::ops::Range<usize> {
    let end = definition.end.clone();
    let identifier = definition.identifier.location().start_offset();
    if file.line_of(identifier) == file.line_of(end.start) {
        let mut start = end.start;
        while start > 0 && file.bytes[start - 1] == b' ' {
            start -= 1;
        }
        if start > 0 && file.bytes[start - 1] == b';' {
            start -= 1;
        }
        return start..end.end;
    }
    let leading = leading_spaces(file, inner.location().start_offset()).len();
    let start = end.start.saturating_sub(leading);
    let adjustment = usize::from(file.bytes.get(start) != Some(&b';'));
    start..(end.end + adjustment).min(file.bytes.len())
}

/// Upstream's `unindent`: the lines between the inner header and `end` move
/// left by how far the inner body's line is indented past one step (2, a tab
/// counting 2) from the outer definition's line. As AlignmentCorrector does,
/// a line loses the columns only when it starts with that much blank, and
/// nothing moves inside a string or across a `=begin` comment.
fn unindent(
    node: &Node<'_>,
    definition: &Definition<'_>,
    file: &SourceFile,
    root: &Node<'_>,
) -> Vec<(std::ops::Range<usize>, String)> {
    let Some(body) = &definition.body else {
        return Vec::new();
    };
    let size =
        |spaces: String| -> i64 { spaces.chars().map(|c| if c == '\t' { 2 } else { 1 }).sum() };
    let delta = size(leading_spaces(file, node.location().start_offset())) + 2
        - size(leading_spaces(file, body.location().start_offset()));
    if delta >= 0 {
        return Vec::new();
    }
    let first = file.line_of(definition.identifier.location().start_offset()) + 1;
    let last = file.line_of(definition.end.start) - 1;
    if first > last {
        return Vec::new();
    }
    let (start, end) = (
        file.line_start(first),
        file.line_start(last) + file.line_text(last).len(),
    );
    if file
        .comments()
        .iter()
        .any(|c| c.start >= start && c.end <= end && file.bytes[c.clone()].starts_with(b"=begin"))
    {
        return Vec::new();
    }
    let remove = delta.unsigned_abs() as usize;
    let mut edits = Vec::new();
    for line in first..=last {
        let line_start = file.line_start(line);
        if file.bytes.get(line_start) != Some(&b' ') {
            continue;
        }
        let range = line_start..line_start + remove;
        if range.end > file.bytes.len()
            || !file.bytes[range.clone()]
                .iter()
                .all(|b| matches!(b, b' ' | b'\t'))
            || file.literal_interior_at(root, line_start)
            || file.overlaps_literal(root, &range)
        {
            continue;
        }
        edits.push((range, String::new()));
    }
    edits
}

/// `heuristic_namespace_keyword`: whether the left sibling statement holds a
/// `class` definition of the namespace.
fn left_sibling_defines_class(
    node: &Node<'_>,
    namespace: &Node<'_>,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
) -> bool {
    use crate::cops::walk::{NodeVisitor, walk};
    let Some(statements) = cx
        .parent()
        .and_then(|p| p.as_statements_node())
        .filter(|s| s.body().len() > 1)
    else {
        return false;
    };
    let body: Vec<_> = statements.body().iter().collect();
    let Some(index) = body
        .iter()
        .position(|n| n.location().start_offset() == node.location().start_offset())
    else {
        return false;
    };
    let Some(left) = index.checked_sub(1).map(|i| &body[i]) else {
        return false;
    };
    struct Finder<'a, 'b> {
        namespace: &'a Node<'b>,
        file: &'a SourceFile,
        found: bool,
    }
    impl<'pr> NodeVisitor<'pr> for Finder<'_, '_> {
        fn enter(&mut self, node: Node<'pr>) {
            if let Some(class) = node.as_class_node() {
                self.found |= ast::fingerprint_for_detection(&class.constant_path(), self.file)
                    == ast::fingerprint_for_detection(self.namespace, self.file);
            }
        }
    }
    let mut finder = Finder {
        namespace,
        file,
        found: false,
    };
    walk(&mut finder, left);
    finder.found
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's
    //! `spec/rubocop/cop/style/class_and_module_children_spec.rb`.
    //! MIT License, Copyright (c) 2012-26 Bozhidar Batsov.

    use super::*;
    use crate::pipeline::lint_str;

    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Style/ClassAndModuleChildren")
            .collect()
    }

    fn assert_offense(source: &str, line: u32, col: u32, end_line: u32) {
        let found = offenses(source);
        assert_eq!(found.len(), 1, "{source}");
        let offense = &found[0];
        assert_eq!(
            (offense.line, offense.col, offense.end_line),
            (line, col, end_line),
            "{source}"
        );
        assert_eq!(
            offense.message,
            "Use nested module/class definitions instead of compact style."
        );
        assert!(offense.correction.is_none());
    }

    #[test]
    fn flags_compact_class_and_module_names() {
        for (source, line, col) in [
            ("class FooClass::BarClass\nend\n", 1, 7),
            (
                "class FooClass\nend\n\nclass FooClass::BarClass\nend\n",
                4,
                7,
            ),
            (
                "module FooClass\nend\n\nclass FooClass::BarClass\nend\n",
                4,
                7,
            ),
            ("class FooClass::BarClass < Super\nend\n", 1, 7),
            ("module FooModule::BarModule\nend\n", 1, 8),
            ("class Foo::Bar\n  class Baz\n  end\nend\n", 1, 7),
            ("module Foo::Bar\n  module Baz\n  end\nend\n", 1, 8),
            (
                "# top comment\nclass Foo::Bar # describe Foo::Bar\nend\n",
                2,
                7,
            ),
            ("class ::FooClass::BarClass\nend\n", 1, 7),
            ("module ::Foo::Bar::Baz\nend\n", 1, 8),
            ("X =\nclass FooClass::BarClass\nend\n", 2, 7),
        ] {
            assert_offense(source, line, col, line);
        }
    }

    #[test]
    fn parent_exemption_is_immediate_not_lexically_enclosing() {
        for prefix in [
            "include M",
            "extend M",
            "private",
            "X = 1",
            "class Other; end",
        ] {
            for outer in ["class Z", "module Z"] {
                assert_offense(
                    &format!("{outer}\n  {prefix}\n  class X::Y\n  end\nend\n"),
                    3,
                    9,
                    3,
                );
                assert_offense(
                    &format!("{outer}\n  class X::Y\n  end\n  {prefix}\nend\n"),
                    2,
                    9,
                    2,
                );
            }
        }
        for (source, line, col) in [
            ("class << self\n  class X::Y\n  end\nend\n", 2, 9),
            (
                "module Z\n  class << self\n    module X::Y\n    end\n  end\nend\n",
                3,
                12,
            ),
            (
                "module Z\n  begin\n    class X::Y\n    end\n  end\nend\n",
                3,
                11,
            ),
            (
                "module Z\n  if condition\n    class X::Y\n    end\n  end\nend\n",
                3,
                11,
            ),
            (
                "module Z\n  wrap do\n    class X::Y\n    end\n  end\nend\n",
                3,
                11,
            ),
            ("module Z\n  X = class X::Y\n  end\nend\n", 2, 13),
        ] {
            assert_offense(source, line, col, line);
        }
        let reopened = offenses("class X::Y\nend\nclass X::Y\nend\n");
        assert_eq!(reopened.len(), 2);
        assert_eq!((reopened[0].line, reopened[0].col), (1, 7));
        assert_eq!((reopened[1].line, reopened[1].col), (3, 7));
        // Comments and empty semicolons do not create another AST statement.
        assert!(offenses("module Z\n  # comment\n  ;class X::Y\n  end\nend\n").is_empty());
        assert!(
            offenses("module Z\n  module X::Y\n    class A::B\n    end\n  end\nend\n").is_empty()
        );
    }

    #[test]
    fn multiline_names_report_only_the_name_range() {
        assert_offense("class Foo::\n  Bar < Parent::Base\n  value\nend\n", 1, 7, 2);
        assert_offense("module ::Foo::\n  Bar\nend\n", 1, 8, 2);
    }

    #[test]
    fn work_is_bounded_by_header_size_and_immediate_parent() {
        // Many sibling headers: no root walk, sibling scan, or namespace index.
        let source =
            "module Outer\n".to_owned() + &"  class A::B::C::D; end\n".repeat(500) + "end\n";
        let found = offenses(&source);
        assert_eq!(found.len(), 500);
        assert_eq!((found[0].line, found[0].col), (2, 9));
        assert_eq!((found[499].line, found[499].col), (501, 9));
        assert!(found.iter().all(|o| o.correction.is_none()));
    }

    #[test]
    fn accepts_nested_root_only_and_dynamic_namespaces() {
        for source in [
            "class FooClass\n  class BarClass\n  end\nend\nmodule FooModule\n  module BarModule\n  end\nend\n",
            "class ::Foo\nend\n",
            "module ::Foo\nend\n",
            "class self.class::Foo\nend\n",
            "module self.class::Foo\nend\n",
            "class self.class::Foo::Bar\nend\n",
            "module self.class::Foo::Bar\nend\n",
            "class FooClass\n  class BarClass\n  end\nend\nclass BazClass < FooClass::BarClass\nend\n",
            "module Z\n  module X::Y\n  end\nend\n",
            "class Z\n  module X::Y\n  end\nend\n",
            "class Z\n  class X::Y < Base\n  end\nend\n",
            "class (Foo)::Bar; end",
            "module namespace::Foo::Bar; end",
            "class << Foo::Bar; end",
            "# class Foo::Bar\ntext = 'module X::Y'\nFoo::Bar\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    fn styled(cop: ClassAndModuleChildren, source: &str) -> Vec<(u32, u32, String)> {
        crate::pipeline::lint_str_with(&[&cop], source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    fn fixed(cop: ClassAndModuleChildren, source: &str) -> String {
        let offenses = crate::cops::testing::correction_offenses(&cop, source);
        let applied = crate::corrections::apply(source.as_bytes(), &offenses).unwrap();
        String::from_utf8(applied.bytes).unwrap()
    }

    const COMPACT: ClassAndModuleChildren = ClassAndModuleChildren {
        style: Style::Compact,
        classes: None,
        modules: None,
    };

    #[test]
    fn compact_style_flags_a_lone_nested_child() {
        let source = "module Foo\n  # Bar\n  class Bar\n    def x\n    end\n  end\nend\n";
        assert_eq!(styled(COMPACT, source), [(1, 8, COMPACT_MSG.into())]);
        assert_eq!(
            fixed(COMPACT, source),
            "# Bar\nclass Foo::Bar\n  def x\n  end\nend\n"
        );
        // More than one child, a superclass or a compact name are accepted.
        assert_eq!(
            styled(COMPACT, "module Foo\n  class Bar; end\n  X = 1\nend\n"),
            []
        );
        assert_eq!(
            styled(COMPACT, "class Foo < Base\n  class Bar; end\nend\n"),
            []
        );
        assert_eq!(styled(COMPACT, "class Foo::Bar\nend\n"), []);
        // A one-line inner definition loses its `end`.
        assert_eq!(
            fixed(COMPACT, "module A\n   class B; c; end\nend\n"),
            "class A::B; c\nend\n"
        );
    }

    #[test]
    fn kind_styles_override_the_style() {
        let cop = ClassAndModuleChildren {
            style: Style::Compact,
            classes: Some(Style::Nested),
            modules: None,
        };
        // Classes nested, modules compact.
        assert_eq!(
            styled(cop, "class Foo::Bar\nend\n"),
            [(1, 7, NESTED_MSG.into())]
        );
        assert_eq!(
            styled(cop, "module Foo\n  module Bar\n  end\nend\n"),
            [(1, 8, COMPACT_MSG.into())]
        );
        // A module whose only child is a nested-style class is flagged but not
        // corrected.
        let source = "module Foo\n  class Bar\n  end\nend\n";
        assert_eq!(styled(cop, source).len(), 1);
        assert_eq!(fixed(cop, source), source);
    }
}
