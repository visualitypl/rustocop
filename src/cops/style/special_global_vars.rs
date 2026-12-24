//! `Style/SpecialGlobalVars`: special globals by their English names
//! (`use_english_names`, the default), their Perl names (`use_perl_names`),
//! or the Perl names except the three built-in English ones
//! (`use_builtin_english_names`); unsafe correction, which also adds
//! `require 'English'` with `require_english` (the default) in the first
//! style.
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

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Style {
    #[default]
    English,
    Perl,
    Builtin,
}

#[derive(Clone, Copy)]
pub struct SpecialGlobalVars {
    style: Style,
    require_english: bool,
}

impl Default for SpecialGlobalVars {
    fn default() -> Self {
        SpecialGlobalVars {
            style: Style::English,
            require_english: true,
        }
    }
}

impl Cop for SpecialGlobalVars {
    fn name(&self) -> &'static str {
        "Style/SpecialGlobalVars"
    }
    fn settings(&self) -> &'static [Setting] {
        const SETTINGS: &[Setting] = &[
            Setting {
                name: "enforced_style",
                kind: Kind::Choice(&[
                    "use_english_names",
                    "use_perl_names",
                    "use_builtin_english_names",
                ]),
            },
            Setting {
                name: "require_english",
                kind: Kind::Flag,
            },
        ];
        SETTINGS
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        Some(Box::new(SpecialGlobalVars {
            style: match values.choice("enforced_style") {
                Some("use_perl_names") => Style::Perl,
                Some("use_builtin_english_names") => Style::Builtin,
                Some(_) => Style::English,
                None => self.style,
            },
            require_english: values
                .flag("require_english")
                .unwrap_or(self.require_english),
        }))
    }
    fn unsafe_fixes(&self) -> bool {
        true
    }
    fn wants_node(&self, node: &Node<'_>) -> bool {
        node.as_global_variable_read_node().is_some()
    }

    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let Some(read) = node.as_global_variable_read_node() else {
            return;
        };
        let global = String::from_utf8_lossy(read.name().as_slice()).into_owned();
        let Some(preferred) = preferred_names(self.style, &global) else {
            return;
        };
        if preferred.contains(&global.as_str()) {
            return;
        }
        let message = if self.style == Style::English {
            // `format_english_message`.
            let (regular, english): (Vec<&str>, Vec<&str>) = preferred
                .iter()
                .partition(|name| !name.starts_with('$') || !from_english(name));
            let list = |items: &[&str]| items.join("` or `");
            if regular.is_empty() {
                format!(
                    "Prefer `{}` from the stdlib 'English' module (don't forget to require it) \
                     over `{global}`.",
                    list(&english)
                )
            } else if english.is_empty() {
                format!("Prefer `{}` over `{global}`.", list(&regular))
            } else {
                format!(
                    "Prefer `{}` from the stdlib 'English' module (don't forget to require it) \
                     or `{}` over `{global}`.",
                    list(&english),
                    list(&regular)
                )
            }
        } else {
            format!("Prefer `{}` over `{global}`.", preferred[0])
        };
        let correction = cx
            .corrections_requested()
            .then(|| self.correction(node, cx, preferred[0], file))
            .flatten();
        let (line, col) = file.line_col(node.location().start_offset());
        out.push(Offense {
            cop: self.name(),
            severity: self.severity(),
            message,
            line,
            col,
            end_line: line,
            correction,
        });
    }
}

/// Each Perl global and its English names (RuboCop's `ENGLISH_VARS`).
const ENGLISH_VARS: &[(&str, &[&str])] = &[
    ("$:", &["$LOAD_PATH"]),
    ("$\"", &["$LOADED_FEATURES"]),
    ("$0", &["$PROGRAM_NAME"]),
    ("$!", &["$ERROR_INFO"]),
    ("$@", &["$ERROR_POSITION"]),
    ("$;", &["$FIELD_SEPARATOR", "$FS"]),
    ("$,", &["$OUTPUT_FIELD_SEPARATOR", "$OFS"]),
    ("$/", &["$INPUT_RECORD_SEPARATOR", "$RS"]),
    ("$\\", &["$OUTPUT_RECORD_SEPARATOR", "$ORS"]),
    ("$.", &["$INPUT_LINE_NUMBER", "$NR"]),
    ("$_", &["$LAST_READ_LINE"]),
    ("$>", &["$DEFAULT_OUTPUT"]),
    ("$<", &["$DEFAULT_INPUT"]),
    ("$$", &["$PROCESS_ID", "$PID"]),
    ("$?", &["$CHILD_STATUS"]),
    ("$~", &["$LAST_MATCH_INFO"]),
    ("$=", &["$IGNORECASE"]),
    ("$*", &["$ARGV", "ARGV"]),
];

