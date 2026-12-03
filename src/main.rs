//! The rustocop CLI.

use std::{io::Write as _, path::PathBuf};

use anyhow::Context as _;
use clap::Parser;
use rustocop::{baseline, config, cops::Registry, import, output, pipeline};

#[derive(Parser)]
#[command(
    name = "rustocop",
    version,
    about = "A fast Ruby linter and autocorrector, compatible with RuboCop",
    after_help = "rustocop reads the .rubocop.yml that RuboCop would read, or a rustocop.toml when there is one.",
    group = clap::ArgGroup::new("fixing").multiple(true)
)]
struct Cli {
    /// Files or directories to lint.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,

    /// Run only the given cops or departments (comma-separated).
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,

    /// Skip the given cops or departments (comma-separated).
    #[arg(long, value_delimiter = ',')]
    except: Vec<String>,

    /// The config file to use, a .rubocop.yml or a rustocop.toml, instead of the one found.
    #[arg(short = 'c', long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// Output format.
    #[arg(long, value_enum, default_value_t = output::Format::Text)]
    format: output::Format,

    /// Apply the corrections of `rubocop -a` and rewrite files in place.
    #[arg(
        long,
        short = 'a',
        visible_alias = "autocorrect",
        group = "fixing",
        conflicts_with = "stdin"
    )]
    fix: bool,

    /// Also apply the corrections RuboCop marks unsafe, as `rubocop -A` does.
    #[arg(long, short = 'A', group = "fixing", conflicts_with = "stdin")]
    autocorrect_all: bool,

    /// Stop after N correction passes over each file (default: until nothing changes).
    #[arg(long, value_name = "N", requires = "fixing")]
    fix_passes: Option<usize>,

    /// Read source from stdin, as the file at PATH.
    #[arg(long, value_name = "PATH")]
    stdin: Option<PathBuf>,

    /// Skip the files named and --stdin when the config excludes them, and named files that are not Ruby.
    #[arg(long, overrides_with = "force_exclusion")]
    force_exclusion: bool,

    /// Ignored. Editor plugins pass it to RuboCop.
    #[arg(long, hide = true)]
    server: bool,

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

fn real_main() -> i32 {
    let cli = Cli::parse();

    let run = || -> anyhow::Result<i32> {
        if cli.import_rubocop_config {
            return import_rubocop_config(&Registry::new(), cli.config.as_deref());
        }
        // RuboCop's cops and those of the plugins the config loads.
        let (config, registry) = config::ResolvedConfig::load(cli.config.as_deref())?;
        for warning in &config.warnings {
            eprintln!("{warning}");
        }
        if cli.show_ruby_version {
            print(&format!("{}\n", config.ruby_version_report()));
            return Ok(pipeline::EXIT_CLEAN);
        }
        let options = pipeline::RunOptions {
            only: cli.only.clone(),
            except: cli.except.clone(),
            stdin: cli.stdin.clone(),
            fix: cli.fix || cli.autocorrect_all,
            fix_unsafe: cli.autocorrect_all,
            fix_passes: cli.fix_passes,
            force_exclusion: cli.force_exclusion,
        };
        let report = pipeline::run(&cli.paths, &options, &config, &registry)?;
        for warning in &report.config_warnings {
            eprintln!("{warning}");
        }
        eprint!("{}", output::render_internal_errors(&report));
        if cli.write_baseline {
            return write_baseline(report, &cli.paths, &options, &config, &registry);
        }
        let rendered = match cli.format {
            output::Format::Text => output::render_text(&report),
            output::Format::Github => output::render_github(&report),
            output::Format::Offenses => output::render_offenses(&report),
            output::Format::Json => output::render_json(&report, &registry, &config),
        };
        print(&rendered);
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

/// Write `text` to stdout. When the reader has closed the pipe, as `head`
/// does, the text is dropped; `print!` panics there.
fn print(text: &str) {
    let mut stdout = std::io::stdout().lock();
    let written = stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush());
    if let Err(err) = written
        && err.kind() != std::io::ErrorKind::BrokenPipe
    {
        panic!("failed printing to stdout: {err}");
    }
}

/// A cop that a baseline silences can uncover offenses of another cop, so
/// the baseline is checked by linting with it, this many times at most.
const BASELINE_PASSES: usize = 10;

/// Write the baseline config for `report`, the run of `paths` with `config`,
/// and say what it covers. The baseline is added to the config file of the
/// run when there is one. File errors are listed: no config can silence them.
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
        if report.offense_count() == 0 {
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
    for error in &report.errors {
        print(&format!(
            "{}: error: {}\n",
            error.path.display(),
            error.message
        ));
    }
    if baseline.offenses() == 0 {
        print("No offenses; no baseline is needed.\n");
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
        print(&format!(
            "{verb} {}: {}.\n",
            path.display(),
            baseline.summary()
        ));
        let left = report.offense_count();
        if left > 0 {
            print(&format!("Still reported: {left}.\n"));
        }
    }
    Ok(if report.has_errors() {
        pipeline::EXIT_ERRORS
    } else {
        pipeline::EXIT_CLEAN
    })
}

/// Write `text` to the new file `path`; never replace a config, also one
/// written meanwhile.
fn write_new(path: &std::path::Path, text: &str) -> anyhow::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .with_context(|| format!("could not write {}", path.display()))
}

/// Put `text` in place of `existing`, the text of the file `path`.
fn replace(path: &std::path::Path, existing: &str, text: &str) -> anyhow::Result<()> {
    pipeline::replace_file(path, existing.as_bytes(), text.as_bytes())
        .with_context(|| format!("could not update {}", path.display()))
}

/// Write a `rustocop.toml` in the current directory from its `.rubocop.yml`,
/// or the config `file`, and list the settings that are not carried over.
fn import_rubocop_config(
    registry: &Registry,
    file: Option<&std::path::Path>,
) -> anyhow::Result<i32> {
    let path = std::path::Path::new(config::CONFIG_FILE_NAME);
    if path.exists() {
        anyhow::bail!(
            "{} already exists; --import-rubocop-config does not change an existing config",
            path.display()
        );
    }
    let source = file.unwrap_or(std::path::Path::new(import::RUBOCOP_FILE_NAME));
    let import = import::import(source, registry)?;
    if import.toml.is_empty() {
        print(&format!(
            "No setting of {} has a rustocop counterpart; no {} is written.\n",
            import.files.join(" and "),
            path.display()
        ));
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
        print(&format!(
            "Wrote {} from {}.\n",
            path.display(),
            import.files.join(" and ")
        ));
    }
    if !import.dropped.is_empty() {
        print("Not carried over; rustocop has no setting for these:\n");
        for line in &import.dropped {
            print(&format!("  {line}\n"));
        }
    }
    Ok(pipeline::EXIT_CLEAN)
}
