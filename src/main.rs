//! The rustocop CLI.

use std::{
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use clap::{CommandFactory as _, FromArgMatches as _, Parser};
use rustocop::{baseline, config, cops::Registry, import, offense, output, pipeline};

#[derive(Parser)]
#[command(
    name = "rustocop",
    version,
    about = "A fast Ruby linter and autocorrector, compatible with RuboCop",
    after_help = "rustocop reads the .rubocop.yml that RuboCop would read, or a rustocop.toml when there is one.\nThe options in a .rubocop file, then those in RUBOCOP_OPTS, come before the ones given.",
    // As in RuboCop, the last of an option given twice counts.
    args_override_self = true,
    // A long option may be cut short, as in Ruby's OptionParser.
    infer_long_args = true,
    disable_version_flag = true,
    group = clap::ArgGroup::new("fixing").multiple(true)
)]
struct Cli {
    /// Files or directories to lint.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,

    /// Run only the given cops or departments (comma-separated).
    #[arg(long)]
    only: Option<String>,

    /// Skip the given cops or departments (comma-separated).
    #[arg(long)]
    except: Option<String>,

    /// The config file to use, a .rubocop.yml or a rustocop.toml, instead of the one found.
    #[arg(short = 'c', long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// Output format, RuboCop's or rustocop's `text` (the default); repeat for several.
    #[arg(short = 'f', long, value_enum)]
    format: Vec<output::Format>,

    /// Write the output of the format before this option, or of the default one, to FILE.
    #[arg(short = 'o', long, value_name = "FILE")]
    out: Vec<PathBuf>,

    /// Start each message with the name of its cop (RuboCop's default, but in JSON).
    #[arg(short = 'D', long, overrides_with = "no_display_cop_names")]
    display_cop_names: bool,

    /// Leave the cop's name out of each message.
    #[arg(long, overrides_with = "display_cop_names")]
    no_display_cop_names: bool,

    /// End each message with its cop's details.
    #[arg(short = 'E', long)]
    extra_details: bool,

    /// End each message with its cop's style guide and reference links.
    #[arg(short = 'S', long)]
    display_style_guide: bool,

    /// The lowest severity that fails the run (`info` … `fatal`, or its initial), or `autocorrect` (A): any correctable offense.
    #[arg(long, value_name = "SEVERITY")]
    fail_level: Option<String>,

    /// Show only the offenses that fail the run.
    #[arg(long)]
    display_only_fail_level_offenses: bool,

    /// Show only the offenses that have corrections.
    #[arg(long)]
    display_only_correctable: bool,

    /// Show only the offenses that have safe corrections.
    #[arg(long)]
    display_only_safe_correctable: bool,

    /// With `--format junit`, list only the cops that report.
    #[arg(long)]
    display_only_failed: bool,

    /// List the files to inspect, and inspect none.
    #[arg(short = 'L', long)]
    list_target_files: bool,

    /// Run only the Lint cops.
    #[arg(short = 'l', long)]
    lint: bool,

    /// Run only the Layout cops, correcting them as -a does.
    #[arg(short = 'x', long)]
    fix_layout: bool,

    /// Run only the cops that RuboCop marks safe.
    #[arg(long)]
    safe: bool,

    /// Inspect the files in order, and stop after the first that fails the run.
    #[arg(short = 'F', long)]
    fail_fast: bool,

    /// Run the cops that RuboCop has pending, whatever the config says.
    #[arg(long)]
    enable_pending_cops: bool,

    /// Do not run the cops that RuboCop has pending, whatever the config says.
    #[arg(long)]
    disable_pending_cops: bool,

    /// Write the output to stderr.
    #[arg(long)]
    stderr: bool,

    /// Print how long the run took.
    #[arg(long)]
    display_time: bool,

    /// Inspect files on one thread.
    #[arg(long, overrides_with = "parallel")]
    no_parallel: bool,

    /// Ignored: files are inspected in parallel unless --no-parallel.
    #[arg(short = 'P', long, overrides_with = "no_parallel", hide = true)]
    parallel: bool,