/// `preferred_names(global)` for a style: the names to use instead, or
/// `None` for a global the style says nothing about.
fn preferred_names(style: Style, global: &str) -> Option<Vec<&'static str>> {
    let perl = ENGLISH_VARS.iter().find(|(perl, _)| *perl == global);
    let english = ENGLISH_VARS
        .iter()
        .find_map(|(perl, names)| names.iter().find(|n| **n == global).map(|n| (*perl, *n)));
    match style {
        Style::English => perl
            .map(|(_, names)| names.to_vec())
            .or_else(|| english.map(|(_, name)| vec![name])),
        Style::Perl | Style::Builtin => {
            // The three names that are not English library ones stay (and
            // replace their Perl names) in the builtin style.
            if style == Style::Builtin {
                if let Some((_, name)) = english.filter(|(_, name)| !from_english(name)) {
                    return Some(vec![name]);
                }
                if let Some((_, names)) = perl.filter(|(_, names)| !from_english(names[0])) {
                    return Some(vec![names[0]]);
                }
            }
            english
                .map(|(perl, _)| vec![perl])
                .or_else(|| perl.map(|(perl, _)| vec![*perl]))
        }
    }
}

/// `RequireEnglish`: the names that come from the English library.
fn from_english(name: &str) -> bool {
    !matches!(name, "$LOAD_PATH" | "$LOADED_FEATURES" | "$PROGRAM_NAME")
}

/// Whether the English style's offense for `global` requires the library.
fn adds_require(global: &str) -> bool {
    preferred_names(Style::English, global)
        .is_some_and(|names| !names.contains(&global) && from_english(names[0]))
}

/// Upstream's `autocorrect`: the global (or the one-statement parentheses or
/// interpolation around it) becomes its English name, and the file's first
/// such offense also adds `require 'English'` before the first top-level
/// statement, unless one comes first, removing later top-level ones.
impl SpecialGlobalVars {
    fn correction(
        &self,
        node: &Node<'_>,
        cx: &NodeContext<'_, '_>,
        name: &str,
        file: &SourceFile,
    ) -> Option<Correction> {
        let mut target = node.location().start_offset()..node.location().end_offset();
        let mut begin = false;
        let mut parent = None;
        for ancestor in cx.ancestors() {
            match ancestor {
                Node::StatementsNode { .. } if ancestor.as_statements_node()?.body().len() == 1 => {
                }
                Node::EmbeddedVariableNode { .. } => {}
                Node::ParenthesesNode { .. } | Node::EmbeddedStatementsNode { .. }
                    if parent.is_none() =>
                {
                    let single = match ancestor {
                        Node::ParenthesesNode { .. } => {
                            ancestor.as_parentheses_node()?.body().is_some_and(|b| {
                                b.as_statements_node().is_none_or(|s| s.body().len() == 1)
                            })
                        }
                        _ => ancestor
                            .as_embedded_statements_node()?
                            .statements()
                            .is_some_and(|s| s.body().len() == 1),
                    };
                    if !single {
                        parent = Some(ancestor);
                        break;
                    }
                    target = ancestor.location().start_offset()..ancestor.location().end_offset();
                    begin = true;
                }
                _ => {
                    parent = Some(ancestor);
                    break;
                }
            }
        }
        let interpolated = parent.is_some_and(|p| {
            matches!(
                p,
                Node::InterpolatedStringNode { .. }
                    | Node::InterpolatedXStringNode { .. }
                    | Node::InterpolatedRegularExpressionNode { .. }
                    | Node::InterpolatedMatchLastLineNode { .. }
            )
        });
        // `replacement`: in an interpolation, the English style keeps or adds
        // the braces; the others write `#$x`.
        let replacement = match (interpolated, begin) {
            (false, _) => name.to_owned(),
            (true, _) if self.style != Style::English => format!("#{name}"),
            (true, true) => format!("#{{{name}}}"),
            (true, false) => format!("{{{name}}}"),
        };
        let mut edits = vec![Edit::Replace(target, replacement)];
        if self.style == Style::English
            && self.require_english
            && from_english(name)
            && first_english_offense(node, cx, file)
        {
            edits.extend(require_english(node, cx, file)?);
        }
        Correction::from_edits(file, edits)
    }
}

