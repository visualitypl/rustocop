//! The lint pipeline: discover files, parse, run cops, filter offenses.

use std::{
    collections::{HashMap, HashSet},
    fmt, fs,
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use rayon::prelude::*;

use crate::{
    config::{FolderConfigs, ResolvedConfig},
    cops::{Registry, run_cops_with_corrections, select_active},
    discovery::collect_files,
    isolation::{CaughtPanic, QuietPanics, catch},
    offense::{GlobalOffense, Offense, Severity},
    source::{SourceFile, SuppliedInputMetadata},
};

/// CLI-selected run options.
#[derive(Debug, Default, Clone)]
pub struct RunOptions {
    /// `--only`: cop or department names.
    pub only: Vec<String>,
    /// `--except`: cop or department names.
    pub except: Vec<String>,
    /// `--stdin PATH`: read source from stdin, display it as PATH.
    pub stdin: Option<PathBuf>,
    /// `--fix`: apply safe corrections to files, repeating passes until
    /// nothing changes.
    pub fix: bool,
    /// `-A`: with `fix`, also apply the corrections of cops whose
    /// corrections RuboCop marks unsafe ([`crate::cops::Cop::unsafe_fixes`]).
    pub fix_unsafe: bool,
    /// `--fix-passes N`: stop after N passes without an error. `None` runs
    /// up to [`MAX_CORRECTION_PASSES`] and reports files that do not settle.
    pub fix_passes: Option<usize>,
    /// `--force-exclusion`: the config's excludes apply to the files named
    /// and to `--stdin` too.
    pub force_exclusion: bool,
    /// `-L`: find the files to inspect, and inspect none.
    pub list_targets: bool,
    /// `-F`: inspect the files in order and stop after the first that fails
    /// the run.
    pub fail_fast: bool,
    /// `--enable-pending-cops` (`true`) or `--disable-pending-cops`.
    pub pending_cops: Option<bool>,
    /// `--fail-level autocorrect`: a correctable offense fails the run.
    pub fail_on_correctable: bool,
    /// Show no syntax errors: the options select Lint/Syntax out.
    pub hide_syntax_errors: bool,
    /// `--display-only-*`: the offenses shown, which alone fail the run.
    pub display: Display,
    /// `--format junit`: the report lists the cops of each file's config.
    pub list_cops: bool,
}

/// The offenses a run shows (RuboCop's `offense_displayed?`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Display {
    #[default]
    All,
    /// `--display-only-fail-level-offenses`.
    FailLevel,
    /// `--display-only-safe-correctable`.
    SafeCorrectable,
    /// `--display-only-correctable`.
    Correctable,
}

/// The most correction passes one `--fix` run makes over a file.
pub const MAX_CORRECTION_PASSES: usize = 200;

/// Exit code: clean run.
pub const EXIT_CLEAN: i32 = 0;
/// Exit code: offenses detected.
pub const EXIT_OFFENSES: i32 = 1;
/// Exit code: errors (bad config, files that could not be read, corrected or
/// written, internal errors). A syntax error is an offense, as in RuboCop.
pub const EXIT_ERRORS: i32 = 2;

/// The outcome of a run.
#[derive(Debug, Default)]
pub struct RunReport {
    /// How many files were inspected.
    pub files_inspected: usize,
    /// How many files the run had to inspect, as RuboCop's formatters count
    /// them at the start; `-F` may inspect fewer.
    pub target_count: usize,
    /// Whether an offense shown fails the run (RuboCop's
    /// `considered_failure?`).
    pub failed: bool,
    /// Whether this was a `--fix` run (also controls summary wording).
    pub fix: bool,
    /// Whether the fixes were `-A`'s, unsafe ones too.
    pub fix_unsafe: bool,
    /// Number of corrections successfully written to disk.
    pub corrections_applied: usize,
    /// Offense lists, one per inspected file with findings, in the order of
    /// the run's targets.
    pub results: Vec<FileResult>,
    /// Errors encountered while linting, sorted by path.
    pub errors: Vec<LintError>,
    /// Panics caught while linting, sorted by path (in run order within a
    /// file). Reported on stderr.
    pub internal_errors: Vec<InternalError>,
    /// The warnings of the configs of folders that have their own.
    pub config_warnings: Vec<String>,
    /// The `.rubocop.yml` of the folders that have their own, which the run
    /// used besides its config.
    pub folder_configs: Vec<PathBuf>,
    /// The paths, as the output shows them, of every file inspected, in the
    /// order of the run.
    pub inspected: Vec<PathBuf>,
    /// With [`RunOptions::list_cops`], the index in `cops` of the config of
    /// each file in `inspected`.
    pub inspected_cops: Vec<usize>,
    /// With [`RunOptions::list_cops`], the cops that each config enables
    /// ([`enabled_cops`]): the run's, then each folder's.
    pub cops: Vec<Vec<&'static str>>,
    /// The error that ended the run at a file, as RuboCop's does: the files
    /// after it were not inspected.
    pub stopped: Option<String>,
    /// With `--stdin`, the source read, corrected in a fix run.
    pub stdin_source: Option<Vec<u8>>,
    /// The lowest severity of an offense that fails the run, as the config
    /// sets it (`AllCops: FailLevel`); `None` for RuboCop's default,
    /// `refactor`.
    pub fail_level: Option<Severity>,
}

/// Offenses for one file.
#[derive(Debug)]
pub struct FileResult {
    /// The file's display path: relative to the config's folder, or as
    /// given for a file outside it.
    pub path: PathBuf,
    /// The path the output shows: relative to the current directory, or
    /// absolute outside it, as RuboCop shows it.
    pub shown: PathBuf,
    /// The offenses found in it, sorted by (line, column, cop name, message).
    pub offenses: Vec<Offense>,
    /// Nonfatal whole-file findings, with no invented source positions or edits.
    /// Sorted by (cop name, message), rendered before located findings.
    pub global_offenses: Vec<GlobalOffense>,
    /// The offenses that a fix run corrected, each where it was in the pass
    /// that corrected it and with its line there, as RuboCop lists them.
    pub corrected: Vec<(Offense, String)>,
}

/// An error for one file (it could not be read, corrected or written, or its
/// AST is too deep). The run continues.
#[derive(Debug)]
pub struct LintError {
    /// The file's path, as the output shows it.
    pub path: PathBuf,
    /// The 1-based (line, column) of a depth error; `None` for the others,
    /// which concern the whole file.
    pub position: Option<(u32, u32)>,
    /// What went wrong.
    pub message: String,
}

/// A panic caught while linting one file: a bug in rustocop, usually in a
/// cop. The run continues; a panicking cop sits out the rest of the file and
/// the other cops' offenses are reported as usual.
#[derive(Debug)]
pub struct InternalError {
    /// The file's path, as the output shows it.
    pub path: PathBuf,
    /// The cop that panicked; `None` for a panic outside any cop.
    pub cop: Option<&'static str>,
    /// The 1-based (line, column) of the node the cop was checking, if any.
    pub position: Option<(u32, u32)>,
    /// The panic.
    pub panic: CaughtPanic,
}

/// `path:line:col: internal error: Cop/Name panicked: message (at src/...)`,
/// shaped like the other per-file errors. Excludes the backtrace.
impl fmt::Display for InternalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.path.display())?;
        if let Some((line, col)) = self.position {
            write!(f, ":{line}:{col}")?;
        }
        let culprit = self.cop.unwrap_or("rustocop");
        write!(
            f,
            ": internal error: {culprit} panicked: {}",
            self.panic.message
        )?;
        if let Some(location) = &self.panic.location {
            write!(f, " (at {location})")?;
        }
        Ok(())
    }
}

/// Everything linting one file produced.
#[derive(Debug)]
pub struct FileReport {
    /// Number of corrections successfully written to this file.
    pub corrections_applied: usize,
    /// The file's offenses.
    pub result: FileResult,
    /// Read, depth, correction-validation or write errors. Read and initial
    /// depth errors prevent cops from running.
    pub errors: Vec<LintError>,
    /// The corrected source of an input that is not a file on disk.
    pub corrected_source: Option<Vec<u8>>,
    /// Panics caught while linting the file.
    pub internal_errors: Vec<InternalError>,
    /// Warnings about the config that the file's offenses bring out.
    pub warnings: Vec<String>,
    /// An error that ends the run, as it does in RuboCop.
    fatal: Option<String>,
    /// Whether cops failed as they do in RuboCop, which fails the run.
    cops_failed: bool,
    /// Offenses that a directive disables, whose corrections apply still.
    disabled: Vec<Offense>,
    /// The edits of the corrections made of several.
    separate_edits: crate::corrections::SeparateEdits,
}

impl FileReport {
    /// A report with no offenses and no errors yet.
    fn empty(display_path: &Path) -> Self {
        FileReport {
            corrections_applied: 0,
            result: FileResult {
                path: display_path.to_path_buf(),
                shown: display_path.to_path_buf(),
                offenses: Vec::new(),
                global_offenses: Vec::new(),
                corrected: Vec::new(),
            },
            errors: Vec::new(),
            corrected_source: None,
            internal_errors: Vec::new(),
            warnings: Vec::new(),
            fatal: None,
            cops_failed: false,
            disabled: Vec::new(),
            separate_edits: Default::default(),
        }
    }

    /// Whether the file could not be linted in full: it has a syntax error or
    /// any other error.
    fn rejected(&self) -> bool {
        let syntax = crate::cops::lint::syntax::NAME;
        !self.errors.is_empty()
            || !self.internal_errors.is_empty()
            || self.result.offenses.iter().any(|o| o.cop == syntax)
            || self.result.global_offenses.iter().any(|o| o.cop == syntax)
    }
}

impl FileReport {
    /// Report nothing of the file but `error`, which ends the run or else is
    /// one of its cops.
    fn fail(&mut self, error: String, ends_run: bool) {
        self.result.offenses.clear();
        self.result.global_offenses.clear();
        if ends_run {
            self.fatal = Some(error);
        } else {
            self.warnings.push(format!("An error occurred: {error}"));
            self.cops_failed = true;
        }
    }
}

impl RunReport {
    /// Total offense count.
    pub fn offense_count(&self) -> usize {
        self.results
            .iter()
            .map(|r| r.offenses.len() + r.global_offenses.len())
            .sum()
    }

    /// How many of the offenses are syntax errors.
    pub fn syntax_error_count(&self) -> usize {
        let syntax = crate::cops::lint::syntax::NAME;
        self.results
            .iter()
            .map(|r| {
                r.offenses.iter().filter(|o| o.cop == syntax).count()
                    + r.global_offenses.iter().filter(|o| o.cop == syntax).count()
            })
            .sum()
    }

    /// Whether the run hit any errors, internal ones included.
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty() || !self.internal_errors.is_empty()
    }

    /// The process exit code: errors win over offenses that fail the run.
    pub fn exit_code(&self) -> i32 {
        if self.has_errors() || self.stopped.is_some() {
            EXIT_ERRORS
        } else if self.failed {
            EXIT_OFFENSES
        } else {
            EXIT_CLEAN
        }
    }
}

/// RuboCop's `registry.enabled(config)`, as `--format junit` lists it: the
/// cops that the config enables, whatever Ruby they need, and those that
/// `--only` names, but not `--except`'s, in the order of RuboCop's registry.
pub fn enabled_cops(
    registry: &Registry,
    config: &ResolvedConfig,
    only: &[String],
    except: &[String],
) -> Vec<&'static str> {
    let order: HashMap<&str, usize> = (crate::source::registry_order::REGISTRY_ORDER.iter())
        .enumerate()
        .map(|(index, name)| (*name, index))
        .collect();
    // RuboCop's `--only` also names Lint/Syntax.
    let named =
        |cop: &str| only.iter().any(|name| name == cop) || !only.is_empty() && cop == "Lint/Syntax";
    let own = registry
        .cops()
        .iter()
        .filter(|cop| named(cop.name()) || crate::cops::configured_enabled(cop.as_ref(), config));
    let extension = config.extension_cops.cops.iter().filter(|cop| cop.enabled);
    let mut cops: Vec<&'static str> = (own.map(|cop| cop.name()))
        .chain(extension.map(|cop| cop.name))
        .filter(|cop| {
            (only.is_empty() || named(cop) || only.iter().any(|name| selects(name, cop)))
                && !except.iter().any(|name| selects(name, cop))
        })
        .collect();
    // The plugins' cops come after RuboCop's own, in their registry order.
    cops.sort_by_key(|cop| order.get(cop).copied().unwrap_or(usize::MAX));
    cops.dedup();
    cops
}

/// Whether CLI selector `name` names `cop` or its department.
fn selects(name: &str, cop: &str) -> bool {
    name == cop || name == crate::directives::comments::department(cop)
}