    /// Ignored: rustocop has no result cache.
    #[arg(short = 'C', long, value_name = "FLAG", hide = true)]
    cache: Option<String>,

    /// Ignored: rustocop has no result cache.
    #[arg(long, value_name = "DIR", hide = true)]
    cache_root: Option<PathBuf>,

    /// Ignored: rustocop does not colour its output.
    #[arg(long, overrides_with = "no_color", hide = true)]
    color: bool,

    /// Ignored: rustocop does not colour its output.
    #[arg(long, overrides_with = "color", hide = true)]
    no_color: bool,

    /// Ignored, but for showing cop names.
    #[arg(short = 'd', long, hide = true)]
    debug: bool,

    /// Not supported: a warning says the file is not loaded.
    #[arg(short = 'r', long, value_name = "FILE", hide = true)]
    require: Vec<String>,

    /// Not supported: a warning says the plugin is not loaded; a config's `plugins` is.
    #[arg(long, value_name = "PLUGIN", hide = true)]
    plugin: Vec<String>,

    /// Apply the corrections of `rubocop -a` and rewrite files in place.
    #[arg(long, short = 'a', visible_alias = "autocorrect", group = "fixing")]
    fix: bool,

    /// Also apply the corrections RuboCop marks unsafe, as `rubocop -A` does.
    #[arg(long, short = 'A', group = "fixing")]
    autocorrect_all: bool,

    /// Deprecated in RuboCop: `--autocorrect`.
    #[arg(long, group = "fixing", hide = true)]
    auto_correct: bool,

    /// Deprecated in RuboCop: `--autocorrect`.
    #[arg(long, group = "fixing", hide = true)]
    safe_auto_correct: bool,

    /// Deprecated in RuboCop: `--autocorrect-all`.
    #[arg(long, group = "fixing", hide = true)]
    auto_correct_all: bool,

    /// Stop after N correction passes over each file (default: until nothing changes).
    #[arg(long, value_name = "N", requires = "fixing")]
    fix_passes: Option<usize>,

    /// Read source from stdin, as the file at PATH; -a and -A print it corrected.
    #[arg(short = 's', long, value_name = "PATH")]
    stdin: Option<PathBuf>,

    /// Skip the files named and --stdin when the config excludes them, and named files that are not Ruby.
    #[arg(long)]
    force_exclusion: bool,

    /// Leave out the corrections of the cops whose `AutoCorrect` is `contextual`, as RuboCop does while code is edited.
    #[arg(long)]
    editor_mode: bool,

    /// Ignored, like its aliases: options of RuboCop that change no offense.
    #[arg(
        long,
        hide = true,
        aliases = [
            "no-server",
            "raise-cop-error",
            "no-exclude-limit",
            "auto-gen-enforced-style",
            "no-auto-gen-enforced-style",
        ]
    )]
    server: bool,

    /// Print the version.
    #[arg(short = 'v', short_alias = 'V', long, action = clap::ArgAction::Version)]
    version: Option<bool>,

    /// Print the Ruby version that code is checked for, and where it comes from.
    #[arg(long, conflicts_with_all = ["fixing", "stdin"])]
    show_ruby_version: bool,

    /// Write a rustocop.toml, or add to the one there is, to silence the offenses the code has now.
    #[arg(long, conflicts_with_all = ["fixing", "stdin", "only", "except", "show_ruby_version"])]
    write_baseline: bool,

    /// Write a rustocop.toml with the settings of .rubocop.yml that it can hold.
    #[arg(long, conflicts_with_all = ["fixing", "stdin", "only", "except", "show_ruby_version", "write_baseline"])]
    import_rubocop_config: bool,
}

fn main() {
    std::process::exit(real_main());
}

/// The command line with, as RuboCop puts them, the options of the `.rubocop`
/// file of the current directory and those of `RUBOCOP_OPTS` before the rest.
fn arguments() -> anyhow::Result<Vec<OsString>> {
    let mut given = std::env::args_os();
    let mut arguments: Vec<OsString> = given.next().into_iter().collect();
    let file = Path::new(".rubocop");
    if file.exists() && !file.is_dir() {
        let text = std::fs::read_to_string(file).context("could not read .rubocop")?;
        arguments.extend(shell_split(&text)?.into_iter().map(OsString::from));
    }
    if let Some(options) = std::env::var_os("RUBOCOP_OPTS") {
        let options = shell_split(&options.to_string_lossy())?;
        arguments.extend(options.into_iter().map(OsString::from));
    }
    arguments.extend(given);
    Ok(arguments)
}

