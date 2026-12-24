//! `Naming/BinaryOperatorParameterName` — binary operators take `other`.
use crate::{
    cops::{
        Cop, NodeContext,
        style::correction::combine,
        variables::{binds_pattern, local_use},
        walk::{NodeVisitor, walk},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;
pub struct BinaryOperatorParameterName;
impl Cop for BinaryOperatorParameterName {
    fn name(&self) -> &'static str {
        "Naming/BinaryOperatorParameterName"
    }
    fn safe_fixes(&self) -> bool {
        true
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
        if def.receiver().is_some() {
            return;
        }
        let op = def.name().as_slice();
        if !matches!(
            op,
            b"+" | b"-"
                | b"*"
                | b"/"
                | b"%"
                | b"**"
                | b"=="
                | b"!="
                | b"!~"
                | b"<"
                | b">"
                | b"<="
                | b">="
                | b"<=>"
                | b"&"
                | b"|"
                | b"^"
                | b">>"
                | b"!"
                | b"~"
                | b"eql?"
                | b"equal?"
        ) {
            return;
        }
        let Some(params) = def.parameters() else {
            return;
        };
        if params.requireds().len() != 1
            || !params.optionals().is_empty()
            || params.rest().is_some()
            || !params.posts().is_empty()
            || !params.keywords().is_empty()
            || params.keyword_rest().is_some()
            || params.block().is_some()
        {
            return;
        }
        let Some(arg) = params
            .requireds()
            .iter()
            .next()
            .and_then(|n| n.as_required_parameter_node())
        else {
            return;
        };
        if matches!(arg.name().as_slice(), b"other" | b"_other") {
            return;
        }
        let (line, col) = file.line_col(arg.location().start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: format!(
                "When defining the `{}` operator, name its argument `other`.",
                String::from_utf8_lossy(op)
            ),
            line,
            col,
            end_line: line,
            correction: cx
                .corrections_requested()
                .then(|| {
                    let mut rename = Rename {
                        name: arg.name().as_slice(),
                        parents: Vec::new(),
                        starts: vec![arg.location().start_offset()],
                    };
                    walk(&mut rename, node);
                    let edits = rename.starts.iter().map(|&start| Correction {
                        range: start..start + rename.name.len(),
                        replacement: "other".into(),
                    });
                    combine(file, edits.collect())
                })
                .flatten(),
        });
    }
}

/// Finds every read and assignment of `name` in the method, in nested
/// methods too, but not in a block with a parameter of that name.
struct Rename<'a> {
    name: &'a [u8],
    /// Whether each open node binds pattern variables, and whether it is in
    /// a block that shadows the name.
    parents: Vec<(bool, bool)>,
    starts: Vec<usize>,
}
impl<'pr> NodeVisitor<'pr> for Rename<'_> {
    fn enter(&mut self, node: Node<'pr>) {
        let (pattern, shadowed) = self.parents.last().copied().unwrap_or_default();
        let pattern = binds_pattern(&node, pattern);
        let shadowed = shadowed || redeclares(&node, self.name);
        if !shadowed
            && let Some((name, start)) = local_use(&node, pattern)
            && name == self.name
        {
            self.starts.push(start);
        }
        self.parents.push((pattern, shadowed));
    }
    fn leave(&mut self) {
        self.parents.pop();
    }
}

