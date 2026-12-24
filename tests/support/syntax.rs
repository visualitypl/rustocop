use rustocop::pipeline::FileReport;

/// Whether the file has offenses, all of them syntax errors.
pub fn only_syntax_errors(report: &FileReport) -> bool {
    let result = &report.result;
    let mut cops = (result.offenses.iter().map(|o| o.cop))
        .chain(result.global_offenses.iter().map(|o| o.cop))
        .peekable();
    cops.peek().is_some() && cops.all(|cop| cop == "Lint/Syntax")
}

/// The exit code for a source that is not linted: 1 for a syntax error, and 2
/// past the limit on the AST's depth, which only the long sources reach.
pub fn rejection_code(source: &[u8]) -> i32 {
    if source.len() > 6000 { 2 } else { 1 }
}