/// Ruby's `Shellwords.shellsplit`.
fn shell_split(line: &str) -> anyhow::Result<Vec<String>> {
    let space = |c: char| matches!(c, ' ' | '\t'..='\r');
    let unmatched = || anyhow::anyhow!("Unmatched quote: {line:?}");
    let mut words = Vec::new();
    let mut word = String::new();
    let mut rest = line.trim_start_matches(space);
    while let Some(first) = rest.chars().next() {
        match first {
            '\'' => {
                let (quoted, after) = rest[1..].split_once('\'').ok_or_else(unmatched)?;
                word.push_str(quoted);
                rest = after;
            }
            '"' => {
                let mut chars = rest[1..].chars();
                loop {
                    match chars.next().ok_or_else(unmatched)? {
                        '"' => break,
                        '\\' => {
                            let escaped = chars.next().ok_or_else(unmatched)?;
                            if !matches!(escaped, '$' | '`' | '"' | '\\' | '\n') {
                                word.push('\\');
                            }
                            word.push(escaped);
                        }
                        c => word.push(c),
                    }
                }
                rest = chars.as_str();
            }
            '\\' => {
                let mut chars = rest[1..].chars();
                match chars.next() {
                    Some('\n') => word.push_str("\\\n"),
                    Some(escaped) => word.push(escaped),
                    None => word.push('\\'),
                }
                rest = chars.as_str();
            }
            _ => {
                let end = rest
                    .find(|c| space(c) || matches!(c, '\\' | '\'' | '"'))
                    .unwrap_or(rest.len());
                word.push_str(&rest[..end]);
                rest = &rest[end..];
            }
        }
        if rest.is_empty() || rest.starts_with(space) {
            words.push(std::mem::take(&mut word));
            rest = rest.trim_start_matches(space);
        }
    }
    Ok(words)
}

/// The names of `--only` or `--except`, split as Ruby's `split(',')`: none
/// for the empty ones at the end, but one for an empty list.
fn cop_names(list: &str) -> Vec<String> {
    if list.is_empty() {
        return vec![String::new()];
    }
    let list = list.trim_end_matches(',');
    if list.is_empty() {
        return Vec::new();
    }
    list.split(',').map(str::to_owned).collect()
}

