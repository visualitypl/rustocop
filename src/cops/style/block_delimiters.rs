//! `Style/BlockDelimiters`, the `line_count_based` style: braces for blocks on
//! one line, `do`...`end` for longer ones.
//! The blocks of `allowed_methods` (`lambda`, `proc` and `it` by default; a
//! `->` literal is `lambda`, a `super` call is `super`) and of methods that
//! `allowed_patterns` match are left alone.

use std::ops::Range;

use regex::bytes::Regex;
use ruby_prism::{BlockNode, Node};

use crate::{
    cops::{
        Cop, NodeContext, ast,
        settings::{Kind, Setting, Values},
    },
    corrections::Edit,
    offense::{Correction, Offense},
    source::SourceFile,
};

pub struct BlockDelimiters {
    allowed_methods: Vec<String>,
    allowed_patterns: Vec<Regex>,
}

impl Default for BlockDelimiters {
    fn default() -> Self {
        BlockDelimiters {
            allowed_methods: vec!["lambda".into(), "proc".into(), "it".into()],
            allowed_patterns: Vec::new(),
        }
    }
}

impl BlockDelimiters {
    /// `allowed_method?(method_name) || matches_allowed_pattern?(method_name)`.
    fn allowed(&self, name: &[u8]) -> bool {
        self.allowed_methods.iter().any(|m| m.as_bytes() == name)
            || self.allowed_patterns.iter().any(|p| p.is_match(name))
    }
}

/// A block's delimiters and body, of a call's literal block or a `->`
/// lambda.
struct Delimited<'pr> {
    opening: Range<usize>,
    closing: Range<usize>,
    braces: bool,
    body: Option<Node<'pr>>,
}

impl Cop for BlockDelimiters {
    fn name(&self) -> &'static str {
        "Style/BlockDelimiters"
    }

    fn settings(&self) -> &'static [Setting] {
        const ALLOWED_METHODS: Setting = Setting {
            name: "allowed_methods",
            kind: Kind::Strings,
        };
        const ALLOWED_PATTERNS: Setting = Setting {
            name: "allowed_patterns",
            kind: Kind::Patterns,
        };
        &[ALLOWED_METHODS, ALLOWED_PATTERNS]
    }

    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(BlockDelimiters {
            allowed_methods: values
                .strings("allowed_methods")
                .map_or_else(|| self.allowed_methods.clone(), <[String]>::to_vec),
            allowed_patterns: values
                .patterns("allowed_patterns")
                .map_or_else(|| self.allowed_patterns.clone(), <[Regex]>::to_vec),
        }))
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
        let Some(block) = self.offending_block(node, cx.parent(), file) else {
            return;
        };
        if self.ignored_by_ancestors(node, cx.ancestors(), file) {
            return;
        }
        let multiline = block.braces;
        let (line, col) = file.line_col(block.opening.start);
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: if multiline {
                "Avoid using `{...}` for multi-line blocks."
            } else {
                "Prefer `{...}` over `do...end` for single-line blocks."
            }
            .into(),
            line,
            col,
            end_line: line,
            correction: cx
                .corrections_requested()
                .then(|| correction(node, &block, cx, file))
                .flatten(),
        });
    }
}