/// RuboCop's `qualify_option_cop_names`: `names`, given with `flag`, with the
/// department of each cop named without its own, which RuboCop warns about.
fn qualified_names(
    flag: &str,
    names: &[String],
    registry: &Registry,
    config: &ResolvedConfig,
) -> Result<Vec<String>> {
    let short = |cop: &str| cop.rsplit('/').next().unwrap_or_default().to_owned();
    let mut cops: Vec<&str> = (registry.cops().iter().map(|cop| cop.name()))
        .chain(config.extension_cops.cops.iter().map(|cop| cop.name))
        .collect();
    cops.sort_unstable();
    cops.dedup();
    let qualified = |name: &String| {
        // RuboCop's `Badge.parse`.
        let badge = crate::directives::names::badge(name);
        if !badge.contains('/') && cops.iter().any(|cop| short(cop) == *name) {
            eprintln!("{flag} option: Warning: no department given for {name}.");
        }
        if cops.contains(&&*badge) {
            return Ok(name.clone());
        }
        let found: Vec<&str> = (cops.iter().copied())
            .filter(|cop| short(cop) == short(&badge))
            .collect();
        match found[..] {
            [] => Ok(name.clone()),
            [cop] => {
                if badge.contains('/') {
                    eprintln!(
                        "{flag} option: Warning: {badge} has the wrong namespace - replace it with {cop}"
                    );
                }
                Ok(cop.to_owned())
            }
            _ => bail!(
                "Ambiguous cop name `{badge}` used in {flag} option needs department qualifier. Did you mean {}?",
                found.join(" or ")
            ),
        }
    };
    names.iter().map(qualified).collect()
}

/// Reject every selector that matches no registered cop, even if other
/// selectors match or configuration would disable the selected cops. The
/// cops of the config's extensions are registered in RuboCop.
fn validate_selections(
    options: &RunOptions,
    registry: &Registry,
    config: &ResolvedConfig,
) -> Result<()> {
    let extension = &config.extension_cops;
    for (flag, names) in [("--only", &options.only), ("--except", &options.except)] {
        for name in names {
            let matches = registry.cops().iter().any(|cop| selects(name, cop.name()))
                || extension.cops.iter().any(|cop| selects(name, cop.name));
            if !matches {
                let suggestion = registry
                    .suggest_name(name)
                    .map(|name| format!("; did you mean `{name}`?"))
                    .unwrap_or_default();
                bail!("unknown cop or department `{name}` in {flag}{suggestion}");
            }
        }
    }
    Ok(())
}

/// Run rustocop over the given paths. As in RuboCop, invalid selectors fail
/// a run that has a file to inspect, before any is.
pub fn run(
    paths: &[PathBuf],
    options: &RunOptions,
    config: &ResolvedConfig,
    registry: &Registry,
) -> Result<RunReport> {
    if options.fix_passes == Some(0) {
        bail!("--fix-passes must be at least 1");
    }
    let passes = options.fix.then(|| {
        options.fix_passes.map_or(
            Passes {
                max: MAX_CORRECTION_PASSES,
                explicit: false,
                unsafe_fixes: options.fix_unsafe,
            },
            |max| Passes {
                max,
                explicit: true,
                unsafe_fixes: options.fix_unsafe,
            },
        )
    });

    let cwd = config.cwd()?;
    let mut selection = crate::discovery::Selection::of(config, &cwd, options.force_exclusion);
    selection.newest_first = options.fail_fast;
    // RuboCop's `ConfigStore`: a folder walked, and a file, run with the
    // `.rubocop.yml` of their folder, the nearest one, when that is not the
    // run's.
    let mut folders = FolderConfigs::new(config, registry, &cwd);
    let mut stdin_source = None;
    let mut targets: Vec<(PathBuf, PathBuf, Option<Vec<u8>>)> =
        if let Some(stdin_path) = &options.stdin {
            let mut bytes = Vec::new();
            std::io::stdin()
                .read_to_end(&mut bytes)
                .context("could not read source from stdin")?;
            stdin_source = Some(bytes.clone());
            let display_path = crate::discovery::display_path(stdin_path, &config.root);
            if options.force_exclusion && selection.excluded(stdin_path) {
                Vec::new()
            } else {
                vec![(stdin_path.clone(), display_path, Some(bytes))]
            }
        } else {
            collect_files(paths, &selection, &mut folders)?
                .into_iter()
                .map(|read_path| {
                    let display_path = crate::discovery::display_path(&read_path, &config.root);
                    (read_path, display_path, None)
                })
                .collect()
        };
    let target_count = targets.len();

    let mut options = options.clone();
    let mut stopped = None;
    if target_count > 0 && !options.list_targets {
        options.only = qualified_names("--only", &options.only, registry, config)?;
        options.except = qualified_names("--except", &options.except, registry, config)?;
        validate_selections(&options, registry, config)?;
        // RuboCop stops at the first file that is not there. Only a path
        // named, or one that a glob named finds, can be such a file.
        if options.stdin.is_none() && !paths.iter().all(|path| path.exists()) {
            let absent = targets.iter().position(|(path, _, _)| {
                fs::metadata(path).is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
            });
            if let Some(index) = absent {
                let path = targets[index].0.to_string_lossy();
                let path = crate::config::path_match::expand_path(&path, &cwd);
                stopped = Some(format!("No such file or directory: {path}"));
                targets.truncate(index);
            }
        }
    }
    let options = &options;
    let active = CopSelection::new(registry, config, &options.only, &options.except);

    let config_of = targets
        .iter()
        .map(|(path, _, _)| folders.slot_of_file(path))
        .collect::<Result<Vec<_>>>()?;
    let (mut folder_files, mut folder_configs, mut folder_registries) =
        (Vec::new(), Vec::new(), Vec::new());
    for (file, mut folder, own) in folders.into_configs() {
        folder.pending_cops = options.pending_cops.or(folder.pending_cops);
        folder.editor_mode = config.editor_mode;
        folder.safe_cops = config.safe_cops;
        folder_files.push(file);
        folder_configs.push(folder);
        folder_registries.push(own);
    }
    let selections: Vec<CopSelection<'_>> = folder_configs
        .iter()
        .zip(&folder_registries)
        .map(|(folder, own)| {
            let registry = own.as_ref().unwrap_or(registry);
            CopSelection::new(registry, folder, &options.only, &options.except)
        })
        .collect();
    let mut config_warnings: Vec<String> = Vec::new();
    for warning in folder_configs.iter().flat_map(|folder| &folder.warnings) {
        if !config.warnings.contains(warning) && !config_warnings.contains(warning) {
            config_warnings.push(warning.clone());
        }
    }

    // RuboCop's parser fails on a Ruby file of a config whose target it does
    // not parse, which ends the run; `-L` parses none.
    for ((path, _, _), slot) in targets.iter().zip(&config_of) {
        if let Some(message) = &slot
            .map_or(config, |slot| &folder_configs[slot])
            .parser_error
            && !options.list_targets
            && !crate::discovery::is_filename_only(path)
        {
            // RuboCop has warned of its configs by then.
            for warning in &config_warnings {
                eprintln!("{warning}");
            }
            bail!("{message}");
        }
    }
    // As in RuboCop, a file found under two paths, by a link to it or to its
    // folder, is linted and corrected by each in turn, from what the one before
    // it left. In fix mode one worker does so.
    let groups = |indices: &[usize]| {
        let mut groups: Vec<Vec<usize>> = Vec::new();
        let mut identities = HashMap::new();
        for &index in indices {
            let group = if options.fix {
                let path = &targets[index].0;
                let identity = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
                *identities.entry(identity).or_insert(groups.len())
            } else {
                groups.len()
            };
            if group == groups.len() {
                groups.push(Vec::new());
            }
            groups[group].push(index);
        }
        groups
    };
    let mut corrections_applied = 0;
    let mut inspected = Vec::new();
    let mut results = Vec::with_capacity(targets.len());
    let mut errors = Vec::new();
    let mut internal_errors = Vec::new();
    // RuboCop's formatters show `smart_path` of each file's expanded path.
    // A `--stdin` name of the current directory itself, which RuboCop would
    // walk as a folder, keeps its display path rather than none.
    let shown: Vec<PathBuf> = targets
        .iter()
        .map(|(read_path, display_path, _)| {
            let absolute =
                crate::config::path_match::expand_path(&read_path.to_string_lossy(), &cwd);
            let shown = crate::config::rubocop::smart_path(Path::new(&absolute), &cwd);
            if shown.is_empty() {
                display_path.clone()
            } else {
                PathBuf::from(shown)
            }
        })
        .collect();
    // `-L`: the files, as RuboCop lists them (`PathUtil.relative_path`).
    if options.list_targets {
        let base = cwd.to_string_lossy();
        return Ok(RunReport {
            inspected: (targets.iter())
                .map(|(read_path, _, _)| {
                    let absolute =
                        crate::config::path_match::expand_path(&read_path.to_string_lossy(), &cwd);
                    PathBuf::from(crate::config::rubocop::relative_path(&absolute, &base))
                })
                .collect(),
            stdin_source,
            ..RunReport::default()
        });
    }
    // The target's report with the index of its config: 0 for the run's,
    // then the folders'.
    let lint = |index: usize| {
        let (read_path, display_path, bytes) = &targets[index];
        let (active, config) = match config_of[index] {
            Some(slot) => (&selections[slot], &folder_configs[slot]),
            None => (&active, config),
        };
        let report = lint_one_with_fix(
            read_path,
            display_path,
            &shown[index],
            bytes.as_deref(),
            active,
            config,
            passes,
        );
        (config_of[index].map_or(0, |slot| slot + 1), report)
    };
    // RuboCop's `considered_failure?` and `offense_displayed?`: a file keeps
    // the offenses shown, and fails the run with one that fails it.
    let fails = |correctable: bool, severity: Severity, corrected: bool| {
        options.fail_on_correctable && correctable || !corrected && severity >= config.fail_level
    };
    let displayed = |cop: &str, correctable: bool, severity: Severity, corrected: bool| {
        if options.hide_syntax_errors && cop == crate::cops::lint::syntax::NAME {
            return false;
        }
        match options.display {
            Display::All => true,
            Display::FailLevel => fails(correctable, severity, corrected),
            Display::SafeCorrectable => {
                correctable && registry.cop(cop).is_some_and(|cop| cop.safe_fixes())
            }
            Display::Correctable => correctable,
        }
    };
    let settle = |report: &mut FileReport| {
        let result = &mut report.result;
        // RuboCop's whole-file cops do not correct.
        result
            .offenses
            .retain(|o| displayed(o.cop, o.correctable(), o.severity, false));
        result
            .global_offenses
            .retain(|o| displayed(o.cop, false, o.severity, false));
        result
            .corrected
            .retain(|(o, _)| displayed(o.cop, true, o.severity, true));
        (result.offenses.iter()).any(|o| fails(o.correctable(), o.severity, false))
            || (result.global_offenses.iter()).any(|o| fails(false, o.severity, false))
            || (result.corrected.iter()).any(|(o, _)| fails(true, o.severity, true))
    };
    // Whether directives of a file may name a cop so that the run ends there.
    let may_end_run = |index: usize| {
        let (path, _, bytes) = &targets[index];
        let index = config_of[index]
            .map_or(config, |slot| &folder_configs[slot])
            .extension_cops
            .cop_index();
        match bytes {
            Some(bytes) => index.may_be_ambiguous(bytes),
            None => fs::read(path).is_ok_and(|bytes| index.may_be_ambiguous(&bytes)),
        }
    };
    let mut failed = false;
    // `-F`: one file after another, until one fails the run.
    let mut reports: Vec<(usize, FileReport)> = if options.fail_fast {
        let mut reports = Vec::new();
        for index in 0..targets.len() {
            let (config, mut report) = lint(index);
            let stop = settle(&mut report) || !report.errors.is_empty() || report.fatal.is_some();
            failed |= stop || report.cops_failed;
            reports.push((config, report));
            if stop {
                break;
            }
        }
        reports
    } else {
        // The files after one that ends the run are not corrected.
        let may_end: Vec<bool> = (0..targets.len())
            .into_par_iter()
            .map(|index| options.fix && may_end_run(index))
            .collect();
        let mut reports: Vec<(usize, (usize, FileReport))> = Vec::new();
        let indices: Vec<usize> = (0..targets.len()).collect();
        for indices in indices.split_inclusive(|&index| may_end[index]) {
            let first = reports.len();
            // One group at a time: a thread's share cannot be split once it
            // has started, and slow files often sit next to each other.
            let groups = groups(indices);
            reports.par_extend(
                (groups.par_iter().with_max_len(1))
                    .flat_map_iter(|group| group.iter().map(|&index| (index, lint(index)))),
            );
            reports[first..].sort_unstable_by_key(|&(index, _)| index);
            if (reports.last()).is_some_and(|(_, (_, file))| file.fatal.is_some()) {
                break;
            }
        }
        let mut reports: Vec<_> = reports.into_iter().map(|(_, report)| report).collect();
        for (_, report) in &mut reports {
            failed |= settle(report) | report.cops_failed;
        }
        reports
    };
    // `-F` stops before a file that is not there at one that fails the run.
    if options.fail_fast && failed {
        stopped = None;
    }
    if let Some(end) = reports.iter().position(|(_, file)| file.fatal.is_some()) {
        stopped = reports.swap_remove(end).1.fatal;
        reports.truncate(end);
    }
    let mut inspected_cops = Vec::new();
    reports.into_iter().for_each(|(config, mut file)| {
        corrections_applied += file.corrections_applied;
        if let Some(source) = file.corrected_source.take() {
            stdin_source = Some(source);
        }
        inspected.push(file.result.shown.clone());
        inspected_cops.push(config);
        for warning in file.warnings.drain(..) {
            if !config_warnings.contains(&warning) {
                config_warnings.push(warning);
            }
        }
        if file.result.offenses.is_empty()
            && file.result.global_offenses.is_empty()
            && file.result.corrected.is_empty()
            && file.errors.is_empty()
            && file.internal_errors.is_empty()
        {
            return; // keep quiet on clean files
        }
        errors.append(&mut file.errors);
        internal_errors.append(&mut file.internal_errors);
        file.result.offenses.dedup_by(|later, kept| {
            (later.line, later.col, later.cop, &later.message)
                == (kept.line, kept.col, kept.cop, &kept.message)
        });
        file.result
            .global_offenses
            .dedup_by(|later, kept| (later.cop, &later.message) == (kept.cop, &kept.message));
        results.push(file.result);
    });

    // The files stay in the order of the run's targets, as in RuboCop.
    errors.sort_by(|a, b| a.path.cmp(&b.path));
    internal_errors.sort_by(|a, b| a.path.cmp(&b.path));

    Ok(RunReport {
        fix: options.fix,
        fix_unsafe: options.fix_unsafe,
        corrections_applied,
        files_inspected: inspected.len(),
        target_count,
        stopped,
        failed,
        inspected_cops,
        cops: if options.list_cops {
            std::iter::once((config, registry))
                .chain(
                    folder_configs.iter().zip(
                        (folder_registries.iter()).map(|own| own.as_ref().unwrap_or(registry)),
                    ),
                )
                .map(|(config, registry)| {
                    enabled_cops(registry, config, &options.only, &options.except)
                })
                .collect()
        } else {
            Vec::new()
        },
        results,
        errors,
        internal_errors,
        config_warnings,
        inspected,
        stdin_source,
        // RuboCop's defaults, for a folder without a config, have no file.
        folder_configs: folder_files
            .into_iter()
            .filter(|file| !file.as_os_str().is_empty())
            .collect(),
        fail_level: Some(config.fail_level),
    })
}