fn real_main() -> i32 {
    let arguments = match arguments() {
        Ok(arguments) => arguments,
        Err(err) => {
            eprintln!("error: {err:#}");
            return pipeline::EXIT_ERRORS;
        }
    };
    let matches = Cli::command().get_matches_from(arguments);
    let mut cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(err) => err.exit(),
    };
    for (given, old, new) in [
        (cli.auto_correct, "auto-correct", "autocorrect"),
        (cli.safe_auto_correct, "safe-auto-correct", "autocorrect"),
        (cli.auto_correct_all, "auto-correct-all", "autocorrect-all"),
    ] {
        if given {
            eprintln!("--{old} is deprecated; use --{new} instead.");
        }
    }
    cli.fix |= cli.auto_correct || cli.safe_auto_correct;
    cli.autocorrect_all |= cli.auto_correct_all;

    let run = || -> anyhow::Result<i32> {
        if cli.import_rubocop_config {
            return import_rubocop_config(&Registry::new(), cli.config.as_deref());
        }
        let started = std::time::Instant::now();
        // `--fail-level`: a severity, or `autocorrect`, which leaves the
        // config's as the severity that fails. As RuboCop's option parser
        // takes them: a name, an initial, or the start of one name.
        let fail_level = cli.fail_level.as_deref().map(|name| {
            const LEVELS: [&str; 7] = [
                "info",
                "refactor",
                "convention",
                "warning",
                "error",
                "fatal",
                "autocorrect",
            ];
            let mut started = LEVELS.iter().filter(|level| level.starts_with(name));
            match (
                offense::Severity::parse(name),
                started.next(),
                started.next(),
            ) {
                (Some(severity), ..) => Ok(severity.as_str()),
                _ if name == "A" => Ok("autocorrect"),
                (None, Some(level), None) if !name.is_empty() => Ok(*level),
                _ => Err(anyhow::anyhow!(
                    "invalid argument: --fail-level {name}\nFor usage information, use --help"
                )),
            }
        });
        let fail_level = fail_level.transpose()?;
        let fail_on_correctable = fail_level == Some("autocorrect");
        let mut only = match cli.only.as_deref().map(cop_names) {
            // RuboCop's `--only` always names Lint/Syntax, which alone is
            // left of a list without a name.
            Some(names) if names.is_empty() => vec!["Lint/Syntax".to_owned()],
            names => names.unwrap_or_default(),
        };
        let except = cli.except.as_deref().map(cop_names).unwrap_or_default();
        // RuboCop's `--only` replaces the department of a `-l` or `-x` before
        // it, and one after it adds to it.
        let after_only = |option: &str| {
            cli.only.is_none() || matches.index_of(option) > matches.index_of("only")
        };
        if cli.lint && after_only("lint") {
            only.push("Lint".to_owned());
        }
        if cli.fix_layout && after_only("fix_layout") {
            only.push("Layout".to_owned());
        }
        // RuboCop's `validate_compatibility`, in its order, before the config.
        let names = |names: &[String], cop: &str| {
            (names.iter()).any(|name| name == cop || cop.split_once('/').unwrap().1 == name)
        };
        // `--only` adds Lint/Syntax to its cops, as in RuboCop; `-x` does not.
        let hide_syntax_errors = except.iter().any(|name| name == "Lint")
            || cli.fix_layout && !cli.lint && cli.only.is_none();
        if names(&only, "Lint/RedundantCopDisableDirective") {
            anyhow::bail!("Lint/RedundantCopDisableDirective cannot be used with --only.");
        }
        if names(&except, "Lint/Syntax") {
            anyhow::bail!("Syntax checking cannot be turned off.");
        }
        if cli.fix && cli.autocorrect_all {
            anyhow::bail!(
                "Error: Both safe and unsafe autocorrect options are specified, use only one."
            );
        }
        let last_format = matches
            .get_raw("format")
            .and_then(|mut raw| raw.next_back());
        let display_only_correctable =
            cli.display_only_correctable || cli.display_only_safe_correctable;
        if cli.display_only_failed && last_format.is_none_or(|format| format != "junit") {
            anyhow::bail!("--display-only-failed can only be used together with --format junit.");
        }
        if cli.display_only_failed && display_only_correctable {
            anyhow::bail!(
                "--display-only-failed cannot be used together with other display options."
            );
        }
        if (cli.fix || cli.autocorrect_all || cli.fix_layout) && display_only_correctable {
            anyhow::bail!("--autocorrect cannot be used with --display-only-[safe-]correctable.");
        }
        // RuboCop's cops and those of the plugins the config loads.
        let (mut config, registry) = config::ResolvedConfig::load(cli.config.as_deref())?;
        for warning in &config.warnings {
            eprintln!("{warning}");
        }
        for file in cli.require.iter().chain(&cli.plugin) {
            eprintln!("Warning: rustocop does not load {file}; it is ignored.");
        }
        if cli.no_parallel {
            let _ = rayon::ThreadPoolBuilder::new()
                .num_threads(1)
                .build_global();
        }
        // RuboCop lets --disable-pending-cops win.
        let pending_cops = if cli.disable_pending_cops {
            Some(false)
        } else if cli.enable_pending_cops {
            Some(true)
        } else {
            None
        };
        config.pending_cops = pending_cops.or(config.pending_cops);
        let outputs = outputs(&cli, &matches, config.default_formatter);
        config.editor_mode = cli.editor_mode;
        config.safe_cops = cli.safe;
        if let Some(level) = fail_level.filter(|level| *level != "autocorrect") {
            config.fail_level = offense::Severity::parse(level).expect("a severity's name");
        }
        if cli.show_ruby_version {
            print(&format!("{}\n", config.ruby_version_report()), false);
            return Ok(pipeline::EXIT_CLEAN);
        }
        let options = pipeline::RunOptions {
            only,
            except,
            stdin: cli.stdin.clone(),
            fix: cli.fix || cli.autocorrect_all || cli.fix_layout,
            // `-x` corrects as `-A` does, but only Layout.
            fix_unsafe: cli.autocorrect_all || cli.fix_layout,
            fix_passes: cli.fix_passes,
            force_exclusion: cli.force_exclusion,
            list_targets: cli.list_target_files,
            // A baseline lints every file.
            fail_fast: cli.fail_fast && !cli.write_baseline,
            pending_cops,
            fail_on_correctable,
            hide_syntax_errors,
            // A baseline silences every offense, shown or not.
            display: if cli.write_baseline {
                pipeline::Display::All
            } else if cli.display_only_fail_level_offenses {
                pipeline::Display::FailLevel
            } else if cli.display_only_safe_correctable {
                pipeline::Display::SafeCorrectable
            } else if cli.display_only_correctable {
                pipeline::Display::Correctable
            } else {
                pipeline::Display::All
            },
            list_cops: outputs
                .iter()
                .any(|(format, _)| matches!(format, output::Format::Junit)),
        };
        let report = pipeline::run(&cli.paths, &options, &config, &registry)?;
        // RuboCop's `maybe_print_corrected_source`: the source of `--stdin`
        // after a line of `=`, but not for the formats that tools read.
        let print_corrected_source = || {
            const INTEGRATION_FORMATS: [&str; 8] =
                ["h", "html", "j", "json", "ju", "junit", "sa", "sarif"];
            let integration = last_format
                .is_some_and(|format| INTEGRATION_FORMATS.iter().any(|name| format == *name));
            if let Some(source) = report.stdin_source.as_ref().filter(|_| options.fix)
                && !integration
            {
                print(&format!("{}\n", "=".repeat(20)), cli.stderr);
                print(source, false);
            }
        };
        if cli.list_target_files {
            let mut listed = String::new();
            for path in &report.inspected {
                listed.push_str(&format!("{}\n", path.display()));
            }
            print(&listed, cli.stderr);
            print_corrected_source();
            return Ok(pipeline::EXIT_CLEAN);
        }
        for warning in &report.config_warnings {
            eprintln!("{warning}");
        }
        eprint!("{}", output::render_internal_errors(&report));
        if cli.write_baseline {
            return write_baseline(report, &cli.paths, &options, &config, &registry);
        }
        // RuboCop's `display_cop_names?`: `-D`, else not when the last
        // `--format` given is spelled `json`, else `DisplayCopNames`.
        let display_cop_names = if cli.debug || cli.display_cop_names {
            true
        } else if cli.no_display_cop_names {
            false
        } else {
            last_format.is_none_or(|format| format != "json") && config.display_cop_names
        };
        let annotations = (
            cli.extra_details || config.extra_details,
            cli.display_style_guide || config.display_style_guide,
        );
        for (format, out) in &outputs {
            let rendered = output::render(
                *format,
                &report,
                &config,
                display_cop_names,
                annotations,
                cli.display_only_failed,
            )?;
            match out {
                Some(path) => {
                    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
                        std::fs::create_dir_all(dir)
                            .with_context(|| format!("could not create {}", dir.display()))?;
                    }
                    std::fs::write(path, rendered)
                        .with_context(|| format!("could not write {}", path.display()))?;
                }
                None => print(&rendered, cli.stderr),
            }
        }
        if let Some(path) = &report.missing {
            eprintln!("Error: No such file or directory: {}", path.display());
        }
        if outputs.iter().any(|(format, _)| format.hides_file_errors()) {
            let hidden = report.errors.iter().filter(|e| e.position.is_none());
            eprint!("{}", output::render_file_errors(hidden));
        }
        print_corrected_source();
        // RuboCop's `elapsed_time.round(5)`, on stdout.
        if cli.display_time || cli.debug {
            let seconds = (started.elapsed().as_secs_f64() * 1e5).round() / 1e5;
            print(&format!("Finished in {seconds:?} seconds\n"), false);
        }
        Ok(report.exit_code())
    };

    match run() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err:#}");
            pipeline::EXIT_ERRORS
        }
    }
}