/// RuboCop's `autocorrect`.
fn correction(
    node: &Node<'_>,
    block: &Delimited<'_>,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
) -> Option<Correction> {
    let (opening, closing) = (block.opening.clone(), block.closing.clone());
    let edit = |range: std::ops::Range<usize>, text: &str| Edit::Replace(range, text.to_owned());
    let space = |at: usize| {
        file.bytes
            .get(at)
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'\x0b')
    };
    if !block.braces {
        // `correction_would_break_code?`: command arguments would take the braces.
        if node
            .as_call_node()
            .is_some_and(|call| call.arguments().is_some() && call.opening_loc().is_none())
            || node
                .as_super_node()
                .is_some_and(|call| call.arguments().is_some() && call.lparen_loc().is_none())
        {
            return None;
        }
        let mut edits = vec![edit(opening.clone(), "{"), edit(closing, "}")];
        if !space(opening.start + 2) {
            edits.push(Edit::After(opening, " ".into()));
        }
        return Correction::from_edits(file, edits);
    }
    // `loop_condition?`: a `do` in a loop condition starts the loop body.
    let mut child = node;
    for parent in cx.ancestors() {
        if matches!(parent, Node::BlockNode { .. } | Node::LambdaNode { .. }) {
            break;
        }
        let predicate = if let Some(n) = parent.as_while_node() {
            Some(n.predicate())
        } else {
            parent.as_until_node().map(|n| n.predicate())
        };
        if predicate.is_some_and(|p| {
            p.location().start_offset() == child.location().start_offset()
                && p.location().end_offset() == child.location().end_offset()
        }) {
            return None;
        }
        child = parent;
    }
    let mut edits = Vec::new();
    for brace in [&opening, &closing] {
        if brace.start == 0 || !space(brace.start - 1) {
            edits.push(Edit::Before(brace.clone(), " ".into()));
        }
    }
    if !space(opening.end) {
        edits.push(Edit::After(opening.clone(), " ".into()));
    }
    edits.push(edit(opening, "do"));
    let line = file.line_of(closing.start);
    edits.push(edit(closing, "end"));
    if let Some(comment) = file
        .comments()
        .iter()
        .find(|c| file.line_of(c.start) == line)
        .cloned()
    {
        // `move_comment_before_block`, the range ending the block's chain.
        let mut chain = node.location();
        let mut current = node;
        for parent in cx.ancestors() {
            match parent.as_call_node().and_then(|c| c.receiver()) {
                Some(receiver)
                    if receiver.location().start_offset() == current.location().start_offset()
                        && receiver.location().end_offset() == current.location().end_offset() =>
                {
                    chain = parent.location();
                    current = parent;
                }
                _ => break,
            }
        }
        let mut pre_end = comment.start;
        let chain_end = chain.end_offset();
        while pre_end > chain_end && file.bytes[pre_end - 1].is_ascii_whitespace() {
            pre_end -= 1;
        }
        let mut comment_end = comment.end;
        while matches!(file.bytes.get(comment_end), Some(b' ' | b'\t')) {
            comment_end += 1;
        }
        while file.bytes.get(comment_end) == Some(&b'\n') {
            comment_end += 1;
        }
        edits.push(edit(comment.start..comment_end, ""));
        edits.push(edit(pre_end..comment.start, ""));
        // A chain that goes on after the comment ends the range.
        let before = chain_end.min(pre_end)..chain_end.max(pre_end);
        edits.push(Edit::After(before, "\n".into()));
        let text = std::str::from_utf8(&file.bytes[comment.clone()]).ok()?;
        let start = node.location().start_offset();
        edits.push(Edit::Before(
            start..node.location().end_offset(),
            format!("{text}\n"),
        ));
    }
    Correction::from_edits(file, edits)
}

/// Follow the inverse of RuboCop's get_blocks traversal: only sends,
/// unbraced hashes and pairs are transparent. Encountering any enclosing
/// block starts a new candidate, since ignoring it ignores its whole subtree.
/// This is one ancestor pass, bounded by the pipeline's AST-depth budget;
/// there are no descendant walks or source scans per block.
impl BlockDelimiters {
    fn ignored_by_ancestors<'a, 'pr: 'a>(
        &self,
        node: &Node<'pr>,
        ancestors: impl Iterator<Item = &'a Node<'pr>>,
        file: &SourceFile,
    ) -> bool {
        let mut reachable_block = true;
        let mut child = node;
        let mut ancestors = ancestors.peekable();
        while let Some(parent) = ancestors.next() {
            // A block whose offense a directive disables is not ignored.
            if self
                .offending_block(parent, ancestors.peek().copied(), file)
                .is_some_and(|block| {
                    let line = file.line_of(block.opening.start);
                    file.cop_enabled_for_lines(self.name(), line, line)
                })
            {
                return true;
            }
            if reachable_block && child.as_arguments_node().is_some() && binding_sensitive(parent) {
                return true;
            }
            reachable_block = match parent {
                Node::CallNode { .. } => literal_block(parent).is_some() || reachable_block,
                Node::SuperNode { .. } | Node::ForwardingSuperNode { .. } => {
                    literal_block(parent).is_some()
                }
                Node::BlockNode { .. } | Node::LambdaNode { .. } => true,
                Node::ArgumentsNode { .. }
                | Node::KeywordHashNode { .. }
                | Node::AssocNode { .. } => reachable_block,
                _ => false,
            };
            child = parent;
        }
        false
    }
}

