//! Shared explicit-empty-parameter syntax (not implicit numbered/it parameters).
use crate::{
    cops::Cop,
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::{BlockParametersNode, Node};

pub(super) fn empty(parameters: Option<Node<'_>>) -> Option<BlockParametersNode<'_>> {
    let parameters = parameters?.as_block_parameters_node()?;
    (parameters.parameters().is_none()
        && parameters.locals().is_empty()
        && parameters.opening_loc().is_some()
        && parameters.closing_loc().is_some())
    .then_some(parameters)
}

pub(super) fn report(
    cop: &dyn Cop,
    parameters: &BlockParametersNode<'_>,
    start: usize,
    file: &SourceFile,
    out: &mut Vec<Offense>,
    message: &str,
) {
    let (line, col) = file.line_col(parameters.location().start_offset());
    out.push(Offense {
        cop: cop.name(),
        severity: cop.severity(),
        line,
        col,
        end_line: file.last_line_of(parameters.location()),
        message: message.into(),
        // Everything between the start of the block and the closing
        // delimiter goes, comments included.
        correction: Some(Correction {
            range: start..parameters.location().end_offset(),
            replacement: String::new(),
        }),
    });
}

#[cfg(test)]
mod tests {
    use crate::cops::{
        Cop,
        style::{EmptyBlockParameter, EmptyLambdaParameter},
        testing::assert_correction,
    };

    fn cases() -> [(&'static dyn Cop, &'static str, &'static str); 2] {
        [
            (&EmptyBlockParameter, "proc { ||", "proc {"),
            (&EmptyLambdaParameter, "->() {", "-> {"),
        ]
    }
    #[test]
    fn bodies_with_it_are_kept() {
        for (cop, before, after) in cases() {
            for body in [
                "it()",
                "self.it",
                "it(1)",
                "it { 1 }",
                "it = 1; it",
                "inner { it }",
                "inner { _1 }",
                "inner { |x| it() }",
                "def f; it; end",
                "inner { |;it| it = 1; it }",
            ] {
                assert_correction(
                    cop,
                    &format!("{before} {body} }}"),
                    &format!("{after} {body} }}"),
                );
            }
            for prefix in ["it = 42; ", "outer { |it| "] {
                let suffix = if prefix.contains("outer") { " }" } else { "" };
                assert_correction(
                    cop,
                    &format!("{prefix}{before} it }}{suffix}"),
                    &format!("{prefix}{after} it }}{suffix}"),
                );
            }
        }
    }
    #[test]
    fn empty_bodies_and_horizontal_delimiters() {
        for (before, after) in [
            ("a do||end", "a doend"),
            ("a{||value}", "a{value}"),
            ("a{||}", "a{}"),
            ("a {  |  | value }", "a { value }"),
            ("a do\t| |\nend", "a do\nend"),
            ("obj&.a { || 1 }", "obj&.a { 1 }"),
            (
                "def f; super(1) { || 2 }; end",
                "def f; super(1) { 2 }; end",
            ),
        ] {
            assert_correction(&EmptyBlockParameter, before, after);
        }
        for (before, after) in [
            ("->(){}", "->{}"),
            ("->()do 1 end", "->do 1 end"),
            ("->  (  ) { 1 }", "-> { 1 }"),
            ("->() do end", "-> do end"),
        ] {
            assert_correction(&EmptyLambdaParameter, before, after);
        }
    }
    #[test]
    fn line_breaks_and_comments_go_with_the_parameters() {
        for (before, after) in [
            ("a { |\n| __LINE__ }", "a { __LINE__ }"),
            ("a { # c\n  || 1 }", "a { 1 }"),
            ("a do\r\n|| 1 end", "a do 1 end"),
            ("outer { || inner { | # c\n| 1 } }", "outer { inner { 1 } }"),
        ] {
            assert_correction(&EmptyBlockParameter, before, after);
        }
        assert_correction(&EmptyLambdaParameter, "->( # c\n) { 1 }", "-> { 1 }");
    }
    #[test]
    fn comments_heredocs_and_line_values_outside_edit_survive() {
        for (cop, prefix, after) in cases() {
            for body in [
                "# retain\n __LINE__",
                "<<~TEXT\n  café #{__LINE__}\nTEXT\n",
                "x = <<~TEXT\n  it || ()\nTEXT\n x",
            ] {
                assert_correction(
                    cop,
                    &format!("{prefix} {body} }}\np __LINE__\n"),
                    &format!("{after} {body} }}\np __LINE__\n"),
                );
            }
        }
    }
    #[test]
    fn unicode_and_multiline_highlights_use_exact_parameter_locations() {
        use crate::pipeline::lint_str;
        for (source, cop, position, end_line, message) in [
            (
                "# header\né { || 1 }\n",
                "Style/EmptyBlockParameter",
                (2, 5),
                2,
                "Omit pipes for the empty block parameters.",
            ),
            (
                "# header\nf = -> (\n) { 1 }\n",
                "Style/EmptyLambdaParameter",
                (2, 8),
                3,
                "Omit parentheses for the empty lambda parameters.",
            ),
            (
                "a { |\n| 1 }\n",
                "Style/EmptyBlockParameter",
                (1, 5),
                2,
                "Omit pipes for the empty block parameters.",
            ),
        ] {
            let found: Vec<_> = lint_str(source)
                .into_iter()
                .filter(|o| o.cop == cop)
                .collect();
            assert_eq!(found.len(), 1);
            assert_eq!((found[0].line, found[0].col), position);
            assert_eq!(found[0].end_line, end_line);
            assert_eq!(found[0].message, message);
        }
    }
}