/// Whether no enabled offense before this one adds the require (upstream's
/// `@required_english`).
fn first_english_offense(node: &Node<'_>, cx: &NodeContext<'_, '_>, file: &SourceFile) -> bool {
    use crate::cops::walk::{NodeVisitor, walk};
    struct Earlier<'a> {
        before: usize,
        file: &'a SourceFile,
        found: bool,
    }
    impl<'pr> NodeVisitor<'pr> for Earlier<'_> {
        fn enter(&mut self, node: Node<'pr>) {
            if let Some(read) = node.as_global_variable_read_node()
                && node.location().start_offset() < self.before
                && adds_require(&String::from_utf8_lossy(read.name().as_slice()))
            {
                let line = self.file.line_of(node.location().start_offset());
                self.found |=
                    self.file
                        .cop_enabled_for_lines("Style/SpecialGlobalVars", line, line);
            }
        }
    }
    let Some(root) = cx.ancestors().last() else {
        return true;
    };
    let mut earlier = Earlier {
        before: node.location().start_offset(),
        file,
        found: false,
    };
    walk(&mut earlier, root);
    !earlier.found
}

/// `ensure_required(corrector, node, 'English')`.
fn require_english(
    node: &Node<'_>,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
) -> Option<Vec<Edit>> {
    let program = cx.ancestors().last()?.as_program_node()?;
    let statements: Vec<_> = program.statements().body().iter().collect();
    let start = node.location().start_offset();
    let index = statements
        .iter()
        .position(|s| s.location().start_offset() <= start && start < s.location().end_offset())?;
    let requires_english = |n: &Node<'_>| {
        n.as_call_node().is_some_and(|call| {
            call.name().as_slice() == b"require"
                && call.receiver().is_none_or(|r| {
                    r.as_constant_read_node()
                        .is_some_and(|c| c.name().as_slice() == b"Kernel")
                        || r.as_constant_path_node().is_some_and(|c| {
                            c.parent().is_none()
                                && c.name().is_some_and(|n| n.as_slice() == b"Kernel")
                        })
                })
                && matches!(
                    crate::cops::ast::call_arguments(&call).as_slice(),
                    [arg] if arg.as_string_node().is_some_and(|s| s.unescaped() == b"English")
                )
        })
    };
    let mut edits = Vec::new();
    if statements.len() > 1 {
        if statements[..index].iter().any(requires_english) {
            return Some(Vec::new());
        }
        for sibling in statements[index + 1..]
            .iter()
            .filter(|s| requires_english(s))
        {
            let loc = sibling.location();
            edits.push(Edit::Replace(
                super::correction::whole_lines(file, loc.start_offset()..loc.end_offset()),
                String::new(),
            ));
        }
    }
    let first = statements[0].location();
    edits.push(Edit::Before(
        first.start_offset()..first.end_offset(),
        "require 'English'\n".into(),
    ));
    Some(edits)
}