/// Lint one file. Public for cop test seams.
///
/// `read_path` is where the bytes come from; `display_path` is the
/// config-relative path that path policies match, which the report shows
/// too. Offense filtering (inline directives, per-cop excludes) happens
/// here, so cops can stay simple and report everything they see.
///
/// Never panics: a panicking cop is reported as an internal error and sits
/// out the rest of the file (see [`crate::cops::run_cops`]); a panic anywhere else in
/// linting the file drops the file's offenses for one internal error.
pub fn lint_one(
    read_path: &Path,
    display_path: &Path,
    bytes: Option<&[u8]>,
    active: &[&dyn crate::cops::Cop],
    config: &ResolvedConfig,
) -> FileReport {
    lint_one_with_fix(
        read_path,
        display_path,
        display_path,
        bytes,
        &CopSelection::explicit(active, config),
        config,
        None,
    )
}

/// CLI selection is fixed for the run; disabled candidates are mobilized only
/// by source opt-ins, never across an --only/--except or path boundary.
struct CopSelection<'a> {
    enabled: Vec<&'a dyn crate::cops::Cop>,
    // The other cops of the selection: those that the config turns off and,
    // as in RuboCop, those that need another Ruby.
    disabled: Vec<&'a dyn crate::cops::Cop>,
    // Per cop of `enabled` and `disabled`.
    enabled_facts: Vec<SelectedFact>,
    disabled_facts: Vec<SelectedFact>,
    directives: std::sync::Arc<crate::directives::DirectiveConfig>,
    // Full registered universe, not just the CLI-selected or Ruby-active set.
    universe: Vec<&'a dyn crate::cops::Cop>,
    universe_facts: Vec<UniverseFact>,
    // The config's extensions' cops, which never run: their facts for the
    // directive cops, and those the config turns off, which a source
    // `disable` finds already disabled.
    extension: Vec<crate::cops::InvestigatedCop>,
    extension_disabled: Vec<&'static str>,
    // Whether RuboCop looks for redundant disables, or would without `--only`.
    judges_disables: bool,
    // Whether Lint/Syntax runs: not with `--except Lint`.
    checks_syntax: bool,
}

struct SelectedFact {
    /// Whether a path can bar the cop (`path_gated`). Files skip the path
    /// checks of every other cop.
    gated: bool,
    /// The slot of its name, as in [`UniverseFact`].
    slot: usize,
}

struct UniverseFact {
    name: &'static str,
    slot: usize,
    configured_enabled: bool,
    pending_held_back: bool,
}

/// Whether some path makes `cop` ineligible: it has a pinned path policy or
/// the config excludes or includes paths for it.
fn path_gated(cop: &dyn crate::cops::Cop, config: &ResolvedConfig) -> bool {
    cop.path_policy().is_some()
        || config
            .cop_settings
            .get(cop.name())
            .is_some_and(|settings| !settings.excludes.is_empty() || settings.includes.is_some())
}

impl<'a> CopSelection<'a> {
    fn explicit(active: &[&'a dyn crate::cops::Cop], config: &ResolvedConfig) -> Self {
        static REGISTRY: std::sync::LazyLock<Registry> = std::sync::LazyLock::new(Registry::new);
        let mut universe: Vec<&dyn crate::cops::Cop> =
            REGISTRY.cops().iter().map(|c| c.as_ref()).collect();
        let mut known: HashSet<&'static str> = universe.iter().map(|c| c.name()).collect();
        for &cop in active {
            if known.insert(cop.name()) {
                universe.push(cop);
            }
        }
        let only: Vec<_> = active.iter().map(|cop| cop.name().to_owned()).collect();
        let directives = Self::directive_config(&REGISTRY, config, &only, |_| true);
        Self::assemble(active.to_vec(), Vec::new(), directives, universe, config)
    }
    fn assemble(
        enabled: Vec<&'a dyn crate::cops::Cop>,
        disabled: Vec<&'a dyn crate::cops::Cop>,
        directives: crate::directives::DirectiveConfig,
        universe: Vec<&'a dyn crate::cops::Cop>,
        config: &ResolvedConfig,
    ) -> Self {
        let mut name_slots = HashMap::with_capacity(universe.len());
        let universe_facts = universe
            .iter()
            .enumerate()
            .map(|(index, cop)| {
                let name = cop.name();
                UniverseFact {
                    name,
                    slot: *name_slots.entry(name).or_insert(index),
                    configured_enabled: crate::cops::configured_enabled(*cop, config),
                    // A disabled department makes the cop's `Enabled` false
                    // in RuboCop, no longer `pending`.
                    pending_held_back: crate::cops::pending_held_back(name, config)
                        && config
                            .cop_settings
                            .get(name.split('/').next().unwrap_or(name))
                            .and_then(|settings| settings.enabled)
                            != Some(false),
                }
            })
            .collect();
        let facts = |cops: &[&dyn crate::cops::Cop]| {
            cops.iter()
                .map(|cop| SelectedFact {
                    gated: path_gated(*cop, config),
                    slot: name_slots[cop.name()],
                })
                .collect()
        };
        Self {
            enabled_facts: facts(&enabled),
            disabled_facts: facts(&disabled),
            enabled,
            disabled,
            directives: directives.into(),
            universe,
            universe_facts,
            extension: Vec::new(),
            extension_disabled: Vec::new(),
            judges_disables: true,
            checks_syntax: true,
        }
    }
    /// RuboCop's HashLookupMethod leaves `ENV` to Style/FetchEnvVar when
    /// `registry.enabled?` says it runs, which counts the cop named in the
    /// run's `--only`, for the cops a source `enable` switches on too.
    fn with_named_fetch_env_var(
        cops: Vec<&'a dyn crate::cops::Cop>,
        config: &'a ResolvedConfig,
        only: &[String],
    ) -> Vec<&'a dyn crate::cops::Cop> {
        let Some(named) = config
            .hash_lookup_with_fetch_env_var
            .as_deref()
            .filter(|_| only.iter().any(|entry| entry == "Style/FetchEnvVar"))
        else {
            return cops;
        };
        cops.into_iter()
            .map(|cop| {
                if cop.name() == "Style/HashLookupMethod" {
                    named
                } else {
                    cop
                }
            })
            .collect()
    }

    /// The cops that are off, and those of them that the run has selected.
    fn directive_config(
        registry: &Registry,
        config: &ResolvedConfig,
        only: &[String],
        selected: impl Fn(&str) -> bool,
    ) -> crate::directives::DirectiveConfig {
        let own = (registry.cops().iter()).map(|cop| {
            (
                cop.name(),
                crate::cops::configured_enabled(cop.as_ref(), config),
            )
        });
        let extension = (config.extension_cops.cops.iter()).map(|cop| {
            (
                cop.name,
                cop.enabled && !config.held_back_as_unsafe(cop.name),
            )
        });
        let off: Vec<_> = own
            .chain(extension)
            .filter(|(name, enabled)| !enabled && !only.iter().any(|entry| entry == name))
            .map(|(name, _)| name)
            .collect();
        let disabled: Vec<_> = (off.iter().copied())
            .filter(|name| selected(name))
            .collect();
        crate::directives::DirectiveConfig {
            disabled: crate::directives::names::CopIndex::new(&disabled).into_names(),
            off: off.into_iter().collect(),
            ban_enforced: (config.cop_settings.get(crate::directives::comments::BAN))
                .is_some_and(|settings| settings.enabled == Some(true)),
        }
    }
    fn new(
        registry: &'a Registry,
        config: &'a ResolvedConfig,
        only: &[String],
        except: &[String],
    ) -> Self {
        let selected = |cop: &str| {
            (only.is_empty() || only.iter().any(|name| selects(name, cop)))
                && !except.iter().any(|name| selects(name, cop))
        };
        // RuboCop's `check_for_redundant_disables?` is false with `--only`.
        let judges = |cop: &&dyn crate::cops::Cop| {
            only.is_empty() || cop.name() != "Lint/RedundantCopDisableDirective"
        };
        let mut enabled = select_active(registry, config, only, except);
        enabled.retain(judges);
        // The cops that a source `enable` can still switch on (RuboCop's
        // `cop_opted_in?` among the cops it mobilizes).
        let running: HashSet<_> = enabled.iter().map(|cop| cop.name()).collect();
        let disabled = (registry.cops().iter())
            .filter(|cop| selected(cop.name()) && !running.contains(cop.name()))
            .map(|cop| (config.configured.get(cop.name())).unwrap_or(cop).as_ref())
            .filter(judges)
            .collect();
        let directives = Self::directive_config(registry, config, only, selected);
        let enabled = Self::with_named_fetch_env_var(enabled, config, only);
        let disabled = Self::with_named_fetch_env_var(disabled, config, only);
        let mut selection = Self::assemble(
            enabled,
            disabled,
            directives,
            registry.cops().iter().map(|c| c.as_ref()).collect(),
            config,
        );
        selection.checks_syntax = !except.iter().any(|name| name == "Lint");
        selection.judges_disables = selection.checks_syntax
            && !(except.iter()).any(|name| name == "Lint/RedundantCopDisableDirective");
        for cop in &config.extension_cops.cops {
            let selected = selected(cop.name);
            selection.extension.push(crate::cops::InvestigatedCop {
                name: cop.name,
                configured_enabled: cop.enabled,
                pending_held_back: cop.pending_held_back,
                investigated: selected && cop.enabled,
                completed: false,
                extension: true,
            });
            if selected && !cop.enabled {
                selection.extension_disabled.push(cop.name);
            }
        }
        selection
    }
}

/// An offense that a pass corrected, with its line.
type Corrected = (Offense, String);

