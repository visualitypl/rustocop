//! `Style/SingleLineBlockParams` — fixed reduce/inject names, opt-in.
use crate::{
    cops::{
        Cop, NodeContext,
        walk::{NodeVisitor, walk},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::{BlockParametersNode, Node};
pub struct SingleLineBlockParams;
const TARGETS: [&str; 2] = ["acc", "elem"];
impl Cop for SingleLineBlockParams {
    fn name(&self) -> &'static str {
        "Style/SingleLineBlockParams"
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_block_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(block) = node.as_block_node() else {
            return;
        };
        let Some(call) = cx.parent().and_then(Node::as_call_node) else {
            return;
        };
        if call.receiver().is_none()
            || !matches!(call.name().as_slice(), b"reduce" | b"inject")
            || file.line_of(block.opening_loc().start_offset())
                != file.line_of(block.closing_loc().start_offset())
        {
            return;
        }
        let Some((parameters, actual)) = parameter_names(block.parameters()) else {
            return;
        };
        if actual
            .iter()
            .zip(TARGETS.iter())
            .all(|(name, target)| name.trim_start_matches('_') == *target)
            && actual.len() <= 2
        {
            return;
        }
        // `build_preferred_arguments_map`: a repeated name keeps its first place
        // and takes the last target.
        let mut preferred: Vec<(&str, String)> = Vec::new();
        for (i, name) in actual.iter().enumerate() {
            let prefix = if name.starts_with('_') { "_" } else { "" };
            let target = format!("{prefix}{}", TARGETS.get(i).copied().unwrap_or(""));
            match preferred.iter_mut().find(|(n, _)| n == name) {
                Some(entry) => entry.1 = target,
                None => preferred.push((name, target)),
            }
        }
        let joined = preferred
            .iter()
            .map(|(_, target)| target.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let (line, col) = file.line_col(parameters.location().start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: format!(
                "Name `{}` block params `|{joined}|`.",
                String::from_utf8_lossy(call.name().as_slice()),
            ),
            line,
            col,
            end_line: line,
            correction: cx
                .corrections_requested()
                .then(|| {
                    let loc = parameters.location();
                    let mut reads = Reads {
                        preferred: &preferred,
                        edits: vec![(loc.start_offset()..loc.end_offset(), format!("|{joined}|"))],
                    };
                    walk(&mut reads, &call.as_node());
                    Correction::from_edits(file, reads.edits)
                })
                .flatten(),
        });
    }
}

fn parameter_names(parameters: Option<Node<'_>>) -> Option<(BlockParametersNode<'_>, Vec<String>)> {
    let parameters = parameters?.as_block_parameters_node()?;
    if !parameters.locals().is_empty() {
        return None;
    }
    let args = parameters.parameters()?;
    if !args.optionals().is_empty()
        || args
            .rest()
            .is_some_and(|n| n.as_implicit_rest_node().is_none())
        || !args.posts().is_empty()
        || !args.keywords().is_empty()
        || args.keyword_rest().is_some()
        || args.block().is_some()
        || args.requireds().is_empty()
    {
        return None;
    }
    let actual: Option<Vec<_>> = args
        .requireds()
        .iter()
        .map(|arg| {
            arg.as_required_parameter_node()
                .map(|p| String::from_utf8_lossy(p.name().as_slice()).into_owned())
        })
        .collect();
    Some((parameters, actual?))
}

/// The renamed reads of the parameters in the call.
struct Reads<'a> {
    preferred: &'a [(&'a str, String)],
    edits: Vec<(std::ops::Range<usize>, String)>,
}
impl<'pr> NodeVisitor<'pr> for Reads<'_> {
    fn enter(&mut self, node: Node<'pr>) {
        let Some(read) = node.as_local_variable_read_node() else {
            return;
        };
        let name = read.name().as_slice();
        let target = self.preferred.iter().find(|(n, _)| n.as_bytes() == name);
        if let Some((_, target)) = target.filter(|(_, target)| !target.is_empty()) {
            let start = node.location().start_offset();
            self.edits.push((start..start + name.len(), target.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    //! Fixed-default adaptations of RuboCop style/single_line_block_params_spec.rb
    //! (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use super::*;
    use crate::{cops::testing::assert_correction, pipeline::lint_str_with};
    fn offenses(source: &str) -> Vec<Offense> {
        lint_str_with(&[&SingleLineBlockParams], source)
    }
    #[test]
    fn pinned_fixed_policy_corrections_and_positions() {
        for method in ["reduce", "inject"] {
            for suffix in [" {", "{", "(5) {", "(5){", " (5) {"] {
                let before = format!("[0, 1].{method}{suffix} |c, d| c + d }}");
                let after = format!("[0, 1].{method}{suffix} |acc, elem| acc + elem }}");
                let found = offenses(&before);
                assert_eq!(found.len(), 1, "{before}");
                assert_eq!(
                    (found[0].line, found[0].col),
                    (1, before.find('|').unwrap() as u32 + 1)
                );
                assert_eq!(
                    found[0].message,
                    format!("Name `{method}` block params `|acc, elem|`.")
                );
                assert_correction(&SingleLineBlockParams, &before, &after);
            }
        }
        for (before, after) in [
            ("test.reduce { |_x, _y| }", "test.reduce { |_acc, _elem| }"),
            (
                "test.reduce(x) { |acc, b| foo(acc, b) }",
                "test.reduce(x) { |acc, elem| foo(acc, elem) }",
            ),
            (
                "test.reduce(x) { |elem, acc| foo(elem, acc) }",
                "test.reduce(x) { |acc, elem| foo(acc, elem) }",
            ),
            (
                "test.reduce(x) { |b| foo(b) }",
                "test.reduce(x) { |acc| foo(acc) }",
            ),
        ] {
            assert_correction(&SingleLineBlockParams, before, after);
        }
    }
    #[test]
    fn multiline_receiver_still_has_single_line_parameters() {
        let before = "xs\n .reduce { |memo,item| memo+item }";
        let found = offenses(before);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (2, 12));
        assert_correction(
            &SingleLineBlockParams,
            before,
            "xs\n .reduce { |acc, elem| acc+elem }",
        );
    }
    #[test]
    fn renames_the_reads_of_the_block() {
        for (before, after) in [
            (
                "xs.reduce { |memo,item| memo += item; memo }",
                "xs.reduce { |acc, elem| memo += elem; acc }",
            ),
            (
                "xs.reduce { |memo,item| inner { |memo| memo }; memo + item }",
                "xs.reduce { |acc, elem| inner { |memo| acc }; acc + elem }",
            ),
            (
                "xs.reduce { |memo,item| memo, item = item, memo; memo }",
                "xs.reduce { |acc, elem| memo, item = elem, acc; acc }",
            ),
            (
                "xs.reduce { |memo,item| for memo in item; memo; end }",
                "xs.reduce { |acc, elem| for memo in elem; acc; end }",
            ),
            (
                "xs.reduce { |memo,item| begin; memo; rescue => item; memo = item; end }",
                "xs.reduce { |acc, elem| begin; acc; rescue => item; memo = elem; end }",
            ),
            (
                "acc = 7; xs.reduce { |memo,item| memo + item + acc }",
                "acc = 7; xs.reduce { |acc, elem| acc + elem + acc }",
            ),
            (
                "xs.reduce { |memo,item| inner { |acc| memo + acc }; item }",
                "xs.reduce { |acc, elem| inner { |acc| acc + acc }; elem }",
            ),
            (
                "xs.reduce { |memo,item| item => [memo]; memo }",
                "xs.reduce { |acc, elem| elem => [memo]; acc }",
            ),
            (
                "xs.reduce { |memo,item| {memo:} }",
                "xs.reduce { |acc, elem| {acc:} }",
            ),
            ("xs.reduce { |_,_| 1 }", "xs.reduce { |_acc| 1 }"),
            ("xs.reduce { |memo,| memo }", "xs.reduce { |acc| acc }"),
            (
                "xs.reduce { |memo,item| def (build(<<~TXT)).tag; end; memo+item }\n#{acc} #{memo}\nTXT\n",
                "xs.reduce { |acc, elem| def (build(<<~TXT)).tag; end; acc+elem }\n#{acc} #{acc}\nTXT\n",
            ),
            (
                "xs.reduce { |a,b,c| a+b+c }",
                "xs.reduce { |acc, elem, | acc+elem+c }",
            ),
        ] {
            assert_eq!(
                crate::cops::testing::fix_until_stable(&SingleLineBlockParams, before),
                after,
                "{before}"
            );
        }
    }
    #[test]
    fn def_parameters_and_all_definition_bodies_keep_their_own_bare_calls() {
        // These `acc`/`elem` calls belong to closed scopes, even when their
        // heredoc bytes are physically past an enclosing block's closing `}`.
        for inner in [
            "def tag(x=<<~TXT); x; end",
            "def tag = <<~TXT",
            "def tag; <<~TXT; end",
            "class C; $value=<<~TXT; end",
            "module M; $value=<<~TXT; end",
            "class << self; $value=<<~TXT; end",
        ] {
            for interpolation in ["acc", "[0].map { acc }.first", "-> { elem }.call"] {
                let source = format!(
                    "xs.reduce {{ |memo,item| {inner}; memo+item }}\n#{{{interpolation}}}\nTXT\n"
                );
                let after = source
                    .replace("|memo,item|", "|acc, elem|")
                    .replace("memo+item", "acc+elem");
                assert_correction(&SingleLineBlockParams, &source, &after);
            }
        }
        // Receiver/header scope bypass does not leak into params or body.
        assert_correction(
            &SingleLineBlockParams,
            "xs.reduce { |memo,item| def (obj).tag(x=acc); elem; end; memo+item }",
            "xs.reduce { |acc, elem| def (obj).tag(x=acc); elem; end; acc+elem }",
        );
    }
    #[test]
    fn pinned_negatives_and_scope_shapes() {
        for source in [
            "test.reduce { |acc, elem| acc+elem }",
            "test.reduce { |acc, _elem| acc }",
            "test.reduce { |__acc| __acc }",
            "test.reduce { |acc| acc }",
            "test.reduce do |c,d|\n c+d\nend",
            "call_method(:reduce) { |a,b| a+b }",
            "test.reduce { |a,(id,_)| a+id }",
            "test.reduce { true }",
            "test.reduce { _1 }",
            "test.reduce { it }",
            "reduce { |x,y| x+y }",
            "->(x,y) { x+y }",
            "proc { |x,y| x+y }",
            "test.reduce { |x=1| x }",
            "test.reduce { |*x| x }",
            "test.reduce { |x:| x }",
            "test.reduce { |**x| x }",
            "test.reduce { |&x| x }",
            "test.reduce { |x; local| x }",
            "test.reduce {|| true }",
        ] {
            assert_eq!(
                ruby_prism::parse(source.as_bytes()).errors().count(),
                0,
                "{source}"
            );
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
}