/// Each format and the file it goes to, as RuboCop pairs them: an `--out`
/// is for the `--format` before it, or for the default format when it comes
/// first.
fn outputs(
    cli: &Cli,
    matches: &clap::ArgMatches,
    default: output::Format,
) -> Vec<(output::Format, Option<PathBuf>)> {
    let formats: Vec<usize> = matches
        .indices_of("format")
        .map(Iterator::collect)
        .unwrap_or_default();
    let outs: Vec<usize> = matches
        .indices_of("out")
        .map(Iterator::collect)
        .unwrap_or_default();
    let mut outputs: Vec<(output::Format, Option<PathBuf>)> = Vec::new();
    let mut leading = None;
    let mut next_format = 0;
    for (index, path) in outs.iter().zip(&cli.out) {
        while next_format < formats.len() && formats[next_format] < *index {
            outputs.push((cli.format[next_format], None));
            next_format += 1;
        }
        match outputs.last_mut() {
            Some((_, out @ None)) => *out = Some(path.clone()),
            Some(_) => {}
            None => leading = leading.or(Some(path.clone())),
        }
    }
    outputs.extend(
        cli.format[next_format..]
            .iter()
            .map(|format| (*format, None)),
    );
    if outputs.is_empty() {
        outputs.push((default, leading));
    }
    outputs
}