fn binding_sensitive(node: &Node<'_>) -> bool {
    if let Some(call) = node.as_call_node() {
        let name = call.name().as_slice();
        if call.closing_loc().is_some_and(|loc| loc.as_slice() == b")")
            || call.equal_loc().is_some()
            || (name.ends_with(b"=") && (!ast::is_operator_method(name) || name == b"[]="))
        {
            return false;
        }
        if ast::is_operator_method(name)
            && !call
                .block()
                .is_some_and(|block| block.as_block_argument_node().is_some())
            && let Some(args) = call.arguments()
            && args.arguments().len() == 1
            && let Some(arg) = args.arguments().first()
            && (literal_block(&arg).is_some_and(|block| {
                block.parameters().is_none_or(|params| {
                    params.as_numbered_parameters_node().is_none()
                        && params.as_it_parameters_node().is_none()
                })
            }) || arg.as_lambda_node().is_some())
        {
            return false;
        }
        true
    } else if let Some(call) = node.as_super_node() {
        call.lparen_loc().is_none()
    } else if let Some(call) = node.as_yield_node() {
        call.lparen_loc().is_none()
    } else {
        false
    }
}

impl BlockDelimiters {
    /// RuboCop counts from the opening delimiter, excluding a multiline receiver.
    fn offending_block<'pr>(
        &self,
        node: &Node<'pr>,
        parent: Option<&Node<'pr>>,
        file: &SourceFile,
    ) -> Option<Delimited<'pr>> {
        // The block's delimiters, body and `method_name`.
        let (block, name): (Delimited<'pr>, &[u8]) = if let Some(lambda) = node.as_lambda_node() {
            let (opening, closing) = (lambda.opening_loc(), lambda.closing_loc());
            (
                Delimited {
                    braces: opening.as_slice() == b"{",
                    opening: opening.start_offset()..opening.end_offset(),
                    closing: closing.start_offset()..closing.end_offset(),
                    body: lambda.body(),
                },
                b"lambda",
            )
        } else {
            let block = literal_block(node)?;
            let name = match node {
                Node::CallNode { .. } => node.as_call_node()?.name().as_slice(),
                _ => b"super",
            };
            let (opening, closing) = (block.opening_loc(), block.closing_loc());
            (
                Delimited {
                    braces: opening.as_slice() == b"{",
                    opening: opening.start_offset()..opening.end_offset(),
                    closing: closing.start_offset()..closing.end_offset(),
                    body: block.body(),
                },
                name,
            )
        };
        if self.allowed(name) {
            return None;
        }
        if parent.and_then(Node::as_for_node).is_some_and(|for_node| {
            for_node.collection().location().start_offset() == node.location().start_offset()
        }) {
            return None;
        }
        let multiline = file.line_of(block.opening.start) != file.line_of(block.closing.end - 1);
        if multiline != block.braces {
            return None;
        }
        if !block.braces && requires_do_end(block.body.as_ref()) {
            return None;
        }
        Some(block)
    }
}

/// Match upstream's modifier-rescue shape heuristic. Prism has a distinct
/// RescueModifierNode, but also represents `expr; rescue; fallback` as an
/// implicit Begin with the same RuboCop rescue shape. Keep its detection
/// (without attempting an unsafe delimiter-only correction).
fn requires_do_end(body: Option<&Node<'_>>) -> bool {
    let Some(body) = body.and_then(|body| body.as_begin_node()) else {
        return false;
    };
    if body.begin_keyword_loc().is_some() {
        return false;
    }
    if body.ensure_clause().is_some() {
        return true;
    }
    body.rescue_clause().is_some_and(|rescue| {
        body.statements().is_none()
            || body.else_clause().is_some()
            || rescue.subsequent().is_some()
            || !rescue.exceptions().is_empty()
            || rescue.reference().is_some()
    })
}