#[cfg(test)]
mod tests {
    //! Ported from RuboCop's style/special_global_vars_spec.rb (MIT,
    //! Copyright (c) 2012-26 Bozhidar Batsov). Unsafe corrections are omitted.
    use super::*;
    use crate::pipeline::lint_str;
    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == "Style/SpecialGlobalVars")
            .collect()
    }
    #[test]
    fn pinned_and_remaining_english_mappings_report_exact_messages_and_edits() {
        for (name, preferred, english) in [
            ("$:", "$LOAD_PATH", false),
            ("$\"", "$LOADED_FEATURES", false),
            ("$0", "$PROGRAM_NAME", false),
            ("$!", "$ERROR_INFO", true),
            ("$@", "$ERROR_POSITION", true),
            ("$;", "$FIELD_SEPARATOR` or `$FS", true),
            ("$,", "$OUTPUT_FIELD_SEPARATOR` or `$OFS", true),
            ("$/", "$INPUT_RECORD_SEPARATOR` or `$RS", true),
            ("$\\", "$OUTPUT_RECORD_SEPARATOR` or `$ORS", true),
            ("$.", "$INPUT_LINE_NUMBER` or `$NR", true),
            ("$_", "$LAST_READ_LINE", true),
            ("$>", "$DEFAULT_OUTPUT", true),
            ("$<", "$DEFAULT_INPUT", true),
            ("$$", "$PROCESS_ID` or `$PID", true),
            ("$?", "$CHILD_STATUS", true),
            ("$~", "$LAST_MATCH_INFO", true),
            ("$=", "$IGNORECASE", true),
        ] {
            let source = format!("# header\nputs {name}\n");
            let found = offenses(&source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col, found[0].end_line), (2, 6, 2));
            let suffix = if english {
                " from the stdlib 'English' module (don't forget to require it)"
            } else {
                ""
            };
            assert_eq!(
                found[0].message,
                format!("Prefer `{preferred}`{suffix} over `{name}`.")
            );
            // Unsafe: the first English name, and `require 'English'` for the
            // names that need it.
            let first = preferred.split("` or `").next().unwrap();
            let require = if english { "require 'English'\n" } else { "" };
            assert_eq!(
                crate::cops::testing::fix_until_stable(&SpecialGlobalVars::default(), &source),
                format!("# header\n{require}puts {first}\n"),
                "{source}"
            );
        }
        assert_eq!(
            offenses("puts $*")[0].message,
            "Prefer `$ARGV` from the stdlib 'English' module (don't forget to require it) or `ARGV` over `$*`."
        );
    }
    #[test]
    fn interpolation_locations_and_english_require_do_not_change_detection() {
        for (source, col) in [("\"#$:\"", 3), ("\"#{$!}\"", 4), ("`#$0`", 3), ("/#$$/", 3)] {
            let found = offenses(source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!((found[0].line, found[0].col), (1, col));
        }
        assert_eq!(offenses("require 'English'\nputs $$\n").len(), 1);
        assert_eq!(offenses("puts $$\nrequire 'English'\n").len(), 1);
        assert_eq!(offenses("puts $*[0]\nputs $*[1]\n").len(), 2);
    }
    #[test]
    fn writes_backrefs_and_already_english_names_are_not_reads_but_aliases_are() {
        for source in [
            "$/ = 'x'",
            "$/ ||= 'x'",
            "$_ &&= 'x'",
            "$0 += 'x'",
            "$0, x = 'x', 1",
            "puts $1; puts $+; puts $&; puts $MATCH; puts $LOAD_PATH; puts $FS; puts $PID; puts $ARGV; puts ARGV",
            "'$/' # $/\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
        assert_eq!(offenses("$/ = $/").len(), 1);
        let found = offenses("alias $custom $/");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].col), (1, 15));
    }

    fn styled(style: Style, source: &str) -> Vec<(u32, u32, String)> {
        let cop = SpecialGlobalVars {
            style,
            ..SpecialGlobalVars::default()
        };
        crate::pipeline::lint_str_with(&[&cop], source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }

    #[test]
    fn perl_and_builtin_styles() {
        assert_eq!(
            styled(Style::Perl, "puts $LOAD_PATH\nputs $:\n"),
            [(1, 6, "Prefer `$:` over `$LOAD_PATH`.".to_owned())]
        );
        assert_eq!(
            styled(Style::Perl, "puts $PID\n"),
            [(1, 6, "Prefer `$$` over `$PID`.".to_owned())]
        );
        assert_eq!(styled(Style::Builtin, "puts $LOAD_PATH\nputs $$\n"), []);
        assert_eq!(
            styled(Style::Builtin, "puts $:\nputs $PID\n"),
            [
                (1, 6, "Prefer `$LOAD_PATH` over `$:`.".to_owned()),
                (2, 6, "Prefer `$$` over `$PID`.".to_owned())
            ]
        );
        let cop = SpecialGlobalVars {
            style: Style::Perl,
            ..SpecialGlobalVars::default()
        };
        crate::cops::testing::assert_correction(&cop, "\"#{$LOAD_PATH}\"\n", "\"#$:\"\n");
        // Without require_english, the English style adds no require.
        let cop = SpecialGlobalVars {
            require_english: false,
            ..SpecialGlobalVars::default()
        };
        crate::cops::testing::assert_correction(&cop, "puts $!\n", "puts $ERROR_INFO\n");
    }
}