/// Write `text` to stdout, or to stderr with `--stderr`. When the reader has
/// closed the pipe, as `head` does, the text is dropped; any other failure,
/// such as a full disk, ends the run.
fn print(text: &(impl AsRef<[u8]> + ?Sized), stderr: bool) {
    let text = text.as_ref();
    let written = if stderr {
        let mut stderr = std::io::stderr().lock();
        stderr.write_all(text).and_then(|()| stderr.flush())
    } else {
        let mut stdout = std::io::stdout().lock();
        stdout.write_all(text).and_then(|()| stdout.flush())
    };
    if let Err(err) = written
        && err.kind() != std::io::ErrorKind::BrokenPipe
    {
        eprintln!("error: could not write the output: {err}");
        std::process::exit(pipeline::EXIT_ERRORS);
    }
}

/// A cop that a baseline silences can uncover offenses of another cop, so
/// the baseline is checked by linting with it, this many times at most.
const BASELINE_PASSES: usize = 10;

/// Write the baseline config for `report`, the run of `paths` with `config`,
/// and say what it covers. The baseline is added to the config file of the
/// run when there is one. Syntax errors and file errors are listed: no config
/// can silence them.
fn write_baseline(
    mut report: pipeline::RunReport,
    paths: &[PathBuf],
    options: &pipeline::RunOptions,
    config: &config::ResolvedConfig,
    registry: &Registry,
) -> anyhow::Result<i32> {
    if let Some(file) = &config.rubocop_file {
        anyhow::bail!(
            "--write-baseline writes a {}, which would take the place of {}",
            config::CONFIG_FILE_NAME,
            file.display()
        );
    }
    if let Some(path) = &report.missing {
        anyhow::bail!("No such file or directory: {}", path.display());
    }
    // With a rustocop.toml, the `.rubocop.yml` of a folder plays no part.
    if !report.folder_configs.is_empty() {
        let files: Vec<String> = report
            .folder_configs
            .iter()
            .map(|file| {
                rustocop::discovery::display_path(file, &config.root)
                    .display()
                    .to_string()
            })
            .collect();
        anyhow::bail!(
            "--write-baseline writes a {}, with which rustocop would not read {}",
            config::CONFIG_FILE_NAME,
            files.join(", ")
        );
    }
    let path = &config.root.join(config::CONFIG_FILE_NAME);
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => anyhow::bail!("could not read {}: {err}", path.display()),
    };
    let with_baseline = |baseline: &baseline::Baseline| {
        baseline
            .added_to(existing.as_deref().unwrap_or_default())
            .with_context(|| format!("could not add a baseline to {}", path.display()))
    };
    let mut baseline = baseline::Baseline::default();
    for _ in 0..BASELINE_PASSES {
        if report.offense_count() == report.syntax_error_count() {
            break;
        }
        baseline.add(&report, &config.root);
        // Silencing a cop can make another one report, for example a
        // `rubocop:disable` comment that is now redundant: lint with the
        // baseline and add what is left, until a run is clean.
        let raw = toml::from_str(&with_baseline(&baseline)?).context("invalid baseline config")?;
        let mut next = config::ResolvedConfig::resolve(raw, Some(path), registry)?;
        next.ruby_version = config.ruby_version;
        next.ruby_version_source = config.ruby_version_source.clone();
        report = pipeline::run(paths, options, &next, registry)?;
    }
    print(&output::render_syntax_errors(&report), false);
    print(&output::render_file_errors(&report.errors), false);
    if baseline.offenses() == 0 {
        print("No offenses; no baseline is needed.\n", false);
    } else {
        let text = with_baseline(&baseline)?;
        match &existing {
            None => write_new(path, &text)?,
            Some(existing) => replace(path, existing, &text)?,
        }
        let verb = if existing.is_some() {
            "Updated"
        } else {
            "Wrote"
        };
        print(
            &format!("{verb} {}: {}.\n", path.display(), baseline.summary()),
            false,
        );
        let left = report.offense_count() - report.syntax_error_count();
        if left > 0 {
            print(&format!("Still reported: {left}.\n"), false);
        }
    }
    Ok(if report.has_errors() {
        pipeline::EXIT_ERRORS
    } else if report.syntax_error_count() > 0 {
        pipeline::EXIT_OFFENSES
    } else {
        pipeline::EXIT_CLEAN
    })
}