/// Whether `node` is a call with a block, or a lambda, that has a parameter
/// `name`; one inside a destructuring parameter does not count.
fn redeclares(node: &Node<'_>, name: &[u8]) -> bool {
    let block = node
        .as_call_node()
        .and_then(|n| n.block())
        .or_else(|| node.as_super_node().and_then(|n| n.block()))
        .and_then(|n| n.as_block_node())
        .or_else(|| node.as_forwarding_super_node().and_then(|n| n.block()));
    let Some(parameters) = block
        .and_then(|block| block.parameters())
        .or_else(|| node.as_lambda_node().and_then(|n| n.parameters()))
        .and_then(|p| p.as_block_parameters_node())
    else {
        return false;
    };
    let is_name = |id: Option<ruby_prism::ConstantId<'_>>| id.is_some_and(|n| n.as_slice() == name);
    let any = |mut nodes: ruby_prism::NodeListIter<'_>| {
        nodes.any(|p| {
            is_name(
                p.as_required_parameter_node()
                    .map(|p| p.name())
                    .or_else(|| p.as_optional_parameter_node().map(|p| p.name()))
                    .or_else(|| p.as_required_keyword_parameter_node().map(|p| p.name()))
                    .or_else(|| p.as_optional_keyword_parameter_node().map(|p| p.name()))
                    .or_else(|| p.as_block_local_variable_node().map(|p| p.name())),
            )
        })
    };
    any(parameters.locals().iter())
        || parameters.parameters().is_some_and(|p| {
            any(p.requireds().iter())
                || any(p.optionals().iter())
                || any(p.posts().iter())
                || any(p.keywords().iter())
                || is_name(
                    p.rest()
                        .and_then(|p| p.as_rest_parameter_node())
                        .and_then(|p| p.name()),
                )
                || is_name(
                    p.keyword_rest()
                        .and_then(|p| p.as_keyword_rest_parameter_node())
                        .and_then(|p| p.name()),
                )
                || is_name(p.block().and_then(|p| p.name()))
        })
}

#[cfg(test)]
mod tests {
    //! Ported RuboCop examples (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
    use crate::pipeline::lint_str;
    #[test]
    fn operators_required_sole_argument_and_locations() {
        for op in [
            "+", "-", "*", "/", "%", "**", "==", "!=", "<", ">", "<=", ">=", "<=>", "&", "|", "^",
            ">>", "!~", "!", "~", "eql?", "equal?",
        ] {
            let source = format!("def {op}(arg); arg; end\n");
            let found: Vec<_> = lint_str(&source)
                .into_iter()
                .filter(|o| o.cop == "Naming/BinaryOperatorParameterName")
                .collect();
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col), (1, 6 + op.len() as u32));
            assert_eq!(
                found[0].message,
                format!("When defining the `{op}` operator, name its argument `other`.")
            );
        }
    }
    #[test]
    fn every_local_of_the_name_is_renamed_unless_a_block_parameter_shadows_it() {
        use crate::cops::testing::assert_correction;
        for (before, after) in [
            (
                "def +(arg)\n result = arg\n xs.each { |arg| result += arg }\n xs.each { |;arg| arg = 2 }\n f { |value=arg| arg += value }\n {arg:}\nend\n",
                "def +(other)\n result = other\n xs.each { |arg| result += arg }\n xs.each { |;arg| arg = 2 }\n f { |value=other| other += value }\n {other:}\nend\n",
            ),
            (
                "def +(arg)\n other = 1; arg + other\nend\n",
                "def +(other)\n other = 1; other + other\nend\n",
            ),
            (
                "def +(arg); f { |(arg, b)| arg }; end\n",
                "def +(other); f { |(arg, b)| other }; end\n",
            ),
            (
                "def +(arg); arg.each { |arg| arg }; end\n",
                "def +(other); arg.each { |arg| arg }; end\n",
            ),
            (
                "def +(arg)\n case x\n in {arg:} then arg\n end\n binding\nend\n",
                "def +(other)\n case x\n in {arg:} then other\n end\n binding\nend\n",
            ),
            (
                "def +(arg)\n def x(arg); arg; end\n class << self; arg = 1; end\nend\n",
                "def +(other)\n def x(arg); other; end\n class << self; other = 1; end\nend\n",
            ),
        ] {
            assert_correction(&super::BinaryOperatorParameterName, before, after);
        }
    }
    #[test]
    fn excluded_methods_and_parameter_shapes() {
        for source in [
            "def +(other); end",
            "def <=>(_other); end",
            "def [](index); end",
            "def []=(index,value); end",
            "def <<(cop); end",
            "def ===(string); end",
            "def =~(regexp); end",
            "def `(cmd); end",
            "def -@; end",
            "def +; end",
            "def *(a,b); end",
            "def +(arg=1); end",
            "def +(*arg); end",
            "def +(arg:); end",
            "def +(arg, &block); end",
            "def self.+(arg); end",
            "def ｄｏ＿ｓｏｍｅｔｈｉｎｇ(string); end",
        ] {
            assert!(
                !lint_str(source)
                    .iter()
                    .any(|o| o.cop == "Naming/BinaryOperatorParameterName"),
                "{source}"
            );
        }
    }
}
