//! `Style/FormatString`: `format` (the default), `sprintf` or `percent`
//! (`String#%`) as the one way to format a string.
use crate::{
    cops::{
        Cop, NodeContext, ast,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::{CallNode, Node};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Style {
    #[default]
    Format,
    Sprintf,
    Percent,
}

impl Style {
    /// `method_name`.
    fn method_name(self) -> &'static str {
        match self {
            Self::Format => "format",
            Self::Sprintf => "sprintf",
            Self::Percent => "String#%",
        }
    }
}

#[derive(Default)]
pub struct FormatString {
    style: Style,
}
impl Cop for FormatString {
    fn name(&self) -> &'static str {
        "Style/FormatString"
    }
    fn settings(&self) -> &'static [Setting] {
        const ENFORCED_STYLE: Setting = Setting {
            name: "enforced_style",
            kind: Kind::Choice(&["format", "sprintf", "percent"]),
        };
        &[ENFORCED_STYLE]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(FormatString {
            style: match values.choice("enforced_style") {
                Some("sprintf") => Style::Sprintf,
                Some("percent") => Style::Percent,
                Some(_) => Style::Format,
                None => self.style,
            },
        }))
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_call_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(call) = node.as_call_node() else {
            return;
        };
        let Some(detected) = self.offending(&call) else {
            return;
        };
        let Some(selector) = call.message_loc() else {
            return;
        };
        let correction = cx
            .corrections_requested()
            .then(|| {
                // `within_corrected_range?`: an enclosing call's correction
                // already covers this one.
                if cx.ancestors().any(|a| self.corrects(a)) {
                    return None;
                }
                self.correction(&call)
            })
            .flatten();
        let (line, col) = file.line_col(selector.start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message: format!(
                "Favor `{}` over `{}`.",
                self.style.method_name(),
                detected.method_name()
            ),
            line,
            col,
            end_line: file.line_of(selector.end_offset().saturating_sub(1)),
            correction,
        });
    }
}

impl FormatString {
    /// `formatter`, unless it is in the configured style: the style found.
    fn offending(&self, call: &CallNode<'_>) -> Option<Style> {
        let detected = formatter(call)?;
        (detected != self.style).then_some(detected)
    }

    /// Whether the offense of `node` is corrected, which adds its range to
    /// RuboCop's `corrected_ranges` (ancestors are visited first).
    fn corrects(&self, node: &Node<'_>) -> bool {
        node.as_call_node()
            .is_some_and(|call| self.offending(&call).is_some() && !variable_argument(&call))
    }

    /// RuboCop's corrector: `String#%` to the configured method, `format` and
    /// `sprintf` to `String#%` or to the other method.
    fn correction(&self, call: &CallNode<'_>) -> Option<Correction> {
        let text = |n: &Node<'_>| {
            std::str::from_utf8(n.location().as_slice())
                .ok()
                .map(str::to_owned)
        };
        let loc = call.location();
        if call.name().as_slice() != b"%" {
            if self.style == Style::Percent {
                // `autocorrect_to_percent`.
                let args = ast::call_arguments(call);
                let (format, params) = args.split_first()?;
                let params = match params {
                    [only] => format_single_parameter(only)?,
                    _ => format!(
                        "[{}]",
                        params
                            .iter()
                            .map(text)
                            .collect::<Option<Vec<_>>>()?
                            .join(", ")
                    ),
                };
                return Some(Correction {
                    range: loc.start_offset()..loc.end_offset(),
                    replacement: format!("{} % {params}", text(format)?),
                });
            }
            let selector = call.message_loc()?;
            return Some(Correction {
                range: selector.start_offset()..selector.end_offset(),
                replacement: self.style.method_name().into(),
            });
        }
        if variable_argument(call) {
            return None;
        }
        // `autocorrect_from_percent`.
        let receiver = call.receiver()?;
        let args = ast::call_arguments(call);
        let rhs = args.first()?;
        let children = if let Some(array) = rhs.as_array_node() {
            Some(array.elements().iter().collect::<Vec<_>>())
        } else {
            rhs.as_hash_node()
                .map(|hash| hash.elements().iter().collect())
        };
        let rhs = match children {
            Some(children) => children
                .iter()
                .map(text)
                .collect::<Option<Vec<_>>>()?
                .join(", "),
            None => text(rhs)?,
        };
        Some(Correction {
            range: loc.start_offset()..loc.end_offset(),
            replacement: format!("{}({}, {rhs})", self.style.method_name(), text(&receiver)?),
        })
    }
}

fn string(n: &Node<'_>) -> bool {
    matches!(
        n,
        Node::StringNode { .. } | Node::InterpolatedStringNode { .. }
    )
}

