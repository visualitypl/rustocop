//! `Style/SymbolProc` — `&:method` for single-call blocks, except for the
//! `allowed_methods` and `allowed_patterns` the block is passed to, calls
//! with arguments (`allow_methods_with_arguments`) and blocks with comments
//! (`allow_comments`).
use crate::{
    cops::{
        Cop, NodeContext, ast,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use regex::bytes::Regex;
use ruby_prism::Node;
pub struct SymbolProc {
    allowed_methods: Vec<String>,
    allowed_patterns: Vec<Regex>,
    allow_methods_with_arguments: bool,
    allow_comments: bool,
}
impl Default for SymbolProc {
    fn default() -> Self {
        SymbolProc {
            allowed_methods: vec!["define_method".to_owned()],
            allowed_patterns: Vec::new(),
            allow_methods_with_arguments: false,
            allow_comments: false,
        }
    }
}
impl Cop for SymbolProc {
    fn name(&self) -> &'static str {
        "Style/SymbolProc"
    }
    fn settings(&self) -> &'static [Setting] {
        const SETTINGS: [Setting; 4] = [
            Setting {
                name: "allowed_methods",
                kind: Kind::Strings,
            },
            Setting {
                name: "allowed_patterns",
                kind: Kind::Patterns,
            },
            Setting {
                name: "allow_methods_with_arguments",
                kind: Kind::Flag,
            },
            Setting {
                name: "allow_comments",
                kind: Kind::Flag,
            },
        ];
        &SETTINGS
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(SymbolProc {
            allowed_methods: values
                .strings("allowed_methods")
                .map_or_else(|| self.allowed_methods.clone(), <[String]>::to_vec),
            allowed_patterns: values
                .patterns("allowed_patterns")
                .map_or_else(|| self.allowed_patterns.clone(), <[Regex]>::to_vec),
            allow_methods_with_arguments: values
                .flag("allow_methods_with_arguments")
                .unwrap_or(self.allow_methods_with_arguments),
            allow_comments: values.flag("allow_comments").unwrap_or(self.allow_comments),
        }))
    }
    fn unsafe_fixes(&self) -> bool {
        true
    }
    /// Upstream's Style/InverseMethods lists this cop as
    /// autocorrect-incompatible and runs first.
    fn autocorrect_deferred_to(&self) -> &'static [&'static str] {
        &["Style/InverseMethods"]
    }
    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        // The dispatch's method name, whether it has arguments, and where the
        // parser's block node starts (at its call).
        let (params, body, start, dispatch, literal, arguments, parser_start) =
            if let Some(block) = node.as_block_node() {
                let Some(parent) = cx.parent() else { return };
                let (name, arguments) = if let Some(call) = parent.as_call_node() {
                    // Active Support: not a `lambda`, `proc` or `Proc.new`
                    // (`(send (const {nil? cbase} :Proc) :new)`) block.
                    if file.active_support_extensions()
                        && (matches!(call.name().as_slice(), b"lambda" | b"proc")
                            || (call.name().as_slice() == b"new"
                                && !call.is_safe_navigation()
                                && call.arguments().is_none()
                                && call.receiver().is_some_and(|r| {
                                    r.as_constant_read_node()
                                        .is_some_and(|c| c.name().as_slice() == b"Proc")
                                        || r.as_constant_path_node().is_some_and(|c| {
                                            c.parent().is_none()
                                                && c.name().is_some_and(|n| n.as_slice() == b"Proc")
                                        })
                                })))
                    {
                        return;
                    }
                    if call.receiver().is_some_and(|r| {
                        (r.as_hash_node().is_some()
                            && matches!(call.name().as_slice(), b"select" | b"reject"))
                            || (r.as_array_node().is_some()
                                && matches!(call.name().as_slice(), b"min" | b"max"))
                    }) {
                        return;
                    }
                    (
                        String::from_utf8_lossy(call.name().as_slice()).into_owned(),
                        call.arguments().is_some(),
                    )
                } else if let Some(call) = parent.as_super_node() {
                    ("super".to_owned(), call.arguments().is_some())
                } else if parent.as_forwarding_super_node().is_some() {
                    ("super".to_owned(), false)
                } else {
                    return;
                };
                (
                    block.parameters(),
                    block.body(),
                    block.opening_loc().start_offset(),
                    name,
                    false,
                    arguments,
                    parent.location().start_offset(),
                )
            } else if let Some(lambda) = node.as_lambda_node() {
                // Active Support: a lambda literal's dispatch is `lambda`.
                if file.active_support_extensions() {
                    return;
                }
                (
                    lambda.parameters(),
                    lambda.body(),
                    node.location().start_offset(),
                    "lambda".to_owned(),
                    true,
                    false,
                    node.location().start_offset(),
                )
            } else {
                return;
            };
        // `allowed_method_name?` and `allow_if_method_has_argument?`.
        if self.allowed_methods.contains(&dispatch)
            || self
                .allowed_patterns
                .iter()
                .any(|p| p.is_match(dispatch.as_bytes()))
            || (self.allow_methods_with_arguments && arguments)
        {
            return;
        }
        let Some([param]) = parameter_names::<1>(params, false) else {
            return;
        };
        let Some(call) = single_body(body).and_then(|n| n.as_call_node()) else {
            return;
        };
        if call.is_safe_navigation()
            || call.block().is_some()
            || !ast::call_arguments(&call).is_empty()
            || !call.receiver().is_some_and(|r| local(&r, param))
            || (literal && super::lambda::in_pattern(node, cx))
        {
            return;
        }
        let method = String::from_utf8_lossy(call.name().as_slice());
        let (line, col) = file.line_col(start);
        let end_line = file.last_line_of(node.location());
        // `allow_comments?`: a comment from the block's first line up to its
        // closing line, unless it is a directive that disables this cop.
        if self.allow_comments {
            let lines = file.line_of(parser_start)..end_line;
            if file.has_comment_in_lines(lines.clone())
                && !file.comments_contain_disables(self.name(), lines)
            {
                return;
            }
        }
        let message = if literal {
            let original = if line == end_line {
                format!("`{}`", String::from_utf8_lossy(node.location().as_slice()))
            } else {
                "a lambda literal with a block".to_owned()
            };
            format!("Use `lambda(&:{method})` instead of {original}.")
        } else {
            format!("Pass `&:{method}` as an argument to `{dispatch}` instead of a block.")
        };
        let correction = cx
            .corrections_requested()
            .then(|| correction(node, cx, &method, file))
            .flatten();
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message,
            line,
            col,
            end_line,
            correction,
        });
    }
}