#[derive(Clone, Copy, PartialEq)]
enum CorrectionMode<'a> {
    None,
    /// Generate corrections without applying them.
    Collect,
    /// Generate the corrections of a pass, after ones that corrected these
    /// offenses.
    CollectAfter(&'a [Corrected], Passes),
    Apply(Passes),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Passes {
    max: usize,
    explicit: bool,
    /// `-A`: apply unsafe corrections too.
    unsafe_fixes: bool,
}

/// Byte ownership and disk/load-path provenance are independent: alias groups
/// and post-fix validation lint an in-memory snapshot of a disk input.
#[derive(Clone, Copy)]
enum SourceInput<'a> {
    Disk,
    DiskSnapshot(&'a [u8], Option<SuppliedInputMetadata>),
    Memory(&'a [u8]),
}
impl<'a> From<Option<&'a [u8]>> for SourceInput<'a> {
    fn from(bytes: Option<&'a [u8]>) -> Self {
        bytes.map_or(Self::Disk, Self::Memory)
    }
}

fn lint_one_with_fix(
    read_path: &Path,
    display_path: &Path,
    shown: &Path,
    bytes: Option<&[u8]>,
    active: &CopSelection<'_>,
    config: &ResolvedConfig,
    passes: Option<Passes>,
) -> FileReport {
    lint_one_in_mode(
        read_path,
        display_path,
        shown,
        bytes.into(),
        active,
        config,
        passes.map_or(CorrectionMode::Collect, CorrectionMode::Apply),
    )
}

/// `shown` is the path the output shows, which messages that name the
/// file use.
fn lint_one_in_mode(
    read_path: &Path,
    display_path: &Path,
    shown: &Path,
    input: SourceInput<'_>,
    active: &CopSelection<'_>,
    config: &ResolvedConfig,
    mode: CorrectionMode<'_>,
) -> FileReport {
    let _quiet = QuietPanics::enter();
    guard_file(display_path, shown, || {
        lint_file(read_path, display_path, shown, input, active, config, mode)
    })
}

/// Run `lint` for the file at `display_path`, turning a panic that escapes
/// it (one outside any cop: parsing, directives, filtering) into an internal
/// error for the file.
fn guard_file(display_path: &Path, shown: &Path, lint: impl FnOnce() -> FileReport) -> FileReport {
    // Cops recurse once per AST level, up to `MAX_AST_DEPTH`.
    catch(|| stacker::grow(crate::cops::depth::STACK_SIZE, lint)).unwrap_or_else(|panic| {
        let mut report = FileReport::empty(display_path);
        report.result.shown = shown.to_path_buf();
        report.internal_errors.push(InternalError {
            path: shown.to_path_buf(),
            cop: None,
            position: None,
            panic,
        });
        report
    })
}

/// [`lint_one`]'s work, outside its panic guard.
fn lint_file(
    read_path: &Path,
    display_path: &Path,
    shown: &Path,
    input: SourceInput<'_>,
    active: &CopSelection<'_>,
    config: &ResolvedConfig,
    mode: CorrectionMode<'_>,
) -> FileReport {
    let mut report = FileReport::empty(display_path);
    report.result.shown = shown.to_path_buf();
    // The same config-relative path drives pinned policies, user exclusions,
    // explicit files and stdin. Never canonicalize symlinks for eligibility.
    let relative = display_path
        .strip_prefix(&config.root)
        .unwrap_or(display_path);
    let cwd = config.cwd().unwrap_or_default();
    let file = crate::config::patterns::FilePath::new(read_path, relative, &config.root, &cwd);
    let eligible = |cop: &&dyn crate::cops::Cop| {
        let settings = config.cop_settings.get(cop.name());
        let policy = cop.path_policy();
        // A `.rubocop.yml`'s `Exclude` replaces the paths the cop is fixed
        // to skip; a `rustocop.toml`'s adds to them.
        let pinned_excluded = !settings.is_some_and(|s| s.excludes_replace_pinned)
            && policy.is_some_and(|policy| policy.excludes(relative));
        // A config's `include` replaces the pinned policy's include list.
        let included = match settings.and_then(|s| s.includes.as_ref()) {
            Some(includes) => includes.cop_includes(&file, &cwd),
            None => policy.is_none_or(|policy| policy.includes(relative)),
        };
        included
            && !pinned_excluded
            && !settings.is_some_and(|s| s.excludes.cop_excludes(&file, &cwd))
    };
    // The same answer without the lookups for the many cops that no path can
    // bar.
    let allowed =
        |(cop, fact): &(&&dyn crate::cops::Cop, &SelectedFact)| !fact.gated || eligible(cop);
    let enabled = || active.enabled.iter().zip(&active.enabled_facts);
    let from_disk = !matches!(input, SourceInput::Memory(_));
    let (bytes, metadata) = match input {
        SourceInput::Memory(bytes) => (bytes.to_vec(), None),
        SourceInput::DiskSnapshot(bytes, metadata) => (bytes.to_vec(), metadata),
        SourceInput::Disk => match read_disk_input(read_path) {
            Ok(snapshot) => snapshot,
            Err(err) => {
                report.errors.push(LintError {
                    path: shown.to_path_buf(),
                    position: None,
                    message: format!("could not read file: {err}"),
                });
                return report;
            }
        },
    };
    if crate::discovery::is_filename_only(display_path) {
        // Locks are opaque: no encoding validation, Prism, comments, directives,
        // ordinary source/AST hooks or correction pass may inspect their bytes.
        for (&cop, _) in enabled().filter(allowed) {
            if let Err(panic) =
                catch(|| cop.check_filename(relative, &mut report.result.global_offenses))
            {
                report.internal_errors.push(InternalError {
                    path: shown.to_path_buf(),
                    cop: Some(cop.name()),
                    position: None,
                    panic,
                });
            }
        }
        apply_severities(
            config,
            &mut report.result.global_offenses,
            &mut report.warnings,
        );
        sort_global_offenses(&mut report.result.global_offenses);
        return report;
    }
    // `Config#file_to_exclude?` and `Config#allowed_camel_case_file?`, which
    // Naming/FileName reads only of a name that is not in snake case.
    let basename = display_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let (excluded, camel_case) = if basename
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.'))
    {
        (false, false)
    } else {
        let include = config.include.as_ref();
        (
            config.global_excludes.excludes_file(&file, &cwd),
            (include.unwrap_or(&crate::discovery::DEFAULT_INCLUDE)).includes_file_by(
                &file,
                &cwd,
                crate::config::patterns::uppercase,
            ),
        )
    };
    let file = SourceFile::new(display_path.to_path_buf(), bytes)
        .with_ruby_version(config.ruby_version)
        .with_config_paths(excluded, camel_case)
        .with_all_cops(
            config.active_support_extensions,
            config.string_literals_frozen_by_default,
        )
        .with_source_path(read_path)
        .with_shown_path(shown)
        .with_supplied_input_metadata(metadata);
    file.record_extension_cops(config.extension_cops.clone());
    let mut result = crate::parser::parse_with_tokens(&file.bytes, file.ruby_version());
    // Retain actual errors AND warnings, with encoding, even on rejected
    // input. Lint/Syntax and later warning consumers share this main parse.
    file.record_diagnostics(&result);
    (report.result.offenses, report.result.global_offenses) =
        crate::cops::lint::syntax::offenses(&file, config.editor_mode);
    let ambiguous = |directives: &crate::directives::Directives| {
        directives.ambiguous(
            &std::path::absolute(read_path)
                .unwrap_or_default()
                .to_string_lossy(),
        )
    };
    if report.rejected() {
        // RuboCop reads the directives of such a file too.
        if result.depth_error().is_none() && file.cop_index().may_be_ambiguous(&file.bytes) {
            file.record_comments(&result);
            file.record_directive_config(active.directives.clone());
            let directives = file.directives(&result);
            let ends_run = active.judges_disables || directives.opt_in_fails();
            if let Some(error) = ambiguous(directives)
                && (ends_run || active.checks_syntax)
            {
                report.fail(error, ends_run);
            }
        }
        // Parsed bounds teardown of recovered trees, even on early return.
        return report;
    }

    if let Some(error) = result.depth_error() {
        report.errors.push(LintError {
            path: shown.to_path_buf(),
            position: Some(file.line_col(error.offset)),
            message: error.to_string(),
        });
        return report;
    }

    file.record_comments(&result);
    file.record_continuations(&result.continuations);
    file.record_raw_tokens(result.tokens.take().unwrap_or_default());
    file.record_data_start(&result);
    file.record_directive_config(active.directives.clone());
    let directives = file.directives(&result);
    let ambiguous = ambiguous(directives);
    // `check_for_redundant_disables?` reads the directives of every file.
    if let Some(error) = &ambiguous
        && (active.judges_disables || directives.opt_in_fails())
    {
        report.fail(error.clone(), true);
        return report;
    }
    let (running, running_slots): (Vec<_>, Vec<_>) = enabled()
        .chain(
            active
                .disabled
                .iter()
                .zip(&active.disabled_facts)
                .filter(|(c, _)| directives.opts_in(c.name())),
        )
        .filter(allowed)
        .map(|(&cop, fact)| (cop, fact.slot))
        .unzip();

    let mut globals = Vec::new();
    let mut live = Vec::with_capacity(running.len());
    for &cop in &running {
        match catch(|| {
            cop.check_filename(relative, &mut globals);
            cop.check_global(&result, &file, &mut globals);
        }) {
            Ok(()) => live.push(cop),
            Err(panic) => report.internal_errors.push(InternalError {
                path: shown.to_path_buf(),
                cop: Some(cop.name()),
                position: None,
                panic,
            }),
        }
    }
    let mut offenses = Vec::new();
    let panics = run_cops_with_corrections(
        &live,
        &result,
        &file,
        &mut offenses,
        mode != CorrectionMode::None,
    );
    report
        .internal_errors
        .extend(panics.into_iter().map(|panic| InternalError {
            path: shown.to_path_buf(),
            cop: Some(panic.cop),
            position: panic.position,
            panic: panic.panic,
        }));

    let syntax_failed = crate::cops::lint::cop_directive_syntax::failed(&file);
    // Each cop fails that reads the directives, as for its first offense.
    if let Some(error) = ambiguous
        && (syntax_failed
            || !offenses.is_empty()
            || !globals.is_empty()
            || running.iter().any(|cop| match cop.name() {
                "Lint/MissingCopEnableDirective" => true,
                "Style/DirectiveScope" => {
                    (file.directive_records().iter()).any(|d| d.standalone && d.disabled())
                }
                _ => false,
            }))
    {
        report.fail(error, false);
        return report;
    }
    if syntax_failed {
        report.cops_failed = true;
        report.warnings.push(format!(
            "An error occurred while Lint/CopDirectiveSyntax cop was inspecting {}: \
             a directive has an ambiguous cop name.",
            shown.display()
        ));
    }

    if running.iter().any(|cop| cop.wants_post_investigation()) {
        let mut investigated_slots = vec![false; active.universe.len()];
        for slot in running_slots {
            investigated_slots[slot] = true;
        }
        let cops: Vec<_> = active
            .universe_facts
            .iter()
            .map(|fact| {
                let investigated = investigated_slots[fact.slot];
                crate::cops::InvestigatedCop {
                    name: fact.name,
                    configured_enabled: fact.configured_enabled,
                    pending_held_back: fact.pending_held_back,
                    investigated,
                    completed: investigated
                        && !report
                            .internal_errors
                            .iter()
                            .any(|e| e.cop == Some(fact.name)),
                    extension: false,
                }
            })
            // A source `enable` mobilizes a config-off one, as it does a
            // cop of rustocop's, but rustocop has no findings of it.
            .chain(
                active
                    .extension
                    .iter()
                    .map(|&cop| crate::cops::InvestigatedCop {
                        investigated: cop.investigated
                            || (active.extension_disabled.contains(&cop.name)
                                && directives.opts_in(cop.name)),
                        ..cop
                    }),
            )
            .collect();
        let cx = crate::cops::PostInvestigation {
            raw_offenses: &offenses,
            raw_global_offenses: &globals,
            corrected: match mode {
                CorrectionMode::CollectAfter(corrected, _) => corrected,
                _ => &[],
            },
            directives,
            cops: &cops,
            corrections_requested: mode != CorrectionMode::None,
            applied: !matches!(mode, CorrectionMode::None | CorrectionMode::Collect)
                && config.autocorrects("Lint/RedundantCopDisableDirective"),
        };
        let mut post = Vec::new();
        let panics = crate::cops::run_post_investigation(&running, &file, &cx, &mut post);
        report
            .internal_errors
            .extend(panics.into_iter().map(|panic| InternalError {
                path: shown.to_path_buf(),
                cop: Some(panic.cop),
                position: panic.position,
                panic: panic.panic,
            }));
        offenses.extend(post);
    }
    // RuboCop's `add_offense` finds the severity, warning of an invalid one,
    // before it checks the directives.
    for cop in globals
        .iter()
        .map(|o| o.cop)
        .chain(offenses.iter().map(|o| o.cop))
    {
        warn_of_severity(config, cop, &mut report.warnings);
    }
    // RuboCop's NO_LOCATION findings consult directive line1, but that is a
    // suppression anchor only: neither output nor the model claims a location.
    globals.retain(|offense| directives.is_enabled(offense.cop, 1));
    apply_severities(config, &mut globals, &mut report.warnings);
    sort_global_offenses(&mut globals);
    report.result.global_offenses = globals;
    report.disabled = offenses
        .extract_if(.., |offense| {
            !directives.is_enabled_for_lines(offense.cop, offense.line, offense.end_line)
        })
        .filter(|offense| offense.corrects_apart() && config.autocorrects(offense.cop))
        .collect();
    // A config's `Severity` for a cop or its department.
    for offense in &mut offenses {
        offense.severity = config.severity(offense.cop).unwrap_or(offense.severity);
    }
    // `AutoCorrect: false`: RuboCop's offense keeps no correction.
    for offense in &mut offenses {
        if offense.correction.is_some() && !config.autocorrects(offense.cop) {
            offense.correction = None;
        }
    }
    report.separate_edits = crate::corrections::SeparateEdits::take(&file);
    if let CorrectionMode::Apply(passes) | CorrectionMode::CollectAfter(_, passes) = mode {
        let corrects = |cop: &str| {
            (active.enabled.iter().chain(&active.disabled))
                .any(|c| c.name() == cop && config.corrects(*c, passes.unsafe_fixes))
        };
        let edits = &report.separate_edits;
        let clashing = crate::corrections::clashing(&file.bytes, &offenses, edits, corrects);
        // RuboCop's cop fails there, before it adds the offense.
        for index in clashing.into_iter().rev() {
            let offense = offenses.remove(index);
            if offense.left_when_nested() {
                continue;
            }
            let Offense { cop, line, .. } = offense;
            report.cops_failed = true;
            report.warnings.push(format!(
                "An error occurred while {cop} cop was inspecting {}:{line}: \
                 its correction clashes with another one of the cop.",
                shown.display()
            ));
        }
    }
    // As in RuboCop, an enabled offense's correction applies in full, even
    // where it reaches lines on which its cop is disabled.
    report.result.offenses = offenses;
    // The corrections are made in the order in which the cops reported them.
    if let CorrectionMode::CollectAfter(..) = mode {
        return report;
    }
    if let CorrectionMode::Apply(passes) = mode {
        report = correct_file(
            read_path,
            if from_disk {
                SourceInput::DiskSnapshot(&file.bytes, metadata)
            } else {
                SourceInput::Memory(&file.bytes)
            },
            report,
            active,
            config,
            passes,
        );
    }
    sort_offenses(&mut report.result.offenses);
    report
}

fn sort_offenses(offenses: &mut [Offense]) {
    offenses.sort_by(|a, b| {
        (a.line, a.col, a.cop, a.message.as_str()).cmp(&(b.line, b.col, b.cop, b.message.as_str()))
    });
}

/// A config's `Severity` for the cops of whole-file offenses.
fn apply_severities(
    config: &ResolvedConfig,
    offenses: &mut [GlobalOffense],
    warnings: &mut Vec<String>,
) {
    for offense in offenses {
        offense.severity = config.severity(offense.cop).unwrap_or(offense.severity);
        warn_of_severity(config, offense.cop, warnings);
    }
}

/// RuboCop warns of an invalid `Severity` as the cop reports.
fn warn_of_severity(config: &ResolvedConfig, cop: &str, warnings: &mut Vec<String>) {
    if let Some(warning) = config.severity_warning(cop)
        && !warnings.iter().any(|w| w == warning)
    {
        warnings.push(warning.to_owned());
    }
}

fn sort_global_offenses(offenses: &mut [GlobalOffense]) {
    offenses.sort_by(|a, b| (a.cop, a.message.as_str()).cmp(&(b.cop, b.message.as_str())));
}

/// Correct the file of `report` in passes in memory until one changes nothing,
/// write it once, and report what is left. An input that is not from disk is
/// not written: its report has the corrected source. When a pass fails
/// validation, the edits of the cops that broke it wait for the next pass, and
/// it is an error when they still break the file with no other edits left. When they nest the file too
/// deeply, that pass is the last: RuboCop's stack overflows on such a file, which
/// can grow with every pass. Passes also stop with an error when one restores an
/// earlier version of the file or the built-in limit is reached; an explicit
/// `--fix-passes` limit stops without an error.
fn correct_file(
    read_path: &Path,
    input: SourceInput<'_>,
    mut report: FileReport,
    active: &CopSelection<'_>,
    config: &ResolvedConfig,
    passes: Passes,
) -> FileReport {
    // A known opaque loading alias or disk destination vetoes source writes.
    // Input eligibility still follows supplied names, not canonical targets;
    // resolving the destination here is solely a conservative no-write guard.
    if crate::discovery::is_filename_only(read_path)
        || fs::canonicalize(read_path).is_ok_and(|path| crate::discovery::is_filename_only(&path))
        || crate::discovery::is_filename_only(&report.result.path)
        || report.rejected()
    {
        return report;
    }
    let from_disk = matches!(input, SourceInput::DiskSnapshot(..));
    let (original, mut metadata) = match input {
        SourceInput::Disk => unreachable!("corrections start from the bytes linted"),
        SourceInput::DiskSnapshot(bytes, metadata) => (bytes, metadata),
        SourceInput::Memory(bytes) => (bytes, None),
    };
    // The corrections are made in RuboCop's buffer, which has LF line endings.
    let buffer = lf_line_endings(original.to_vec());
    let correctable = |report: &FileReport| {
        let mut offenses = report.result.offenses.iter().chain(&report.disabled);
        offenses.any(|offense| offense.correction.is_some())
    };
    let shown = report.result.shown.clone();
    let path = report.result.path.clone();
    let lint = |bytes: &[u8], metadata, fixed: &[Corrected]| {
        let input = if from_disk {
            SourceInput::DiskSnapshot(bytes, metadata)
        } else {
            SourceInput::Memory(bytes)
        };
        let mode = CorrectionMode::CollectAfter(fixed, passes);
        lint_one_in_mode(read_path, &path, &shown, input, active, config, mode)
    };
    let normalized = (buffer.len() != original.len() && correctable(&report))
        .then(|| lint(&buffer, metadata, &[]));
    let max_passes = passes.max;
    let mut seen = HashSet::from([content_key(&buffer)]);
    let mut accepted: Option<(Vec<u8>, FileReport)> = None;
    let mut total = 0;
    let mut done = 0;
    let mut stopped = None;
    let mut redundant_removed = false;
    // Cops whose edits made this pass fail validation, often because of the
    // edits of another cop: their corrections wait for the next pass.
    let mut withheld: Vec<&'static str> = Vec::new();
    let mut withheld_panics = Vec::new();
    let mut chmod: Option<LintError> = None;
    // The config warnings of every pass, as RuboCop warns in each.
    let mut warnings: Vec<String> = Vec::new();
    let mut cops_failed = false;
    let mut warn = |report: &FileReport| {
        cops_failed |= report.cops_failed;
        for warning in &report.warnings {
            if !warnings.contains(warning) {
                warnings.push(warning.clone());
            }
        }
    };
    warn(&report);
    // The offenses that passes corrected, with their lines.
    let mut fixed: Vec<Corrected> = Vec::new();
    // Edits that nest the file too deeply would only do so again. That is the
    // one error a pass can bring.
    let too_deep = std::cell::Cell::new(false);
    let invalid = |report: &FileReport| {
        if !report.errors.is_empty() {
            too_deep.set(true);
        }
        report.rejected()
    };
    loop {
        let (source, pending) = accepted
            .as_ref()
            .map(|(bytes, pending)| (bytes.as_slice(), pending))
            .or(normalized
                .as_ref()
                .map(|pending| (buffer.as_slice(), pending)))
            .unwrap_or((original, &report));
        let correcting = |name: &str| {
            active
                .enabled
                .iter()
                .chain(&active.disabled)
                .any(|cop| cop.name() == name && config.corrects(*cop, passes.unsafe_fixes))
        };
        let corrects =
            |offense: &&Offense| !withheld.contains(&offense.cop) && correcting(offense.cop);
        // Lint/ScriptPermission corrects the file's mode, not its source.
        // `FileUtils.chmod` leaves the target of a symlink as it is.
        if let Some(metadata) = metadata.as_mut().filter(|metadata| !metadata.executable)
            && pending
                .result
                .offenses
                .iter()
                .filter(corrects)
                .any(|offense| {
                    offense.cop == "Lint/ScriptPermission" && config.autocorrects(offense.cop)
                })
            && !read_path.is_symlink()
        {
            metadata.executable = true;
            if let Err(error) = crate::cops::lint::script_permission::make_executable(read_path) {
                chmod = Some(LintError {
                    path: shown.clone(),
                    position: None,
                    message: format!("could not make the file executable: {error}"),
                });
            }
        }
        let mut safe: Vec<_> = (pending.result.offenses.iter().chain(&pending.disabled))
            .filter(corrects)
            .cloned()
            .collect();
        // RuboCop looks for redundant disables when the other cops have no
        // more corrections to make.
        let redundant: Vec<_> = safe
            .extract_if(.., |offense| {
                offense.cop == "Lint/RedundantCopDisableDirective"
            })
            .collect();
        let separate = [&pending.separate_edits];
        let mut applied = crate::corrections::apply_separate(source, &safe, &separate);
        // RuboCop goes on after a correction that leaves its code as it was,
        // to find that it is in a loop.
        let idle = max_passes > 1 && safe.iter().any(|offense| changes_nothing(offense, source));
        if !idle && applied.as_ref().is_ok_and(|applied| applied.count == 0) {
            applied = crate::corrections::apply_separate(source, &redundant, &separate);
            safe = redundant;
            redundant_removed = true;
        }
        let applied = match applied {
            Ok(applied) => applied,
            Err(error) => {
                stopped = Some(format!("could not apply corrections: {error}"));
                break;
            }
        };
        if applied.count == 0 && !idle {
            break;
        }
        let bytes = lf_line_endings(applied.bytes);
        if done == max_passes {
            if !passes.explicit {
                stopped = Some(format!(
                    "corrections did not settle after {max_passes} passes"
                ));
            }
            break;
        }
        // As in RuboCop, every offense with a correction counts as corrected,
        // even where its cop's corrections were left to the next pass, and is
        // listed again when it comes back.
        let earlier = fixed.len();
        let lines: Vec<&[u8]> = source.split(|&b| b == b'\n').collect();
        fixed.extend(
            (safe
                .iter()
                .filter(|offense| offense.correctable() && !left_alone(offense)))
            .cloned()
            .map(|offense| {
                let line = lines
                    .get(offense.line as usize - 1)
                    .copied()
                    .unwrap_or_default();
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                let line = String::from_utf8_lossy(line).into_owned();
                (offense, line)
            }),
        );
        // Validate the new Ruby, and report current positions.
        let mut next = lint(&bytes, metadata, &fixed);
        // RuboCop looks for redundant disables once: the ones it left are not
        // among the offenses of the passes after it.
        if redundant_removed {
            (next.result.offenses)
                .retain(|offense| offense.cop != "Lint/RedundantCopDisableDirective");
        }
        if invalid(&next) {
            // `safe` has no withheld cop, so each round withholds new ones.
            let breaking = breaking_cops(source, &safe, &separate, |bytes| {
                invalid(&lint(bytes, metadata, &fixed))
            });
            fixed.truncate(earlier);
            if breaking.is_empty() {
                stopped = Some("corrections failed validation".into());
                break;
            }
            withheld.extend(breaking);
            withheld_panics.append(&mut next.internal_errors);
            continue;
        }
        let looped = !seen.insert(content_key(&bytes)) && max_passes > 1;
        if !too_deep.get() {
            withheld.clear();
            withheld_panics.clear();
        }
        total += applied.count;
        done += 1;
        warn(&next);
        // RuboCop stops here too, and keeps what this pass wrote. It reports
        // what this pass left of the cops that correct, as no other cop has
        // run, and does not look for redundant disables.
        if looped {
            let ran = |cop: &str| {
                cop != "Lint/RedundantCopDisableDirective"
                    && correcting(cop)
                    && config.autocorrects(cop)
            };
            next.result.offenses = (pending.result.offenses.iter())
                .filter(|o| ran(o.cop) && (!o.correctable() || left_alone(o)))
                .cloned()
                .map(|offense| Offense {
                    correction: None,
                    ..offense
                })
                .collect();
            next.result.global_offenses = (pending.result.global_offenses.iter())
                .filter(|o| ran(o.cop))
                .cloned()
                .collect();
        }
        accepted = Some((bytes, next));
        if looped {
            stopped = Some(
                "corrections restored an earlier version of the file; later passes were skipped"
                    .into(),
            );
            break;
        }
        if too_deep.get() {
            break;
        }
    }
    let withheld = (!withheld.is_empty()).then(|| LintError {
        path: shown.clone(),
        position: None,
        message: format!(
            "corrections of {} failed validation and were not applied",
            withheld.join(", ")
        ),
    });
    let stopped = stopped.map(|message| LintError {
        path: shown.clone(),
        position: None,
        message,
    });
    let Some((bytes, mut corrected)) = accepted else {
        report
            .errors
            .extend(withheld.into_iter().chain(stopped).chain(chmod));
        report.internal_errors.append(&mut withheld_panics);
        return report;
    };
    if let SourceInput::Memory(_) = input {
        corrected.corrected_source = Some(bytes);
    } else if let Err(error) = write_corrected(read_path, original, &bytes) {
        report.errors.push(LintError {
            path: shown,
            position: None,
            message: format!("could not write corrections: {error:#}"),
        });
        return report;
    }
    corrected.corrections_applied = total;
    corrected.result.corrected = fixed;
    corrected
        .errors
        .extend(withheld.into_iter().chain(stopped).chain(chmod));
    corrected.internal_errors.append(&mut withheld_panics);
    corrected.warnings = warnings;
    corrected.cops_failed = cops_failed;
    corrected
}

/// RuboCop's Parser buffer reads `\r\n` as `\n`, so a corrected file has
/// LF line endings throughout, literals and data included.
fn lf_line_endings(bytes: Vec<u8>) -> Vec<u8> {
    if memchr::memmem::find(&bytes, b"\r\n").is_none() {
        return bytes;
    }
    (0..bytes.len())
        .filter(|&i| !(bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n')))
        .map(|i| bytes[i])
        .collect()
}

/// The cops whose corrections make `source` `invalid`: each cop's edits are
/// tried, in order of their first offense, on top of those of the cops
/// before it that passed. RuboCop writes such corrections even when they
/// break the file; here only the breaking cops' edits are dropped.
// One validation per cop with edits, only on a failing pass;
// bisect the cops if that ever shows up in a profile.
fn breaking_cops(
    source: &[u8],
    safe: &[Offense],
    separate: &[&crate::corrections::SeparateEdits],
    invalid: impl Fn(&[u8]) -> bool,
) -> Vec<&'static str> {
    let mut cops: Vec<&'static str> = Vec::new();
    for offense in safe {
        if !cops.contains(&offense.cop) {
            cops.push(offense.cop);
        }
    }
    let mut passed: Vec<&'static str> = Vec::new();
    let mut breaking = Vec::new();
    for cop in cops {
        let trial: Vec<Offense> = safe
            .iter()
            .filter(|offense| offense.cop == cop || passed.contains(&offense.cop))
            .cloned()
            .collect();
        let valid = crate::corrections::apply_separate(source, &trial, separate)
            .is_ok_and(|applied| !invalid(&lf_line_endings(applied.bytes)));
        if valid {
            passed.push(cop);
        } else {
            breaking.push(cop);
        }
    }
    breaking
}

/// Whether a correctable offense was not corrected in this pass because of
/// another offense of its cop: its correction is an insertion of nothing.
fn left_alone(offense: &Offense) -> bool {
    let nothing = |c: &crate::offense::Correction| c.range.is_empty() && c.replacement.is_empty();
    offense.correction.as_ref().is_some_and(nothing)
}

/// Whether the correction of `offense` replaces code of `source` by the same.
fn changes_nothing(offense: &Offense, source: &[u8]) -> bool {
    (offense.correction.as_ref()).is_some_and(|c| {
        !c.range.is_empty() && source.get(c.range.clone()) == Some(c.replacement.as_bytes())
    })
}

fn content_key(bytes: &[u8]) -> (usize, u64) {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    (bytes.len(), hasher.finish())
}

/// Capture bytes and optional facts from one opened input. A failed metadata
/// query is inapplicable to metadata consumers, not a new lint failure. No
/// virtual/display path reaches this function; no descriptor survives the read.
fn read_disk_input(path: &Path) -> std::io::Result<(Vec<u8>, Option<SuppliedInputMetadata>)> {
    let mut input = fs::File::open(path)?;
    let metadata = SuppliedInputMetadata::from_file(&input);
    let mut bytes = Vec::new();
    input.read_to_end(&mut bytes)?;
    Ok((bytes, metadata))
}

/// Write a corrected file, which must still hold `original`, as RuboCop's
/// `Util.replace_file_contents` does: the new text goes into a file next to
/// it, which is renamed over it, so that a full disk cannot lose the source.
/// The mode stays, a symlink is written through, and a hard link keeps the old
/// text. Without permission for the other file, the source is overwritten in
/// place. A file this user may not write is refused, and so are lock files.
fn write_corrected(path: &Path, original: &[u8], corrected: &[u8]) -> Result<()> {
    let path = fs::canonicalize(path)?;
    anyhow::ensure!(
        !crate::discovery::is_filename_only(&path),
        "opaque gem lock files cannot be source-corrected"
    );
    let file = open_unchanged(&path, original)?;
    let mut temporary = path.clone().into_os_string();
    temporary.push(format!(".{}.rustocop.tmp", std::process::id()));
    let renamed = match fs::write(&temporary, corrected) {
        Ok(()) => fs::set_permissions(&temporary, file.metadata()?.permissions())
            .and_then(|()| fs::rename(&temporary, &path))
            .is_ok(),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => false,
        Err(error) => {
            let _ = fs::remove_file(&temporary);
            return Err(error.into());
        }
    };
    if renamed {
        return Ok(());
    }
    let _ = fs::remove_file(&temporary);
    overwrite(file, corrected)
}

/// Overwrite the file at `path`, which must still hold `expected`, with `new`
/// in place.
pub fn replace_file(path: &Path, expected: &[u8], new: &[u8]) -> Result<()> {
    overwrite(open_unchanged(path, expected)?, new)
}

/// Open the file at `path` for writing, if it still holds `expected`.
fn open_unchanged(path: &Path, expected: &[u8]) -> Result<fs::File> {
    let mut file = fs::OpenOptions::new().read(true).write(true).open(path)?;
    let mut current = Vec::with_capacity(expected.len());
    file.read_to_end(&mut current)?;
    anyhow::ensure!(
        current == expected,
        "file changed during the run; not overwritten"
    );
    Ok(file)
}

fn overwrite(mut file: fs::File, new: &[u8]) -> Result<()> {
    use std::io::{Seek, Write};

    file.rewind()?;
    file.write_all(new)?;
    file.set_len(new.len() as u64)?;
    Ok(())
}

/// Lint an inline source with the default config — the cop test seam.
#[cfg(test)]
pub(crate) fn lint_str(source: &str) -> Vec<Offense> {
    let registry = Registry::new();
    let config = ResolvedConfig::default();
    lint_str_selected(
        &CopSelection::new(&registry, &config, &[], &[]),
        source,
        CorrectionMode::None,
    )
}

/// Lint an inline source with these cops and the default config. Panics,
/// failing the test, if a cop panicked: the pipeline would only report it.
#[cfg(test)]
pub(crate) fn lint_str_with(active: &[&dyn crate::cops::Cop], source: &str) -> Vec<Offense> {
    lint_str_in_mode(active, source, CorrectionMode::None)
}

#[cfg(test)]
pub(crate) fn lint_str_at(
    ruby_version: crate::cops::policy::RubyVersion,
    active: &[&dyn crate::cops::Cop],
    source: &str,
) -> Vec<Offense> {
    let config = ResolvedConfig {
        ruby_version,
        ..ResolvedConfig::default()
    };
    lint_str_in(&config, active, source)
}

/// Lint an inline source with these cops and `config`, collecting
/// corrections.
#[cfg(test)]
pub(crate) fn lint_str_in(
    config: &ResolvedConfig,
    active: &[&dyn crate::cops::Cop],
    source: &str,
) -> Vec<Offense> {
    let mut offenses = lint_str_for_edits(config, active, source).0;
    sort_offenses(&mut offenses);
    offenses
}

/// [`lint_str_in`] in the order in which the cops reported the offenses, with
/// the separate edits of the corrections.
#[cfg(test)]
pub(crate) fn lint_str_for_edits(
    config: &ResolvedConfig,
    active: &[&dyn crate::cops::Cop],
    source: &str,
) -> (Vec<Offense>, crate::corrections::SeparateEdits) {
    let passes = Passes {
        max: 1,
        explicit: true,
        unsafe_fixes: true,
    };
    let report = lint_one_in_mode(
        Path::new("test.rb"),
        Path::new("test.rb"),
        Path::new("test.rb"),
        SourceInput::Memory(source.as_bytes()),
        &CopSelection::explicit(active, config),
        config,
        CorrectionMode::CollectAfter(&[], passes),
    );
    assert!(!report.rejected(), "{source:?}: {report:?}");
    (report.result.offenses, report.separate_edits)
}
/// The correction test seam: collect eligible corrections, but never write.
#[cfg(test)]
pub(crate) fn lint_str_with_corrections(
    active: &[&dyn crate::cops::Cop],
    source: &str,
) -> Vec<Offense> {
    lint_str_in_mode(active, source, CorrectionMode::Collect)
}

/// The correction test seam for a supplied path (cop path policies apply).
#[cfg(test)]
pub(crate) fn lint_path_with_corrections(
    active: &[&dyn crate::cops::Cop],
    path: &str,
    source: &str,
) -> Vec<Offense> {
    let config = ResolvedConfig::default();
    let report = lint_one_in_mode(
        Path::new(path),
        Path::new(path),
        Path::new(path),
        SourceInput::Memory(source.as_bytes()),
        &CopSelection::explicit(active, &config),
        &config,
        CorrectionMode::Collect,
    );
    assert!(report.internal_errors.is_empty(), "{source:?}");
    offenses_of_cops(report)
}

#[cfg(test)]
fn lint_str_in_mode(
    active: &[&dyn crate::cops::Cop],
    source: &str,
    mode: CorrectionMode<'_>,
) -> Vec<Offense> {
    lint_str_selected(
        &CopSelection::explicit(active, &ResolvedConfig::default()),
        source,
        mode,
    )
}

#[cfg(test)]
fn lint_str_selected(
    active: &CopSelection<'_>,
    source: &str,
    mode: CorrectionMode<'_>,
) -> Vec<Offense> {
    let config = ResolvedConfig::default();
    let report = lint_one_in_mode(
        Path::new("test.rb"),
        Path::new("test.rb"),
        Path::new("test.rb"),
        SourceInput::Memory(source.as_bytes()),
        active,
        &config,
        mode,
    );
    if !report.internal_errors.is_empty() {
        let mut details = String::new();
        for error in &report.internal_errors {
            details.push_str(&format!("\n{error}"));
            if let Some(backtrace) = &error.panic.backtrace {
                details.push_str(&format!("\n{backtrace}"));
            }
        }
        panic!("linting {source:?} panicked:{details}");
    }
    offenses_of_cops(report)
}

/// The offenses without those of Lint/Syntax, so that the test of a cop can
/// show that it leaves a source with syntax errors alone.
#[cfg(test)]
fn offenses_of_cops(report: FileReport) -> Vec<Offense> {
    let mut offenses = report.result.offenses;
    offenses.retain(|o| o.cop != crate::cops::lint::syntax::NAME);
    offenses
}

#[cfg(test)]
mod fix_tests;
#[cfg(test)]
mod gem_input_tests;
#[cfg(test)]
mod metadata_tests;
#[cfg(test)]
mod post_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_preflight_runs_before_cops_on_default_test_stacks() {
        let mut source = String::new();
        // Each definition nests two levels deeper: `foo2045`'s splat at
        // line 4092 is the first node beyond the limit.
        for i in 0..2100 {
            source.push_str(&format!("def foo{i}(*args)\nbar(*args)\n"));
        }
        source.push_str(&"end\n".repeat(2100));
        let config = ResolvedConfig::default();
        let registry = Registry::new();
        let active = select_active(&registry, &config, &[], &[]);
        let report = lint_one(
            Path::new("deep.rb"),
            Path::new("deep.rb"),
            Some(source.as_bytes()),
            &active,
            &config,
        );
        assert!(report.result.offenses.is_empty());
        assert!(report.internal_errors.is_empty());
        assert_eq!(report.errors.len(), 1);
        assert_eq!(
            report.errors[0].message,
            "AST exceeds maximum depth of 4096"
        );
        assert_eq!(report.errors[0].position, Some((4092, 5)));
    }

    #[test]
    fn rejected_receiver_chain_cleanup_fits_default_test_stack() {
        let source = format!("root{}\n", ".foo".repeat(5000));
        let report = lint_one(
            Path::new("chain.rb"),
            Path::new("chain.rb"),
            Some(source.as_bytes()),
            &[],
            &ResolvedConfig::default(),
        );
        assert_eq!(report.errors.len(), 1);
        assert_eq!(
            report.errors[0].message,
            "AST exceeds maximum depth of 4096"
        );
        assert!(report.result.offenses.is_empty());
        assert!(report.internal_errors.is_empty());
    }

    #[test]
    fn supported_depth_boundary_preserves_real_cop_and_scope_diagnostics() {
        // Raw Prism parses of these sources need the stack the pipeline
        // gives a file.
        stacker::grow(crate::cops::depth::STACK_SIZE, || {
            // Each source's deepest node sits exactly at the limit, 4096.
            const DEFS: usize = 2045;
            let mut defs = String::new();
            for i in 0..DEFS {
                defs.push_str(&format!("def foo{i}(*args)\nbar(*args)\n"));
            }
            defs.push_str(&"end\n".repeat(DEFS));
            let sources = [
                defs,
                format!("{}1{}", "[".repeat(4093), "]".repeat(4093)),
                format!("root{}", ".foo".repeat(4093)),
                format!("{}[1]\n{}", "begin\n".repeat(2046), "end\n".repeat(2046)),
                format!("{}[1]\n{}", "each do\n".repeat(1364), "end\n".repeat(1364)),
            ];
            let config = ResolvedConfig::default();
            let registry = Registry::new();
            let active = select_active(&registry, &config, &[], &[]);
            for (index, source) in sources.iter().enumerate() {
                let parsed = ruby_prism::parse(source.as_bytes());
                assert_eq!(parsed.errors().count(), 0);
                assert_eq!(
                    crate::cops::depth::check(&parsed.node().as_program_node().unwrap()),
                    Ok(())
                );
                let report = lint_one(
                    Path::new("boundary.rb"),
                    Path::new("boundary.rb"),
                    Some(source.as_bytes()),
                    &active,
                    &config,
                );
                assert!(report.errors.is_empty(), "{report:?}");
                assert!(report.internal_errors.is_empty(), "{report:?}");
                if index == 0 {
                    let forwarding: Vec<_> = report
                        .result
                        .offenses
                        .iter()
                        .filter(|offense| offense.cop == "Style/ArgumentsForwarding")
                        .collect();
                    assert_eq!(forwarding.len(), 2 * DEFS);
                    assert_eq!((forwarding[0].line, forwarding[0].col), (1, 10));
                }
            }
        });
    }

    #[test]
    fn syntax_errors_take_precedence_over_depth_rejection() {
        let source = format!("{}1{}", "[".repeat(100), "]".repeat(99));
        let report = lint_one(
            Path::new("bad.rb"),
            Path::new("bad.rb"),
            Some(source.as_bytes()),
            &[],
            &ResolvedConfig::default(),
        );
        assert!(report.errors.is_empty());
        assert!(!report.result.offenses.is_empty());
        assert!(
            report
                .result
                .offenses
                .iter()
                .all(|o| o.cop == "Lint/Syntax")
        );
        assert!(report.internal_errors.is_empty());
    }

    #[test]
    fn highlights_use_expression_ranges_not_enclosing_constructs() {
        // RuboCop's highlights, including its send/block distinction and
        // keyword-only offenses. The last line is inclusive.
        for (cop, source, expected) in [
            (
                "Lint/Debugger",
                "binding.pry(\n  value\n) do\n  work\nend\n",
                (1, 3),
            ),
            (
                "Lint/DeprecatedClassMethods",
                "File.exists?(\n  path\n)\n",
                (1, 1),
            ),
            (
                "Lint/DeprecatedClassMethods",
                "attr :name,\n  true\n",
                (1, 2),
            ),
            ("Lint/RaiseException", "raise ::\n  Exception\n", (1, 2)),
            ("Lint/SelfAssignment", "values[0] =\n  values[0]\n", (1, 2)),
            (
                "Lint/BinaryOperatorWithIdenticalOperands",
                "value.==(\n  value\n) do\n  work\nend\n",
                (1, 3),
            ),
            (
                "Lint/InheritException",
                "class C < ::\n  Exception\nend\n",
                (1, 2),
            ),
            (
                "Lint/RescueException",
                "begin\n  work\nrescue Exception\n  recover(\n    error)\nrescue Other\n  other\nend\n",
                (3, 5),
            ),
            (
                "Lint/SuppressedException",
                "begin\n  work\nrescue Exception,\n  Other\nend\n",
                (3, 4),
            ),
            (
                "Lint/DuplicateMethods",
                "def foo; end\ndef foo(\n  parameter\n)\n  work\nend\n",
                (2, 2),
            ),
            (
                "Lint/NestedMethodDefinition",
                "def outer\n  def inner\n    work\n  end\nend\n",
                (2, 4),
            ),
            (
                "Lint/EnsureReturn",
                "begin\n  work\nensure\n  return [\n    value\n  ]\nend\n",
                (4, 6),
            ),
            (
                "Style/RedundantReturn",
                "def foo\n  return [\n    value\n  ]\nend\n",
                (2, 2),
            ),
            ("Style/HashSyntax", "{ :foo \\\n  => value }\n", (1, 2)),
            ("Style/RedundantParentheses", "x = (\n  value\n)\n", (1, 3)),
            (
                "Lint/DuplicateHashKey",
                "{ [1, 2] => a, [\n  1, 2\n] => b }\n",
                (1, 3),
            ),
            (
                "Lint/DuplicateSetElement",
                "Set[ [1, 2], [\n  1, 2\n] ]\n",
                (1, 3),
            ),
            (
                "Lint/DuplicateCaseCondition",
                "case x\nwhen [1, 2], [\n  1, 2\n]\n  work\nend\n",
                (2, 4),
            ),
            (
                "Lint/DuplicateElsifCondition",
                "if foo(1)\n  work\nelsif foo(\n  1\n)\n  work\nend\n",
                (3, 5),
            ),
            (
                "Lint/DuplicateRescueException",
                "begin\n  work\nrescue ::Exception\n  work\nrescue ::\n  Exception\n  work\nend\n",
                (5, 6),
            ),
            (
                "Lint/LiteralAsCondition",
                "if [\n  1, 2\n]\n  work\nend\n",
                (1, 3),
            ),
            (
                "Lint/LiteralInInterpolation",
                "\"#{[\n  1, 2\n]}\"\n",
                (1, 3),
            ),
            ("Lint/EmptyInterpolation", "\"#{\n}\"\n", (1, 2)),
            (
                "Naming/ClassAndModuleCamelCase",
                "class Bad_Name::\n  Inner\nend\n",
                (1, 2),
            ),
            ("Security/JSONLoad", "JSON.load(\n  value\n)\n", (1, 1)),
            (
                "Security/IoMethods",
                "IO.read(\n  path\n) do\n  work\nend\n",
                (1, 3),
            ),
            ("Security/CompoundHash", "[\n  value\n].hash\n", (1, 3)),
            (
                "Naming/MethodName",
                "define_method(\n  :badName\n) do\n  work\nend\n",
                (1, 3),
            ),
            (
                "Naming/MethodParameterName",
                "def foo(x = [\n  value\n])\nend\n",
                (1, 1),
            ),
            (
                "Lint/Void",
                "def foo\n  lambda do\n    work\n  end\n  work\nend\n",
                (2, 4),
            ),
            (
                "Lint/UnreachableCode",
                "def foo\n  return\n  work do\n    more\n  end\nend\n",
                (3, 5),
            ),
        ] {
            assert!(
                ruby_prism::parse(source.as_bytes())
                    .errors()
                    .next()
                    .is_none(),
                "fixture must parse: {source}"
            );
            let found: Vec<_> = lint_str(source)
                .into_iter()
                .filter(|o| o.cop == cop)
                .collect();
            assert_eq!(found.len(), 1, "{cop}: {source}");
            assert_eq!(
                (found[0].line, found[0].end_line),
                expected,
                "{cop}: {source}"
            );
            let mut lines: Vec<_> = source.lines().map(str::to_owned).collect();
            lines[expected.1 as usize - 1].push_str(&format!(" # rubocop:disable {cop}"));
            let suppressed = lines.join("\n");
            assert!(
                ruby_prism::parse(suppressed.as_bytes())
                    .errors()
                    .next()
                    .is_none(),
                "fixture must parse: {suppressed}"
            );
            assert!(
                lint_str(&suppressed).iter().all(|o| o.cop != cop),
                "last-line disable: {cop}: {suppressed}"
            );
        }
    }

    #[test]
    fn same_position_offenses_are_sorted_by_cop_in_either_registry_order() {
        use crate::cops::lint::{RescueException, SuppressedException};

        for cops in [
            vec![
                Box::new(RescueException) as Box<dyn crate::cops::Cop>,
                Box::new(SuppressedException),
            ],
            vec![
                Box::new(SuppressedException) as Box<dyn crate::cops::Cop>,
                Box::new(RescueException),
            ],
        ] {
            let report = run_files(
                &Registry::from_cops(cops),
                &[("x.rb", "begin\n  work\nrescue Exception\nend\n")],
            );
            let found: Vec<_> = report.results[0]
                .offenses
                .iter()
                .map(|o| (o.line, o.col, o.cop))
                .collect();
            assert_eq!(
                found,
                [
                    (3, 1, "Lint/RescueException"),
                    (3, 1, "Lint/SuppressedException"),
                ]
            );
        }
    }

    /// Emits messages in reverse alphabetical order at the same position.
    struct MessageCop(&'static str);

    impl crate::cops::Cop for MessageCop {
        fn name(&self) -> &'static str {
            self.0
        }

        fn check_source(&self, _file: &SourceFile, out: &mut Vec<Offense>) {
            for message in ["Zulu", "Alpha"] {
                out.push(Offense {
                    correction: None,
                    cop: self.name(),
                    severity: self.severity(),
                    message: message.to_string(),
                    line: 1,
                    end_line: 1,
                    col: 1,
                });
            }
        }
    }

    #[test]
    fn same_position_offenses_from_one_cop_are_sorted_by_message() {
        let found = lint_str_with(&[&MessageCop("Lint/Messages")], "work\n");
        let messages: Vec<_> = found.iter().map(|o| o.message.as_str()).collect();
        assert_eq!(messages, ["Alpha", "Zulu"]);
    }

    struct RepeatCop;

    impl crate::cops::Cop for RepeatCop {
        fn name(&self) -> &'static str {
            "Lint/Repeat"
        }

        fn check_source(&self, _file: &SourceFile, out: &mut Vec<Offense>) {
            for (end_line, message) in [(1, "Same"), (2, "Same"), (1, "Other")] {
                out.push(Offense {
                    correction: None,
                    cop: self.name(),
                    severity: self.severity(),
                    message: message.to_string(),
                    line: 1,
                    end_line,
                    col: 1,
                });
            }
        }

        fn check_filename(&self, _path: &Path, out: &mut Vec<GlobalOffense>) {
            for _ in 0..2 {
                out.push(GlobalOffense {
                    cop: self.name(),
                    severity: self.severity(),
                    message: "Whole file".to_string(),
                });
            }
        }
    }

    #[test]
    fn a_run_reports_identical_offenses_once() {
        let registry = Registry::from_cops(vec![Box::new(RepeatCop)]);
        let report = run_files(&registry, &[("x.rb", "work\nmore\n")]);
        let messages: Vec<_> = report.results[0]
            .offenses
            .iter()
            .map(|o| o.message.as_str())
            .collect();
        assert_eq!(messages, ["Other", "Same"]);
        assert_eq!(report.results[0].global_offenses.len(), 1);
        assert_eq!(report.offense_count(), 3);
        assert_eq!(lint_str_with(&[&RepeatCop], "work\nmore\n").len(), 3);
    }

    #[test]
    fn nested_empty_blocks_at_one_position_are_reported_once() {
        let report = run_files(
            &Registry::new(),
            &[("x.rb", "TracePoint.new(:line) {}.enable {}\n")],
        );
        let found: Vec<_> = report.results[0]
            .offenses
            .iter()
            .filter(|o| o.cop == "Lint/EmptyBlock")
            .map(|o| (o.line, o.col))
            .collect();
        assert_eq!(found, [(1, 1)]);
    }

    #[test]
    fn every_output_format_preserves_cop_then_message_order() {
        let registry = Registry::from_cops(vec![
            Box::new(MessageCop("Lint/Beta")),
            Box::new(MessageCop("Lint/Alpha")),
        ]);
        let report = run_files(&registry, &[("x.rb", "work\n")]);
        assert_eq!(
            crate::output::render_text(&report),
            "x.rb:1:1: W: Alpha (Lint/Alpha)\n\
             x.rb:1:1: W: Zulu (Lint/Alpha)\n\
             x.rb:1:1: W: Alpha (Lint/Beta)\n\
             x.rb:1:1: W: Zulu (Lint/Beta)\n\n\
             1 file inspected, 4 offenses detected\n"
        );
        assert_eq!(
            crate::output::render_github(&report),
            "::error file=x.rb,line=1,col=1,title=Lint/Alpha::x.rb:1:1: Lint/Alpha: Alpha\n\
             ::error file=x.rb,line=1,col=1,title=Lint/Alpha::x.rb:1:1: Lint/Alpha: Zulu\n\
             ::error file=x.rb,line=1,col=1,title=Lint/Beta::x.rb:1:1: Lint/Beta: Alpha\n\
             ::error file=x.rb,line=1,col=1,title=Lint/Beta::x.rb:1:1: Lint/Beta: Zulu\n\
             1 file inspected, 4 offenses detected\n"
        );
    }

    #[test]
    fn reports_syntax_errors_and_continues() {
        let registry = Registry::new();
        let mut config = ResolvedConfig::default();
        let options = RunOptions::default();
        let tmp = tempfile::tempdir().unwrap();
        config.root = tmp.path().to_path_buf();
        let bad = tmp.path().join("broken.rb");
        std::fs::write(&bad, "def oops(\n").unwrap();
        let good = tmp.path().join("fine.rb");
        std::fs::write(&good, "# frozen_string_literal: true\n\n1 + 1\n").unwrap();

        let report = run(&[tmp.path().to_path_buf()], &options, &config, &registry).unwrap();
        assert_eq!(report.files_inspected, 2);
        assert!(report.errors.is_empty());
        assert_eq!(report.results[0].offenses[0].cop, "Lint/Syntax");
        assert_eq!(report.offense_count(), report.syntax_error_count());
        assert_eq!(report.exit_code(), EXIT_OFFENSES);
    }

    #[test]
    fn syntax_errors_carry_their_position() {
        let report = run_files(&Registry::new(), &[("x.rb", "x = 1\nfoo(1, ]\n")]);
        // Prism reports several diagnostics, all at the stray `]`.
        let offenses = &report.results[0].offenses;
        assert!(!offenses.is_empty());
        for offense in offenses {
            assert_eq!(offense.cop, "Lint/Syntax");
            assert_eq!((offense.line, offense.col), (2, 8), "{offense:?}");
        }
    }

    pub(super) fn encoded_position_prefixes() -> Vec<(&'static [u8], u32)> {
        vec![
            (b"# coding: ascii-8bit\n\"\xe3\x80\x80\"; ", 8),
            (b"# coding: ISO-8859-1\n\"\xe3\x80\x80\"; ", 8),
            (b"# coding: Windows-1252\n\"\xc3\xa9\"; ", 7),
            (b"# coding: Shift_JIS\n\"\x82\xa0\"; ", 6),
            (b"# coding: EUC-JP\n\"\xa4\xa2\"; ", 6),
            (b"# coding: UTF-8\n\"\xe3\x80\x80\"; ", 6),
            // Prism stops at the first legacy `coding` candidate even when
            // it lacks a separator; the later declaration is ignored.
            (
                b"# coding guidelines; coding: ascii-8bit\n\"\xe3\x80\x80\"; ",
                6,
            ),
            // A BOM overrides the pragma, including on subsequent lines.
            (b"\xef\xbb\xbf# coding: ascii-8bit\n\"\xe3\x80\x80\"; ", 6),
        ]
    }

    #[test]
    fn encoded_source_offenses_use_ruby_character_columns() {
        for (prefix, col) in encoded_position_prefixes() {
            let mut source = prefix.to_vec();
            source.extend_from_slice(b"binding.pry\n");
            let report = lint_one(
                Path::new("x.rb"),
                Path::new("x.rb"),
                Some(&source),
                &[&crate::cops::lint::Debugger::default()],
                &ResolvedConfig::default(),
            );
            assert!(report.errors.is_empty(), "{report:?}");
            assert!(report.internal_errors.is_empty(), "{report:?}");
            let found = &report.result.offenses;
            assert_eq!(found.len(), 1, "{source:?}");
            assert_eq!((found[0].line, found[0].col), (2, col), "{source:?}");
            assert_eq!(
                found[0].message,
                "Remove debugger entry point `binding.pry`."
            );
        }
    }

    #[test]
    fn encoded_source_syntax_errors_use_ruby_character_columns() {
        for (prefix, col) in encoded_position_prefixes() {
            let mut source = prefix.to_vec();
            source.extend_from_slice(b"foo(1, ]\n");
            let report = lint_one(
                Path::new("x.rb"),
                Path::new("x.rb"),
                Some(&source),
                &[],
                &ResolvedConfig::default(),
            );
            assert!(report.internal_errors.is_empty(), "{report:?}");
            assert!(!report.result.offenses.is_empty(), "{source:?}");
            for offense in &report.result.offenses {
                assert_eq!(offense.cop, "Lint/Syntax");
                assert_eq!((offense.line, offense.col), (2, col + 7), "{source:?}");
            }
        }
    }

    #[test]
    fn a_utf8_bom_is_a_column_of_an_offense() {
        for (source, first_col) in [
            ("binding.pry\n  binding.pry\n", 1),
            ("é = 1; binding.pry\n  binding.pry\n", 8),
        ] {
            let plain = lint_str_with(&[&crate::cops::lint::Debugger::default()], source);
            let bom = lint_str_with(
                &[&crate::cops::lint::Debugger::default()],
                &format!("\u{feff}{source}"),
            );
            assert_eq!(plain.len(), 2);
            assert_eq!((plain[0].line, plain[0].col), (1, first_col));
            assert_eq!((plain[1].line, plain[1].col), (2, 3));
            assert_eq!(bom.len(), plain.len());
            for (actual, expected) in bom.iter().zip(&plain) {
                assert_eq!(
                    (actual.line, actual.end_line, actual.col, &actual.message),
                    (
                        expected.line,
                        expected.end_line,
                        expected.col + u32::from(expected.line == 1),
                        &expected.message
                    ),
                    "{source:?}"
                );
            }
        }
    }

    #[test]
    fn a_utf8_bom_is_a_column_of_a_syntax_error() {
        for (source, col) in [("foo(1, ]\n", 8), ("é = 1; foo(1, ]\n", 15)] {
            let registry = Registry::new();
            let plain = run_files(&registry, &[("x.rb", source)]);
            let bom = run_files(&registry, &[("x.rb", &format!("\u{feff}{source}"))]);
            let (plain, bom) = (&plain.results[0].offenses, &bom.results[0].offenses);
            assert!(!plain.is_empty());
            assert_eq!(bom.len(), plain.len());
            for (actual, expected) in bom.iter().zip(plain) {
                assert_eq!((expected.line, expected.col), (1, col));
                assert_eq!((actual.line, actual.col), (1, col + 1), "{source:?}");
                assert_eq!(actual.message, expected.message);
            }
        }
    }

    #[test]
    fn read_errors_have_no_position() {
        let config = ResolvedConfig::default();
        let tmp = tempfile::tempdir().unwrap();
        let report = lint_one(
            &tmp.path().join("missing.rb"),
            Path::new("missing.rb"),
            None,
            &[],
            &config,
        );
        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.errors[0].position, None);
        assert!(
            report.errors[0]
                .message
                .starts_with("could not read file: ")
        );
    }

    #[test]
    fn stdin_lints_and_reports_offenses() {
        let registry = Registry::new();
        let config = ResolvedConfig::default();
        let options = RunOptions {
            stdin: Some(PathBuf::from("stdin.rb")),
            ..RunOptions::default()
        };
        // run() reads real stdin; exercise lint_one's stdin path directly.
        let report = lint_one(
            Path::new("stdin.rb"),
            Path::new("stdin.rb"),
            Some(b"# frozen_string_literal: true\n\nbinding.pry\n"),
            &select_active(&registry, &config, &[], &[]),
            &config,
        );
        assert!(report.errors.is_empty());
        assert!(report.internal_errors.is_empty());
        assert_eq!(report.result.offenses.len(), 1);
        assert_eq!(report.result.offenses[0].cop, "Lint/Debugger");
        assert_eq!(options.stdin, Some(PathBuf::from("stdin.rb")));
    }

    #[test]
    fn empty_input_runs_source_lifecycle_without_requiring_statements() {
        let found = lint_str("");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].cop, "Lint/EmptyFile");
        assert_eq!((found[0].line, found[0].col), (1, 1));
        assert!(found[0].correction.is_none());
        let found = lint_str("# just a comment\n");
        assert_eq!(
            found.iter().map(|o| o.cop).collect::<Vec<_>>(),
            ["Style/FrozenStringLiteralComment"]
        );
    }

    #[test]
    fn multiple_files_are_sorted_and_counted() {
        let registry = Registry::new();
        let mut config = ResolvedConfig::default();
        let options = RunOptions::default();
        let tmp = tempfile::tempdir().unwrap();
        config.root = tmp.path().to_path_buf();
        let magic = "# frozen_string_literal: true\n\n";
        std::fs::write(tmp.path().join("z.rb"), format!("{magic}binding.pry\n")).unwrap();
        std::fs::write(tmp.path().join("a.rb"), format!("{magic}debugger\n")).unwrap();

        let report = run(&[tmp.path().to_path_buf()], &options, &config, &registry).unwrap();
        assert_eq!(report.files_inspected, 2);
        assert_eq!(report.results.len(), 2);
        assert_eq!(report.results[0].path, PathBuf::from("a.rb"));
        assert_eq!(report.offense_count(), 2);
    }

    /// A registry of the deliberately panicking test cops plus Lint/Debugger.
    fn panicking_registry() -> Registry {
        Registry::from_cops(vec![
            Box::new(crate::cops::testing::PanicOnCall),
            Box::new(crate::cops::testing::PanicOnSource),
            Box::new(crate::cops::lint::Debugger::default()),
        ])
    }

    /// Lint a temporary directory holding `files` with `registry`.
    fn run_files(registry: &Registry, files: &[(&str, &str)]) -> RunReport {
        let mut config = ResolvedConfig::default();
        let tmp = tempfile::tempdir().unwrap();
        config.root = tmp.path().to_path_buf();
        config.cwd = tmp.path().to_path_buf();
        for (name, source) in files {
            let path = tmp.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, source).unwrap();
        }
        let options = RunOptions::default();
        run(&[tmp.path().to_path_buf()], &options, &config, registry).unwrap()
    }

    fn offenses_of(report: &RunReport) -> Vec<(String, &'static str, u32)> {
        report
            .results
            .iter()
            .flat_map(|result| {
                result
                    .offenses
                    .iter()
                    .map(|o| (result.path.display().to_string(), o.cop, o.line))
            })
            .collect()
    }

    #[test]
    fn a_panicking_cop_on_one_file_does_not_stop_other_files_or_cops() {
        let report = run_files(
            &panicking_registry(),
            &[
                ("a.rb", "mark\n"),
                ("b.rb", "mark\nboom\nbinding.pry\nmark\n"),
                ("c.rb", "debugger\nmark\n"),
            ],
        );
        assert_eq!(report.files_inspected, 3);
        assert_eq!(
            offenses_of(&report),
            [
                ("a.rb".to_string(), "Lint/PanicOnCall", 1),
                ("a.rb".to_string(), "Lint/PanicOnSource", 1),
                // Each panicking cop sits out the rest of b.rb only.
                ("b.rb".to_string(), "Lint/PanicOnCall", 1),
                ("b.rb".to_string(), "Lint/Debugger", 3),
                ("c.rb".to_string(), "Lint/Debugger", 1),
                ("c.rb".to_string(), "Lint/PanicOnCall", 2),
                ("c.rb".to_string(), "Lint/PanicOnSource", 2),
            ]
        );
        // One report per cop and file, in run order: check_source first.
        let reported: Vec<_> = report
            .internal_errors
            .iter()
            .map(|e| (e.path.clone(), e.cop, e.position))
            .collect();
        assert_eq!(
            reported,
            [
                (PathBuf::from("b.rb"), Some("Lint/PanicOnSource"), None),
                (
                    PathBuf::from("b.rb"),
                    Some("Lint/PanicOnCall"),
                    Some((2, 1))
                ),
            ]
        );
        assert!(report.errors.is_empty());
        assert!(report.has_errors());
        assert_eq!(report.exit_code(), EXIT_ERRORS);
    }

    #[test]
    fn internal_errors_name_the_cop_the_file_and_the_panic() {
        let report = run_files(&panicking_registry(), &[("lib/x.rb", "boom\n")]);
        let rendered = report.internal_errors[1].to_string();
        assert!(
            rendered.starts_with(
                "lib/x.rb:1:1: internal error: Lint/PanicOnCall panicked: index out of bounds"
            ),
            "{rendered}"
        );
        assert!(rendered.contains("(at src/cops/testing.rs:"), "{rendered}");
        let rendered = report.internal_errors[0].to_string();
        assert!(
            rendered.starts_with("lib/x.rb: internal error: Lint/PanicOnSource panicked: PanicOnSource saw `boom` (at src/cops/testing.rs:"),
            "{rendered}"
        );
    }

    #[test]
    fn panics_are_not_reported_for_files_that_do_not_parse() {
        let report = run_files(&panicking_registry(), &[("x.rb", "boom(\n")]);
        assert!(report.internal_errors.is_empty());
        assert_eq!(report.results[0].offenses[0].cop, "Lint/Syntax");
    }

    #[test]
    fn directives_still_filter_the_offenses_of_a_cop_that_panicked() {
        let report = run_files(
            &panicking_registry(),
            &[(
                "x.rb",
                "mark # rubocop:disable Lint/PanicOnCall\nmark\nboom\n",
            )],
        );
        assert_eq!(
            offenses_of(&report),
            [("x.rb".to_string(), "Lint/PanicOnCall", 2)]
        );
        assert_eq!(report.internal_errors.len(), 2);
    }

    #[test]
    fn a_panic_outside_any_cop_is_an_internal_error_for_the_file() {
        let _quiet = crate::isolation::QuietPanics::enter();
        let report = guard_file(Path::new("lib/x.rb"), Path::new("lib/x.rb"), || {
            panic!("directive parser bug")
        });
        assert!(report.result.offenses.is_empty());
        assert!(report.errors.is_empty());
        assert_eq!(report.internal_errors.len(), 1);
        let error = &report.internal_errors[0];
        assert_eq!(error.cop, None);
        assert!(
            error.to_string().starts_with(
                "lib/x.rb: internal error: rustocop panicked: directive parser bug (at src/pipeline.rs:"
            ),
            "{error}"
        );
    }

    #[test]
    #[should_panic(expected = "Lint/PanicOnCall panicked: index out of bounds")]
    fn cop_tests_fail_loudly_when_the_cop_panics() {
        lint_str_with(&[&crate::cops::testing::PanicOnCall], "boom\n");
    }

    #[test]
    fn exit_codes() {
        let mut report = RunReport::default();
        assert_eq!(report.exit_code(), EXIT_CLEAN);
        report.results.push(FileResult {
            corrected: Vec::new(),
            global_offenses: Vec::new(),
            path: PathBuf::from("a.rb"),
            shown: PathBuf::from("a.rb"),
            offenses: lint_str("binding.pry\n"),
        });
        report.failed = true;
        assert_eq!(report.exit_code(), EXIT_OFFENSES);
        report.internal_errors.push(InternalError {
            path: PathBuf::from("a.rb"),
            cop: Some("Lint/Debugger"),
            position: None,
            panic: crate::isolation::CaughtPanic {
                message: "oops".to_string(),
                location: None,
                backtrace: None,
            },
        });
        assert_eq!(report.exit_code(), EXIT_ERRORS, "errors win over offenses");
        report.internal_errors.clear();
        report.errors.push(LintError {
            path: PathBuf::from("b.rb"),
            position: Some((1, 1)),
            message: "syntax error".to_string(),
        });
        assert_eq!(report.exit_code(), EXIT_ERRORS);
    }
}