fn literal_block<'pr>(node: &Node<'pr>) -> Option<BlockNode<'pr>> {
    if let Some(call) = node.as_forwarding_super_node() {
        return call.block();
    }
    let block = if let Some(call) = node.as_call_node() {
        call.block()
    } else if let Some(call) = node.as_super_node() {
        call.block()
    } else {
        None
    }?;
    block.as_block_node()
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop's `spec/rubocop/cop/style/block_delimiters_spec.rb`
    //! (MIT License, Copyright (c) 2012-26 Bozhidar Batsov).

    use crate::{offense::Offense, pipeline::lint_str};

    fn offenses(source: &str) -> Vec<Offense> {
        let parsed = ruby_prism::parse(source.as_bytes());
        assert!(
            parsed.errors().next().is_none(),
            "invalid fixture: {source}"
        );
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Style/BlockDelimiters")
            .collect()
    }

    fn assert_offense(source: &str, line: u32, col: u32, multiline: bool) {
        let found = offenses(source);
        assert_eq!(found.len(), 1, "{source}: {found:?}");
        assert_eq!(
            (found[0].line, found[0].col, found[0].end_line),
            (line, col, line),
            "{source}"
        );
        assert_eq!(
            found[0].message,
            if multiline {
                "Avoid using `{...}` for multi-line blocks."
            } else {
                "Prefer `{...}` over `do...end` for single-line blocks."
            }
        );
        assert!(found[0].correction.is_none());
    }

    fn corrected(source: &str) -> String {
        let found = crate::pipeline::lint_str_with_corrections(
            &[&super::BlockDelimiters::default()],
            source,
        );
        assert!(!found.is_empty(), "expected offense: {source}");
        String::from_utf8(
            crate::corrections::apply(source.as_bytes(), &found)
                .unwrap()
                .bytes,
        )
        .unwrap()
    }

    fn assert_same_ast(before: &str, after: &str) {
        let a = ruby_prism::parse(before.as_bytes());
        let b = ruby_prism::parse(after.as_bytes());
        assert!(a.errors().next().is_none(), "{before}");
        assert!(b.errors().next().is_none(), "{after}");
        assert_eq!(
            crate::cops::ast::fingerprint_ignoring_grouping(&a.node(), before.as_bytes()),
            crate::cops::ast::fingerprint_ignoring_grouping(&b.node(), after.as_bytes()),
            "{before} => {after}"
        );
    }

    #[test]
    fn operator_arguments_retain_block_ownership() {
        for (before, after) in [
            (
                "a + items.map { |x|\n x\n}",
                "a + items.map do |x|\n x\nend",
            ),
            ("a + items.map {\n 1\n}", "a + items.map do\n 1\nend"),
        ] {
            assert_eq!(corrected(before), after);
            assert_same_ast(before, after);
        }
    }

    #[test]
    fn parameter_arity_control_flow_and_nested_captures_preserve_main_ast() {
        for body in ["return x", "break x", "next x", "[x, local]", "inner { x }"] {
            let before = format!("def f; each do |x; local| {body} end; end");
            let after = format!("def f; each {{ |x; local| {body} }}; end");
            assert_eq!(corrected(&before), after);
            assert_same_ast(&before, &after);
        }
        for (params, body) in [("", "_1"), ("", "it"), ("|it|", "it"), ("|x,y|", "[x,y]")] {
            let before =
                format!("x = 1\nouter do |y|\n inner {{ {params}\n [{body}, x, y]\n }}\nend");
            let after =
                format!("x = 1\nouter do |y|\n inner do {params}\n [{body}, x, y]\n end\nend");
            assert_eq!(corrected(&before), after);
            assert_same_ast(&before, &after);
        }
        for before in [
            "Proc.new { |x,y|\n [x,y]\n}",
            "proc {\n each do 1 end\n}",
            "->(x) { each do x end }",
        ] {
            let after = corrected(before);
            assert_ne!(before, after);
            assert_same_ast(before, &after);
        }
    }

    #[test]
    fn allows_fixed_method_names_lambdas_and_for_collections() {
        for name in ["lambda", "proc", "it"] {
            for receiver in ["", "Kernel.", "Other::Factory.", "obj&."] {
                for suffix in [" do |x| x end", " { |x|\n x\n}"] {
                    let source = format!("{receiver}{name}{suffix}");
                    assert!(offenses(&source).is_empty(), "{source}");
                }
            }
        }
        for source in [
            "->(x) do x end",
            "-> {\n _1\n}",
            "-> {\n it\n}",
            "for d in aa { |c|\n c\n} do\n f\nend",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
        assert_offense("for d in x do\n  each { |y|\n    y\n  }\nend", 2, 8, true);
        assert_offense("Proc.new { |x|\n x\n}", 1, 10, true);
        assert_offense("test_method {\n x\n}", 1, 13, true);
    }

    #[test]
    fn distinguishes_block_level_rescue_ensure_and_modifier_rescue() {
        for source in [
            "foo do rescue => e; bar end",
            "foo do rescue; bar end",
            "foo do bar ensure baz end",
            "foo do bar; rescue StandardError; baz end",
            "foo do bar; rescue => e; baz end",
            "foo do bar; rescue; baz; rescue; qux end",
            "foo do next unless bar; rescue StandardError; end",
            "foo do bar; rescue; baz; else; qux end",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
        for source in [
            "foo do bar rescue baz end",
            "foo do next unless bar rescue StandardError; end",
            "foo do bar; rescue; baz end",
            "foo do begin; bar; rescue; baz end end",
        ] {
            assert_offense(source, 1, 5, false);
        }
    }

    #[test]
    fn exempts_binding_sensitive_command_arguments_through_sends_and_keywords() {
        for body in ["|n|\n n", "\n _1", "\n it"] {
            let block = format!("items.map {{ {body}\n}}");
            for source in [
                format!("puts {block}"),
                format!("puts {block}, 1"),
                format!("puts [0] + {block}, 1"),
                format!("puts {block} + [0], 1"),
                format!("foo&.bar {block}"),
                format!("foo.bar {block}&.quux"),
                format!("foo bar + {block}.qux.quux"),
                format!("foo :bar, baz: '%s' % {block}.join(',')"),
                format!("def f; yield {block}; end"),
                format!("def f; super {block}; end"),
                format!("puts outer {{ {block}\n}}"),
            ] {
                assert!(offenses(&source).is_empty(), "{source}");
            }
        }
        assert!(offenses("cr.stubs client: mock {\n expects(:save)\n}").is_empty());
        assert!(offenses("a % items.map { |x|\n x\n}.join(',')").is_empty());
    }

    #[test]
    fn checks_parenthesized_arguments_explicit_containers_assignments_and_operators() {
        for (source, line, col) in [
            ("puts(items.map { |x|\n x\n})", 1, 16),
            ("puts (items.map { |x|\n x\n})", 1, 17),
            ("puts [items.map { |x|\n x\n}]", 1, 17),
            ("puts({ k: items.map { |x|\n x\n} })", 1, 21),
            ("puts k: [items.map { |x|\n x\n}]", 1, 20),
            ("x.y = items.map { |x|\n x\n}", 1, 17),
            ("x.y=(items.map { |x|\n x\n})", 1, 16),
            ("x[0] = items.map { |x|\n x\n}", 1, 18),
            ("def f; yield(items.map { |x|\n x\n}); end", 1, 24),
            ("def f; super(items.map { |x|\n x\n}); end", 1, 24),
            ("a + items.map { |x|\n x\n}", 1, 15),
            ("a + items.map {\n x\n}", 1, 15),
        ] {
            assert_offense(source, line, col, true);
        }
        // Upstream's operator exemption specifically tests block_type?, not
        // numblock/itblock; preserve that distinction at the fixed Ruby 3.4.
        assert!(offenses("a + items.map {\n _1\n}").is_empty());
        assert!(offenses("a + items.map {\n it\n}").is_empty());
        assert_offense("s.subspec 'Subspec' do |sp| end", 1, 21, false);
    }

    #[test]
    fn suppresses_nested_offenses_only_inside_ignored_or_offending_blocks() {
        assert_offense("block { foo {\n x\n} }.bar # comment", 1, 7, true);
        assert_offense("(0..3).each { |a| a.times {\n puts a\n}}", 1, 13, true);
        assert_offense("outer do\n inner {\n x\n }\nend", 2, 8, true);
        assert_offense("proc {\n inner {\n x\n }\n}", 2, 8, true);
        assert_offense("-> {\n inner {\n x\n }\n}", 2, 8, true);
        // A synthetic outer block also encloses its send receiver/arguments.
        assert_offense("inner {\n x\n}.outer {\n y\n}", 3, 9, true);
        assert!(offenses("puts outer {\n inner {\n x\n }\n}").is_empty());
    }

    #[test]
    fn control_flow_and_explicit_numbered_it_parameters_keep_the_same_policy() {
        for (body, params) in [
            ("return x", "|x|"),
            ("break x", "|x|"),
            ("next x", "|x|"),
            ("_1", ""),
            ("it", ""),
            ("it", "|it|"),
            ("x", "|x; local|"),
            ("", ""),
        ] {
            let single = format!("def f; each do {params} {body} end; end");
            assert_offense(&single, 1, 13, false);
            let multi = format!("each {{ {params}\n {body}\n}}");
            assert_offense(&multi, 1, 6, true);
        }
        assert_offense(
            "x = 1\nouter do |y|\n inner { |z|\n  x + y + z\n }\nend",
            3,
            8,
            true,
        );
        assert_offense("it = 1\na + items.map {\n it\n}", 2, 15, true);
        assert_offense("def f; super do x end; end", 1, 14, false);
        assert_offense("def f; super(1) {\n x\n}; end", 1, 17, true);
        for source in [
            "lambda do |x, y| x end",
            "proc do |x, y| x end",
            "->(x, y) do x end",
            "def f; puts super {\n inner {\n  x\n }\n}; end",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn comments_heredocs_literals_crlf_and_encoding_do_not_confuse_delimiters() {
        assert_offense(
            "# encoding: UTF-8\r\nitems.map { |x| # } do\r\n x\r\n} # comment\r\n",
            2,
            11,
            true,
        );
        assert_offense("map {\n puts <<~MSG\n } do end\nMSG\n}\n", 1, 5, true);
        assert_offense("map do puts <<~MSG end\n  data\nMSG\n", 1, 5, false);
        assert_offense("while foo { |x|\n x\n}\n bar\nend", 1, 11, true);
        assert_offense(
            "until (foo && baz.any? { |x|\n x\n})\n bar\nend",
            1,
            24,
            true,
        );
        assert_offense(
            "my_method { |x|\n x.foo } unless bar # comment",
            1,
            11,
            true,
        );
        for source in [
            "# each do x end\n'foo { bar }'",
            "puts <<~MSG\neach do x end\nMSG\n",
            "each do\n puts <<~MSG\n { }\nMSG\nend\n",
            "p 1\n__END__\neach do x end\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn ancestor_work_is_linear_in_sibling_count_and_bounded_by_depth() {
        use crate::{
            cops::{Cop, NodeContext},
            source::SourceFile,
        };
        use ruby_prism::Node;
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Probe(AtomicUsize);
        impl Cop for Probe {
            fn name(&self) -> &'static str {
                "Style/BlockDelimiters"
            }
            fn check_node<'pr>(
                &self,
                node: &Node<'pr>,
                cx: &NodeContext<'_, 'pr>,
                file: &SourceFile,
                _out: &mut Vec<Offense>,
            ) {
                let cop = super::BlockDelimiters::default();
                if cop.offending_block(node, cx.parent(), file).is_some() {
                    cop.ignored_by_ancestors(
                        node,
                        cx.ancestors().inspect(|_| {
                            self.0.fetch_add(1, Ordering::Relaxed);
                        }),
                        file,
                    );
                }
            }
        }
        let mut counts = Vec::new();
        for count in [100, 1000] {
            let source = "outer do\n inner {\n  x\n }\nend\n".repeat(count);
            let probe = Probe(AtomicUsize::new(0));
            assert!(crate::pipeline::lint_str_with(&[&probe], &source).is_empty());
            let steps = probe.0.load(Ordering::Relaxed);
            assert!(steps <= 64 * count);
            counts.push(steps);
            assert_eq!(offenses(&source).len(), count);
        }
        assert!(counts[0] > 0);
        assert_eq!(counts[1], 10 * counts[0]);
    }

    #[test]
    fn detects_line_count_style_at_opening_delimiter() {
        assert_offense("each do |x| end", 1, 6, false);
        assert_offense("  each { |x|\n  }", 1, 8, true);
        assert_offense("foo\n  .each do x end", 2, 9, false);
        assert_offense(
            "baz.map { |x|\nfoo(x) }.map { |x| x.quux } # comment",
            1,
            9,
            true,
        );
        for source in [
            "each { |x| }",
            "each do |x|\nend",
            "each {}",
            "foo do\nend.map(&:to_s)",
            "foo\n  .each { x }",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn allowed_methods_and_patterns_and_lambda_literals() {
        let found = |cop: &super::BlockDelimiters, source: &str| {
            crate::pipeline::lint_str_with(&[cop], source).len()
        };
        let none = super::BlockDelimiters {
            allowed_methods: Vec::new(),
            allowed_patterns: Vec::new(),
        };
        // `lambda`, `proc`, `it` and `->` are allowed by default.
        for source in [
            "lambda do |x| x end\n",
            "it do x end\n",
            "-> do x end\n",
            "f = -> {\n  x\n}\n",
        ] {
            assert_eq!(
                found(&super::BlockDelimiters::default(), source),
                0,
                "{source}"
            );
            assert_eq!(found(&none, source), 1, "{source}");
        }
        crate::cops::testing::assert_correction(
            &none,
            "f = -> {\n  x\n}\n",
            "f = -> do\n  x\nend\n",
        );
        crate::cops::testing::assert_correction(&none, "-> do x end\n", "-> { x }\n");
        let pattern = super::BlockDelimiters {
            allowed_methods: Vec::new(),
            allowed_patterns: vec![regex::bytes::Regex::new("^ma").unwrap()],
        };
        assert_eq!(found(&pattern, "map do |x| x end\n"), 0);
        assert_eq!(found(&pattern, "each do |x| x end\n"), 1);
    }
}