/// Upstream's `autocorrect`: `(&:method)` for the block, appended to the
/// arguments when there are any; a lambda literal becomes `lambda(&:method)`.
fn correction(
    node: &Node<'_>,
    cx: &NodeContext<'_, '_>,
    method: &str,
    file: &SourceFile,
) -> Option<Correction> {
    let Some(block) = node.as_block_node() else {
        return Some(Correction {
            range: node.location().start_offset()..node.location().end_offset(),
            replacement: format!("lambda(&:{method})"),
        });
    };
    let parent = cx.parent()?;
    let (arguments, opening) = if let Some(call) = parent.as_call_node() {
        (call.arguments(), call.opening_loc())
    } else if let Some(call) = parent.as_super_node() {
        (call.arguments(), call.lparen_loc())
    } else {
        (None, None)
    };
    let last = arguments.and_then(|a| a.arguments().iter().last());
    // block_range_with_space
    let mut start = match (&last, opening) {
        (None, Some(open)) => open.start_offset(),
        _ => block.opening_loc().start_offset(),
    };
    let bytes = &file.bytes;
    while start > 0 && matches!(bytes[start - 1], b' ' | b'\t') {
        start -= 1;
    }
    while start > 0 && bytes[start - 1] == b'\n' {
        start -= 1;
    }
    let block_range = start..block.closing_loc().end_offset();
    let Some(last) = last else {
        return Some(Correction {
            range: block_range,
            replacement: format!("(&:{method})"),
        });
    };
    // autocorrect_with_args: after the last argument and a comma right after it.
    let mut end = last.location().end_offset();
    if bytes.get(end) == Some(&b',') {
        end += 1;
    }
    let comma = if bytes[..end].ends_with(b",") {
        ""
    } else {
        ","
    };
    Correction::from_edits(
        bytes,
        vec![
            (end..end, format!("{comma} &:{method}")),
            (block_range, String::new()),
        ],
    )
}