/// RuboCop's `formatter` matcher: the style a call is written in.
fn formatter(call: &CallNode<'_>) -> Option<Style> {
    if call.is_safe_navigation() {
        return None;
    }
    let args = ast::call_arguments(call);
    match (call.name().as_slice(), call.receiver()) {
        (b"sprintf", None) if args.len() >= 2 => Some(Style::Sprintf),
        (b"format", None) if args.len() >= 2 => Some(Style::Format),
        (b"%", Some(receiver))
            // RuboCop's cop fails on a `%` without an argument.
            if string(&receiver) && !args.is_empty()
                || matches!(args.as_slice(), [n] if n.as_array_node().is_some() || n.as_hash_node().is_some() || n.as_keyword_hash_node().is_some()) =>
        {
            Some(Style::Percent)
        }
        _ => None,
    }
}

/// `variable_argument?`: `String#%` on a string literal with one argument
/// that might be an array to spread.
fn variable_argument(call: &CallNode<'_>) -> bool {
    let args = ast::call_arguments(call);
    call.name().as_slice() == b"%"
        && call.receiver().is_some_and(|r| string(&r))
        && args.len() == 1
        && !autocorrectable(&args[0])
}

/// `format_single_parameter`: the one argument after `%`, in braces when it
/// is a bare hash, in parentheses when it binds looser than `%`, and a
/// splatted one as itself (a hash as an array).
fn format_single_parameter(arg: &Node<'_>) -> Option<String> {
    let source = String::from_utf8_lossy(arg.location().as_slice()).into_owned();
    if let Some(splat) = arg.as_splat_node() {
        let inner = splat.expression()?;
        if matches!(inner, Node::HashNode { .. } | Node::KeywordHashNode { .. }) {
            return Some(format!(
                "{}.to_a",
                String::from_utf8_lossy(inner.location().as_slice())
            ));
        }
        return format_single_parameter(&inner);
    }
    if arg.as_keyword_hash_node().is_some() {
        return Some(format!("{{ {source} }}"));
    }
    Some(if requires_parentheses(arg) {
        format!("({source})")
    } else {
        source
    })
}

/// `requires_parentheses?`.
fn requires_parentheses(arg: &Node<'_>) -> bool {
    if ast::is_assignment(arg)
        || matches!(
            arg,
            Node::IfNode { .. }
                | Node::UnlessNode { .. }
                | Node::AndNode { .. }
                | Node::OrNode { .. }
                | Node::RangeNode { .. }
        )
    {
        return true;
    }
    arg.as_call_node().is_some_and(|call| {
        !call.is_safe_navigation()
            && ast::negated_numeric_literal(arg).is_none()
            && ast::is_operator_method(call.name().as_slice())
            && call.closing_loc().is_none_or(|l| l.as_slice() != b")")
    })
}