/// Write `text` to the new file `path`; never replace a config, also one
/// written meanwhile.
fn write_new(path: &Path, text: &str) -> anyhow::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .with_context(|| format!("could not write {}", path.display()))
}

/// Put `text` in place of `existing`, the text of the file `path`.
fn replace(path: &Path, existing: &str, text: &str) -> anyhow::Result<()> {
    pipeline::replace_file(path, existing.as_bytes(), text.as_bytes())
        .with_context(|| format!("could not update {}", path.display()))
}

/// Write a `rustocop.toml` in the current directory from its `.rubocop.yml`,
/// or the config `file`, and list the settings that are not carried over.
fn import_rubocop_config(registry: &Registry, file: Option<&Path>) -> anyhow::Result<i32> {
    let path = Path::new(config::CONFIG_FILE_NAME);
    if path.exists() {
        anyhow::bail!(
            "{} already exists; --import-rubocop-config does not change an existing config",
            path.display()
        );
    }
    let source = file.unwrap_or(Path::new(import::RUBOCOP_FILE_NAME));
    let import = import::import(source, registry)?;
    if import.toml.is_empty() {
        print(
            &format!(
                "No setting of {} has a rustocop counterpart; no {} is written.\n",
                import.files.join(" and "),
                path.display()
            ),
            false,
        );
    } else {
        // The config must be one that rustocop loads.
        let raw: config::RawConfig =
            toml::from_str(&import.toml).context("invalid imported config")?;
        let with_plugins = Registry::with_plugins(&raw.plugins);
        let registry = if raw.plugins.is_empty() {
            registry
        } else {
            &with_plugins
        };
        config::ResolvedConfig::resolve(raw, Some(path), registry)?;
        write_new(path, &import.toml)?;
        print(
            &format!(
                "Wrote {} from {}.\n",
                path.display(),
                import.files.join(" and ")
            ),
            false,
        );
    }
    if !import.dropped.is_empty() {
        print(
            "Not carried over; rustocop has no setting for these:\n",
            false,
        );
        for line in &import.dropped {
            print(&format!("  {line}\n"), false);
        }
    }
    Ok(pipeline::EXIT_CLEAN)
}