// Shared with TallyMethod. These match fixed-depth block shapes, not variable
// liveness: Prism has already resolved binding and numbered/implicit parameters.
pub(super) fn single_body(node: Option<Node<'_>>) -> Option<Node<'_>> {
    let statements = node?.as_statements_node()?;
    if statements.body().len() != 1 {
        return None;
    }
    statements.body().iter().next()
}
pub(super) fn local(node: &Node<'_>, name: &[u8]) -> bool {
    node.as_local_variable_read_node()
        .is_some_and(|n| n.name().as_slice() == name)
        || (name == b"it" && node.as_it_local_variable_read_node().is_some())
}
pub(super) fn parameter_names<'pr, const N: usize>(
    node: Option<Node<'pr>>,
    trailing_comma: bool,
) -> Option<[&'pr [u8]; N]> {
    let node = node?;
    let mut names = [b"".as_slice(); N];
    if let Some(p) = node.as_numbered_parameters_node() {
        if usize::from(p.maximum()) != N || N > 2 {
            return None;
        }
        names.copy_from_slice(&[b"_1".as_slice(), b"_2".as_slice()][..N]);
        return Some(names);
    }
    if node.as_it_parameters_node().is_some() {
        if N != 1 {
            return None;
        }
        names[0] = b"it";
        return Some(names);
    }
    let block = node.as_block_parameters_node()?;
    if !block.locals().is_empty() {
        return None;
    }
    let p = block.parameters()?;
    if p.requireds().len() != N
        || !p.optionals().is_empty()
        || !p.posts().is_empty()
        || !p.keywords().is_empty()
        || p.keyword_rest().is_some()
        || p.block().is_some()
        || p.rest()
            .is_some_and(|r| !trailing_comma || r.as_implicit_rest_node().is_none())
    {
        return None;
    }
    for (i, parameter) in p.requireds().iter().enumerate() {
        names[i] = parameter.as_required_parameter_node()?.name().as_slice();
    }
    // The pinned SymbolProc also treats a comma in header trivia as
    // destructuring. Only scan accepted required-parameter headers: defaults
    // containing nested blocks must not cause overlapping source scans.
    if !trailing_comma && block.location().as_slice().contains(&b',') {
        return None;
    }
    Some(names)
}