/// RuboCop's `autocorrectable?`: a literal, or a conversion call.
fn autocorrectable(n: &Node<'_>) -> bool {
    matches!(
        n,
        Node::StringNode { .. }
            | Node::InterpolatedStringNode { .. }
            | Node::XStringNode { .. }
            | Node::InterpolatedXStringNode { .. }
            | Node::SourceFileNode { .. }
            | Node::SourceLineNode { .. }
            | Node::IntegerNode { .. }
            | Node::FloatNode { .. }
            | Node::RationalNode { .. }
            | Node::ImaginaryNode { .. }
            | Node::SymbolNode { .. }
            | Node::InterpolatedSymbolNode { .. }
            | Node::ArrayNode { .. }
            | Node::HashNode { .. }
            | Node::RegularExpressionNode { .. }
            | Node::InterpolatedRegularExpressionNode { .. }
            | Node::RangeNode { .. }
            | Node::NilNode { .. }
            | Node::TrueNode { .. }
            | Node::FalseNode { .. }
    ) || ast::negated_numeric_literal(n).is_some()
        || n.as_call_node().is_some_and(|c| {
            !c.block().is_some_and(|b| b.as_block_node().is_some())
                && matches!(
                    c.name().as_slice(),
                    b"to_d" | b"to_f" | b"to_h" | b"to_i" | b"to_r" | b"to_s" | b"to_sym"
                )
        })
}
#[cfg(test)]
mod tests {
    //! Examples ported from RuboCop format_string_spec.rb (MIT License,
    //! Copyright (c) 2012-26 Bozhidar Batsov). Fixed format style only.
    use super::*;
    use crate::pipeline::lint_str;
    fn offenses(s: &str) -> Vec<Offense> {
        lint_str(s)
            .into_iter()
            .filter(|o| o.cop == FormatString::default().name())
            .collect()
    }
    #[test]
    fn pinned_selector_positions_and_messages() {
        for (s, col, current) in [
            ("puts \"%d\" % 10", 11, "String#%"),
            ("puts x % [10, 11]", 8, "String#%"),
            ("puts x % { a: 10, b: 11 }", 8, "String#%"),
            ("puts \"#{x * 5} %d #{@test}\" % 10", 29, "String#%"),
            ("sprintf(something, a, b)", 1, "sprintf"),
            ("sprintf('%020d', 123)", 1, "sprintf"),
        ] {
            let o = offenses(&format!("# header\n  {s}\n"));
            assert_eq!(o.len(), 1, "{s}");
            assert_eq!((o[0].line, o[0].col, o[0].end_line), (2, col + 2, 2), "{s}");
            assert_eq!(o[0].message, format!("Favor `format` over `{current}`."));
        }
    }
    #[test]
    fn pinned_unknown_values_and_conversions_still_report() {
        for rhs in [
            "a",
            "@pair",
            "@@pair",
            "$pair",
            "PAIR",
            "Foo::PAIR",
            "(pair)",
            "pair&.foo",
            "a.to_s",
            "a.to_h",
            "a.to_i",
            "a.to_f",
            "a.to_r",
            "a.to_d",
            "a.to_sym",
            "a&.to_s",
        ] {
            let s = format!("puts \"%s\" % {rhs}");
            let o = offenses(&s);
            assert_eq!(o.len(), 1, "{s}");
            assert_eq!((o[0].line, o[0].col), (1, 11));
        }
        assert_eq!(offenses("a = something()\nputs \"%d\" % a")[0].line, 2);
    }
    #[test]
    fn pinned_and_structural_no_offense_lookalikes() {
        for s in [
            "puts 10 % 4",
            "puts x % Y",
            "format(something, a, b)",
            "sprintf :xml",
            "sprintf",
            "object.sprintf('%s', 1)",
            "Kernel.sprintf('%s', 1)",
            "::Kernel.sprintf('%s', 1)",
            "object&.sprintf('%s', 1)",
            "x % value",
            "x&.%(value)",
            "'%s'&.%(1)",
            "`no` % 1",
            "sprintf = 1; sprintf",
            "def sprintf(a, b); end",
            "# sprintf('%s', 1)\n'sprintf'",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
    }
    #[test]
    fn percent_argument_and_receiver_shapes() {
        for s in [
            "\"%s\".%(1, 2)",
            "\"%s\".%(1, &block)",
            "sprintf('%s', &block)",
            "x.%([1])",
            "x.%(a: 1)",
            "\"%s\" % %w[a b]",
            "\"%s\" % %i[a b]",
        ] {
            assert_eq!(offenses(s).len(), 1, "{s}");
        }
        for s in [
            "\"%s\".%()",
            "x.%([1], 2)",
            "x.%([1], &block)",
            "x&.%([1])",
            "sprintf('%s') { 1 }",
        ] {
            assert!(offenses(s).is_empty(), "{s}");
        }
    }

    fn styled(style: Style, source: &str) -> Vec<(u32, u32, String)> {
        crate::pipeline::lint_str_with(&[&FormatString { style }], source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    fn fixed(style: Style, source: &str) -> String {
        let offenses = crate::cops::testing::correction_offenses(&FormatString { style }, source);
        let applied = crate::corrections::apply(source.as_bytes(), &offenses).unwrap();
        String::from_utf8(applied.bytes).unwrap()
    }

    #[test]
    fn sprintf_and_percent_styles() {
        assert_eq!(
            styled(Style::Sprintf, "format('%s', x)\n"),
            [(1, 1, "Favor `sprintf` over `format`.".to_owned())]
        );
        assert_eq!(styled(Style::Sprintf, "sprintf('%s', x)\n"), []);
        assert_eq!(fixed(Style::Sprintf, "'%s' % [x]\n"), "sprintf('%s', x)\n");
        assert_eq!(
            styled(Style::Percent, "sprintf('%s', x)\n"),
            [(1, 1, "Favor `String#%` over `sprintf`.".to_owned())]
        );
        assert_eq!(fixed(Style::Percent, "format('%s', x)\n"), "'%s' % x\n");
        assert_eq!(
            fixed(Style::Percent, "format('%s %s', a, b)\n"),
            "'%s %s' % [a, b]\n"
        );
        assert_eq!(
            fixed(Style::Percent, "format('%s', a + b)\n"),
            "'%s' % (a + b)\n"
        );
        assert_eq!(
            fixed(Style::Percent, "format('%{a}', a: 1)\n"),
            "'%{a}' % { a: 1 }\n"
        );
    }
}