#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop symbol_proc_spec.rb (MIT, (c) 2012-26 Bozhidar Batsov).
    use crate::{offense::Offense, pipeline::lint_str};
    fn offenses(s: &str) -> Vec<Offense> {
        lint_str(s)
            .into_iter()
            .filter(|o| o.cop == "Style/SymbolProc")
            .collect()
    }
    #[test]
    fn parameterless_dispatch_reports_block_and_never_corrects() {
        for (s, line, col, end, method, dispatch) in [
            ("coll.map { |e| e.upcase }", 1, 10, 1, "upcase", "map"),
            ("coll&.map { |e| e.upcase }", 1, 11, 1, "upcase", "map"),
            ("method(one, 2) { |x| x.test }", 1, 16, 1, "test", "method"),
            ("super { |x| x.test }", 1, 7, 1, "test", "super"),
            ("super(one, 2) { |x| x.test }", 1, 15, 1, "test", "super"),
            ("something.map { |x| -x }", 1, 15, 1, "-@", "map"),
            (
                "something do |e| # comment\n  e.upcase # comment\nend",
                1,
                11,
                3,
                "upcase",
                "something",
            ),
        ] {
            let o = offenses(s);
            assert_eq!(o.len(), 1, "{s}");
            assert_eq!(
                (o[0].line, o[0].col, o[0].end_line),
                (line, col, end),
                "{s}"
            );
            assert_eq!(
                o[0].message,
                format!("Pass `&:{method}` as an argument to `{dispatch}` instead of a block.")
            );
            assert!(o[0].correction.is_none());
        }
    }
    #[test]
    fn lambdas_and_procs_with_active_support_extensions() {
        use crate::cops::testing::{active_support, offenses_in};
        let config = active_support();
        let cop = super::SymbolProc::default();
        for source in [
            "->(x) { x.method }",
            "proc { |x| x.method }",
            "Proc.new { |x| x.method }",
            "::Proc.new { |x| x.method }",
            "lambda { |x| x.method }",
            "-> { _1.method }",
            "proc { _1.method }",
            "x.lambda { |y| y.method }",
        ] {
            assert!(
                offenses_in(&config, &cop, &format!("{source}\n")).is_empty(),
                "{source}"
            );
        }
        for source in [
            "foo { |x| x.method }",
            "Foo::Proc.new { |x| x.method }",
            "Proc&.new { |x| x.method }",
        ] {
            assert_eq!(
                offenses_in(&config, &cop, &format!("{source}\n")).len(),
                1,
                "{source}"
            );
        }
    }
    #[test]
    fn numbered_it_proc_lambda_and_literal_receivers() {
        for (s, col, method, dispatch) in [
            ("something { _1.foo }", 11, "foo", "something"),
            ("something { it.foo }", 11, "foo", "something"),
            ("proc { |x| x.method }", 6, "method", "proc"),
            ("::Proc.new { _1.method }", 12, "method", "new"),
            ("lambda { it.method }", 8, "method", "lambda"),
            ("[1,2].select { it.foo }", 14, "foo", "select"),
            ("{a: 1}.min { it.foo }", 12, "foo", "min"),
        ] {
            let o = offenses(s);
            assert_eq!(o.len(), 1, "{s}");
            assert_eq!((o[0].line, o[0].col), (1, col), "{s}");
            assert_eq!(
                o[0].message,
                format!("Pass `&:{method}` as an argument to `{dispatch}` instead of a block.")
            );
            assert!(o[0].correction.is_none());
        }
        for s in ["->(x) { x.method }", "-> { _1.method }", "-> { it.method }"] {
            let o = offenses(s);
            assert_eq!(o.len(), 1, "{s}");
            assert_eq!((o[0].line, o[0].col), (1, 1));
            assert_eq!(
                o[0].message,
                format!("Use `lambda(&:method)` instead of `{s}`.")
            );
        }
        let o = offenses("->(arg) do\n  arg.do_something\nend");
        assert_eq!(o.len(), 1);
        assert_eq!(
            o[0].message,
            "Use `lambda(&:do_something)` instead of a lambda literal with a block."
        );
        assert_eq!(o[0].end_line, 3);
    }
    #[test]
    fn patterns_keep_literal_lambdas_except_pinned_expressions_and_guards() {
        for s in [
            "case value; in ->(x) { x.positive? } then 1; end",
            "case value; in [Integer, -> { _1.positive? }] then 1; end",
            "value in ->(x) { x.positive? }",
            "value => -> { it.positive? }",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
        for (s, col) in [
            ("case value\nin ^(->(x) { x.positive? }) then 1\nend", 6),
            (
                "case value\nin Integer if -> { it.positive? } then 1\nend",
                15,
            ),
        ] {
            let o = offenses(s);
            assert_eq!(o.len(), 1, "{s}");
            assert_eq!((o[0].line, o[0].col), (2, col));
        }
    }
    #[test]
    fn arity_binding_and_control_flow_lookalikes() {
        for s in [
            "something { |x, y| x.method }",
            "something { x.method }",
            "something { |x| }",
            "something { |x| x.method; something_else }",
            "something { |x| y.method }",
            "something { |&x| x.call }",
            "something { |*x| x.first }",
            "something { |x,| x.first }",
            "xs.map do |x # ,\n|\n x.foo\nend",
            "something { |(x)| x.first }",
            "something { |x; y| x.first }",
            "something { |x=1| x.first }",
            "something { |x:| x.first }",
            "something { |x| x.method(1) }",
            "something { |x| x&.method }",
            "something { |x| next x.method }",
            "something { |x| break x.method }",
            "something { |x| return x.method }",
            "something { |x| x.method { effect } }",
            "something { _2.first }",
            "something { _1 + _2 }",
            "something { |x| (x.method) }",
            "define_method(:foo) { |foo| foo.bar }",
            "{foo: 42}.select { |item| item.foo }",
            "{foo: 42}.reject { _1.foo }",
            "[1, 2].min { it.foo }",
            "[1, 2].max { |x| x.foo }",
            "y = Y.new; something { |_x| y.call }",
            "something { |x| -> { x.foo } }",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
    }

    #[test]
    fn configured_allowances() {
        use super::SymbolProc;
        let cop = |f: fn(&mut SymbolProc)| {
            let mut cop = SymbolProc::default();
            f(&mut cop);
            cop
        };
        let found =
            |cop: &SymbolProc, source: &str| crate::pipeline::lint_str_with(&[cop], source).len();
        let allowed = cop(|c| c.allowed_methods = vec!["respond_to".into(), "super".into()]);
        assert_eq!(found(&allowed, "respond_to { |f| f.html }"), 0);
        assert_eq!(found(&allowed, "def x; super { |f| f.html }; end"), 0);
        assert_eq!(found(&allowed, "define_method(:x) { |f| f.html }"), 1);
        let patterns =
            cop(|c| c.allowed_patterns = vec![regex::bytes::Regex::new("^each").unwrap()]);
        assert_eq!(found(&patterns, "each_batch { |f| f.html }"), 0);
        let arguments = cop(|c| c.allow_methods_with_arguments = true);
        assert_eq!(found(&arguments, "foo(1) { |f| f.html }"), 0);
        assert_eq!(found(&arguments, "foo { |f| f.html }"), 1);
        let comments = cop(|c| c.allow_comments = true);
        assert_eq!(found(&comments, "foo do |f| # why\n  f.html\nend\n"), 0);
        assert_eq!(found(&comments, "foo do |f|\n  f.html\nend # after\n"), 1);
    }
}
