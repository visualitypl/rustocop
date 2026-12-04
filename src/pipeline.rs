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
    offense::{Correction, GlobalOffense, Offense, Severity},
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
/// Exit code: errors (bad config, unreadable or unparseable files, internal
/// errors).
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
    /// Errors encountered while linting (io, syntax), sorted by path.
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
    /// The source read from stdin, for `--stdin`.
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

/// An error for one file (read failure, syntax or excessive AST depth). The run continues.
#[derive(Debug)]
pub struct LintError {
    /// The file's path, as the output shows it.
    pub path: PathBuf,
    /// The 1-based (line, column) of a syntax/depth error; `None` for a read
    /// failure, which concerns the whole file.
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
    /// Read, syntax/depth, correction-validation or write errors. Read and
    /// initial syntax/depth errors prevent cops from running.
    pub errors: Vec<LintError>,
    /// Panics caught while linting the file.
    pub internal_errors: Vec<InternalError>,
    /// Warnings about the config that the file's offenses bring out.
    pub warnings: Vec<String>,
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
            internal_errors: Vec::new(),
            warnings: Vec::new(),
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

    /// Whether the run hit any errors, internal ones included.
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty() || !self.internal_errors.is_empty()
    }

    /// The process exit code: errors win over offenses that fail the run.
    pub fn exit_code(&self) -> i32 {
        if self.has_errors() {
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

/// Run rustocop over the given paths. Invalid selectors fail before any
/// files or stdin are read.
pub fn run(
    paths: &[PathBuf],
    options: &RunOptions,
    config: &ResolvedConfig,
    registry: &Registry,
) -> Result<RunReport> {
    if options.fix && options.stdin.is_some() {
        bail!("--fix cannot be used with --stdin; pass file paths to rewrite files");
    }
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
    validate_selections(options, registry, config)?;
    let active = CopSelection::new(registry, config, &options.only, &options.except);

    let cwd = config.cwd()?;
    let mut selection = crate::discovery::Selection::of(config, &cwd, options.force_exclusion);
    selection.newest_first = options.fail_fast;
    // RuboCop's `ConfigStore`: a folder walked, and a file, run with the
    // `.rubocop.yml` of their folder, the nearest one, when that is not the
    // run's.
    let mut folders = FolderConfigs::new(config, registry, &cwd);
    let targets: Vec<(PathBuf, PathBuf, Option<Vec<u8>>)> = if let Some(stdin_path) = &options.stdin
    {
        let mut bytes = Vec::new();
        std::io::stdin()
            .read_to_end(&mut bytes)
            .context("could not read source from stdin")?;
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
    let stdin_source = targets.iter().find_map(|(_, _, bytes)| bytes.clone());

    let config_of = targets
        .iter()
        .map(|(path, _, _)| folders.slot_of_file(path))
        .collect::<Result<Vec<_>>>()?;
    let (mut folder_files, mut folder_configs, mut folder_registries) =
        (Vec::new(), Vec::new(), Vec::new());
    for (file, mut folder, own) in folders.into_configs() {
        folder.pending_cops = options.pending_cops.or(folder.pending_cops);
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
    // Preserve every display path's cop exclusions and reporting. In fix mode,
    // coordinate aliases in one worker so they share one correction pass/write.
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut identities = std::collections::HashMap::new();
    for (index, (path, _, _)) in targets.iter().enumerate() {
        let group = if options.fix {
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
            ..RunReport::default()
        });
    }
    let lint_group = |group: &Vec<usize>| {
        let (read_path, display_path, bytes) = &targets[group[0]];
        let (active, config) = match config_of[group[0]] {
            Some(slot) => (&selections[slot], &folder_configs[slot]),
            None => (&active, config),
        };
        if group.len() == 1 {
            return vec![lint_one_with_fix(
                read_path,
                display_path,
                &shown[group[0]],
                bytes.as_deref(),
                active,
                config,
                passes,
            )];
        }
        // Lint all aliases against the same snapshot, retaining path-specific
        // eligibility. If reading fails, report each alias's own read error.
        let original = read_disk_input(read_path);
        // Every merged edit must be safe under every known loading alias,
        // even an alias excluded for this cop. Use an incompatible path as
        // the snapshot's provenance for all aliases when one is present.
        let load_path = group
            .iter()
            .map(|&index| &targets[index].0)
            .find(|path| SourceFile::path_is_noncanonical(path))
            .unwrap_or(read_path);
        let reports = group
            .iter()
            .map(|&index| {
                let (path, display, _) = &targets[index];
                lint_one_in_mode(
                    if original.is_ok() { load_path } else { path },
                    display,
                    &shown[index],
                    original
                        .as_ref()
                        .ok()
                        .map_or(SourceInput::Disk, |(bytes, metadata)| {
                            SourceInput::DiskSnapshot(bytes, *metadata)
                        }),
                    active,
                    config,
                    CorrectionMode::Collect,
                )
            })
            .collect();
        match original {
            Ok((bytes, metadata)) => correct_files(
                read_path,
                &bytes,
                metadata,
                reports,
                active,
                config,
                passes.expect("alias groups exist only in fix mode"),
            ),
            Err(_) => reports,
        }
    };
    // RuboCop's `considered_failure?` and `offense_displayed?`: a file keeps
    // the offenses shown, and fails the run with one that fails it.
    let correctable = crate::output::correctable_cops(registry, config);
    let fails = |cop: &str, severity: Severity, corrected: bool| {
        options.fail_on_correctable && correctable.contains(cop)
            || !corrected && severity >= config.fail_level
    };
    let displayed = |cop: &str, severity: Severity, corrected: bool| match options.display {
        Display::All => true,
        Display::FailLevel => fails(cop, severity, corrected),
        Display::SafeCorrectable => {
            correctable.contains(cop) && registry.cop(cop).is_some_and(|cop| cop.safe_fixes())
        }
        Display::Correctable => correctable.contains(cop),
    };
    let settle = |report: &mut FileReport| {
        // A syntax error is RuboCop's Lint/Syntax offense, which has no
        // correction.
        if matches!(
            options.display,
            Display::Correctable | Display::SafeCorrectable
        ) {
            report.errors.retain(|error| error.position.is_none());
        }
        let result = &mut report.result;
        result
            .offenses
            .retain(|o| displayed(o.cop, o.severity, false));
        result
            .global_offenses
            .retain(|o| displayed(o.cop, o.severity, false));
        result
            .corrected
            .retain(|(o, _)| displayed(o.cop, o.severity, true));
        (result.offenses.iter().map(|o| (o.cop, o.severity, false)))
            .chain(
                result
                    .global_offenses
                    .iter()
                    .map(|o| (o.cop, o.severity, false)),
            )
            .chain(
                result
                    .corrected
                    .iter()
                    .map(|(o, _)| (o.cop, o.severity, true)),
            )
            .any(|(cop, severity, corrected)| fails(cop, severity, corrected))
    };
    // Each file's report with the index of its config: 0 for the run's,
    // then the folders'.
    let lint_group = |group: &Vec<usize>| {
        let config = config_of[group[0]].map_or(0, |slot| slot + 1);
        lint_group(group)
            .into_iter()
            .map(move |report| (config, report))
    };
    let mut failed = false;
    // `-F`: one file after another, until one fails the run.
    let reports: Vec<(usize, FileReport)> = if options.fail_fast {
        let mut reports = Vec::new();
        for group in &groups {
            let mut group: Vec<_> = lint_group(group).collect();
            let mut stop = false;
            for (_, report) in &mut group {
                stop |= settle(report) || !report.errors.is_empty();
            }
            failed |= stop;
            reports.extend(group);
            if stop {
                break;
            }
        }
        reports
    } else {
        let mut reports: Vec<_> = groups.par_iter().flat_map_iter(lint_group).collect();
        for (_, report) in &mut reports {
            failed |= settle(report);
        }
        reports
    };
    let mut inspected_cops = Vec::new();
    reports.into_iter().for_each(|(config, mut file)| {
        corrections_applied += file.corrections_applied;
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
        target_count: targets.len(),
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
/// by source opt-ins, never across an --only/--except or applicability boundary.
struct CopSelection<'a> {
    enabled: Vec<&'a dyn crate::cops::Cop>,
    disabled: Vec<&'a dyn crate::cops::Cop>,
    // Per cop of `enabled` and `disabled`, whether a path can bar it
    // (`path_gated`). Files skip the path checks of every other cop.
    enabled_gated: Vec<bool>,
    disabled_gated: Vec<bool>,
    // Full configured universe, independent of --only/--except mobilization.
    directive_disabled: Vec<String>,
    // Full registered universe, not just the CLI-selected or Ruby-active set.
    universe: Vec<&'a dyn crate::cops::Cop>,
    universe_facts: Vec<UniverseFact>,
    name_slots: HashMap<&'static str, usize>,
    // The config's extensions' cops, which never run: their facts for the
    // directive cops, and those the config turns off, which a source
    // `disable` finds already disabled.
    extension: Vec<crate::cops::InvestigatedCop>,
    extension_disabled: Vec<&'static str>,
}

struct UniverseFact {
    name: &'static str,
    slot: usize,
    configured_enabled: bool,
    pending_held_back: bool,
    selected: bool,
    gated: bool,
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
        Self::assemble(
            active.to_vec(),
            Vec::new(),
            Self::configured_disabled(&REGISTRY, config),
            universe,
            config,
        )
    }
    fn assemble(
        enabled: Vec<&'a dyn crate::cops::Cop>,
        disabled: Vec<&'a dyn crate::cops::Cop>,
        directive_disabled: Vec<String>,
        universe: Vec<&'a dyn crate::cops::Cop>,
        config: &ResolvedConfig,
    ) -> Self {
        let selected: HashSet<&'static str> = enabled
            .iter()
            .chain(&disabled)
            .map(|cop| cop.name())
            .collect();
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
                    selected: selected.contains(name),
                    gated: path_gated(*cop, config),
                }
            })
            .collect();
        let gated = |cops: &[&dyn crate::cops::Cop]| {
            cops.iter().map(|cop| path_gated(*cop, config)).collect()
        };
        Self {
            enabled_gated: gated(&enabled),
            disabled_gated: gated(&disabled),
            enabled,
            disabled,
            directive_disabled,
            universe,
            universe_facts,
            name_slots,
            extension: Vec::new(),
            extension_disabled: Vec::new(),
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

    fn configured_disabled(registry: &Registry, config: &ResolvedConfig) -> Vec<String> {
        registry
            .cops()
            .iter()
            .filter(|c| !crate::cops::configured_enabled(c.as_ref(), config))
            .map(|c| c.name().to_owned())
            .chain(
                config
                    .extension_cops
                    .cops
                    .iter()
                    .filter(|c| !c.enabled)
                    .map(|c| c.name.to_owned()),
            )
            .collect()
    }
    fn new(
        registry: &'a Registry,
        config: &'a ResolvedConfig,
        only: &[String],
        except: &[String],
    ) -> Self {
        let enabled = select_active(registry, config, only, except);
        // The cops that a source `enable` can still switch on (RuboCop's
        // `cop_opted_in?` among the cops it mobilizes): all of them without
        // `--only`, else those that `--only` names or whose department it
        // names.
        let candidates: Vec<_> = registry
            .cops()
            .iter()
            .map(|c| c.name())
            .filter(|name| {
                let department = name.split('/').next().unwrap_or(name);
                only.is_empty()
                    || only
                        .iter()
                        .any(|entry| entry == name || entry == department)
            })
            .map(str::to_owned)
            .collect();
        let disabled = if candidates.is_empty() {
            Vec::new()
        } else {
            select_active(registry, config, &candidates, except)
                .into_iter()
                .filter(|c| !enabled.iter().any(|e| e.name() == c.name()))
                .collect()
        };
        let directive_disabled = Self::configured_disabled(registry, config);
        let enabled = Self::with_named_fetch_env_var(enabled, config, only);
        let disabled = Self::with_named_fetch_env_var(disabled, config, only);
        let mut selection = Self::assemble(
            enabled,
            disabled,
            directive_disabled,
            registry.cops().iter().map(|c| c.as_ref()).collect(),
            config,
        );
        for cop in &config.extension_cops.cops {
            let selected = (only.is_empty() || only.iter().any(|name| selects(name, cop.name)))
                && !except.iter().any(|name| selects(name, cop.name));
            selection.extension.push(crate::cops::InvestigatedCop {
                name: cop.name,
                configured_enabled: cop.enabled,
                pending_held_back: cop.pending_held_back,
                available: selected,
                investigated: false,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum CorrectionMode {
    None,
    /// Generate corrections without writing; used to merge alias eligibility.
    Collect,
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
        passes.map_or(CorrectionMode::None, CorrectionMode::Apply),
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
    mode: CorrectionMode,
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
    mode: CorrectionMode,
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
    // The same answer for a cop paired with its `path_gated` flag, without
    // the lookups for the many cops that no path can bar.
    let allowed = |(cop, gated): &(&&dyn crate::cops::Cop, &bool)| !**gated || eligible(cop);
    let enabled = || active.enabled.iter().zip(&active.enabled_gated);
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
    let file = if from_disk {
        file.with_read_path(read_path)
    } else {
        file
    };
    let mut result = crate::parser::parse_with_tokens(&file.bytes, file.ruby_version());
    // Retain actual errors AND warnings, with encoding, even on rejected
    // input. Fatal delivery and later warning consumers share this main parse.
    file.record_diagnostics(&result);
    let diagnostics = file.diagnostics();
    if let Some(message) = &diagnostics.buffer_error {
        report.errors.push(LintError {
            path: shown.to_path_buf(),
            position: None,
            message: message.clone(),
        });
    } else {
        let positions = file.line_cols(diagnostics.errors.iter().map(|d| d.range.start));
        for (diagnostic, (line, col)) in diagnostics.errors.iter().zip(positions) {
            report.errors.push(LintError {
                path: shown.to_path_buf(),
                position: Some((line, col)),
                message: format!("syntax error on line {line}: {}", diagnostic.message),
            });
        }
    }
    if !report.errors.is_empty() {
        // Only the bounded fatal lifecycle may inspect this snapshot. No
        // directives/recovered AST, ordinary cop hook or correction is reached.
        // Selection filters the named presentation, NEVER mandatory rejection.
        for (&cop, _) in enabled()
            .filter(allowed)
            .filter(|(c, _)| c.wants_fatal_diagnostics())
        {
            let mut findings = Vec::new();
            match catch(|| cop.check_fatal(&file, &mut findings)) {
                Ok(()) if !findings.is_empty() => {
                    report.errors = findings
                        .into_iter()
                        .map(|finding| {
                            let position = finding.range.map(|range| file.line_col(range.start));
                            let message = if let Some((line, _)) = position {
                                format!(
                                    "syntax error on line {line}: {} ({})",
                                    finding.message,
                                    cop.name()
                                )
                            } else {
                                format!("{} ({})", finding.message, cop.name())
                            };
                            LintError {
                                path: shown.to_path_buf(),
                                position,
                                message,
                            }
                        })
                        .collect();
                }
                Ok(()) => {}
                Err(panic) => report.internal_errors.push(InternalError {
                    path: shown.to_path_buf(),
                    cop: Some(cop.name()),
                    position: None,
                    panic,
                }),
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
    file.record_directive_disabled(&active.directive_disabled);
    file.record_extension_cops(config.extension_cops.clone());
    let disabled: Vec<_> = active
        .disabled
        .iter()
        .map(|c| c.name())
        .chain(active.extension_disabled.iter().copied())
        .collect();
    let directives = file.directives_with_disabled(&result, &disabled);
    let running: Vec<_> = enabled()
        .chain(
            active
                .disabled
                .iter()
                .zip(&active.disabled_gated)
                .filter(|(c, _)| directives.opts_in(c.name())),
        )
        .filter(allowed)
        .map(|(&cop, _)| cop)
        .collect();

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

    if running.iter().any(|cop| cop.wants_post_investigation()) {
        let mut investigated_slots = vec![false; active.universe.len()];
        for cop in &running {
            if let Some(&slot) = active.name_slots.get(cop.name()) {
                investigated_slots[slot] = true;
            }
        }
        let cops: Vec<_> = active
            .universe
            .iter()
            .zip(&active.universe_facts)
            .map(|(cop, fact)| {
                let investigated = investigated_slots[fact.slot];
                crate::cops::InvestigatedCop {
                    name: fact.name,
                    configured_enabled: fact.configured_enabled,
                    pending_held_back: fact.pending_held_back,
                    available: fact.selected && (!fact.gated || eligible(cop)),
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
                        investigated: cop.investigated || directives.opts_in(cop.name),
                        ..cop
                    }),
            )
            .collect();
        let cx = crate::cops::PostInvestigation {
            raw_offenses: &offenses,
            raw_global_offenses: &globals,
            directives,
            cops: &cops,
            corrections_requested: mode != CorrectionMode::None,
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
    offenses.retain(|offense| {
        directives.is_enabled_for_lines(offense.cop, offense.line, offense.end_line)
    });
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
    offenses.sort_by(|a, b| {
        (a.line, a.col, a.cop, a.message.as_str()).cmp(&(b.line, b.col, b.cop, b.message.as_str()))
    });
    // As in RuboCop, an enabled offense's correction applies in full, even
    // where it reaches lines on which its cop is disabled.
    // Per-pass precedence of upstream-incompatible companions
    // (`Cop::autocorrect_deferred_to`): only companions' surviving edits defer.
    // A companion's unsafe edits count only when `-A` applies them.
    let applies = |name: &str| {
        running.iter().any(|cop| {
            cop.name() == name
                && (config.safe_autocorrect(*cop)
                    || matches!(mode, CorrectionMode::Apply(p) if p.unsafe_fixes)
                        && (cop.safe_fixes() || cop.unsafe_fixes()))
        })
    };
    let deferring: Vec<&str> = running
        .iter()
        .filter(|cop| {
            cop.autocorrect_deferred_to().iter().any(|peer| {
                applies(peer)
                    && offenses
                        .iter()
                        .any(|o| o.cop == *peer && o.correction.is_some())
            })
        })
        .map(|cop| cop.name())
        .collect();
    if !deferring.is_empty() {
        for offense in &mut offenses {
            if deferring.contains(&offense.cop) {
                offense.correction = None;
            }
        }
    }
    report.result.offenses = offenses;
    let CorrectionMode::Apply(passes) = mode else {
        return report;
    };
    correct_files(
        read_path,
        &file.bytes,
        metadata,
        vec![report],
        active,
        config,
        passes,
    )
    .pop()
    .unwrap()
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

/// Merge eligible corrections across aliases, repeat passes in memory until a
/// pass changes nothing, write once, and retain a separate post-fix report for
/// each display path. When a pass fails validation, the edits of the cops
/// that broke it are withheld for the rest of the file, with an error, and
/// the pass is retried without them. Passes stop with an error when one
/// restores an earlier version of the file or the built-in limit is reached;
/// an explicit `--fix-passes` limit stops without an error.
fn correct_files(
    read_path: &Path,
    original: &[u8],
    metadata: Option<SuppliedInputMetadata>,
    mut reports: Vec<FileReport>,
    active: &CopSelection<'_>,
    config: &ResolvedConfig,
    passes: Passes,
) -> Vec<FileReport> {
    // A known opaque loading alias or disk destination vetoes source writes.
    // Input eligibility still follows supplied names, not canonical targets;
    // resolving the destination here is solely a conservative no-write guard.
    if crate::discovery::is_filename_only(read_path)
        || fs::canonicalize(read_path).is_ok_and(|path| crate::discovery::is_filename_only(&path))
        || reports
            .iter()
            .any(|report| crate::discovery::is_filename_only(&report.result.path))
        || reports
            .iter()
            .any(|report| !report.errors.is_empty() || !report.internal_errors.is_empty())
    {
        return reports;
    }
    let shown = reports[0].result.shown.clone();
    let max_passes = passes.max;
    let mut seen = HashSet::from([content_key(original)]);
    let mut accepted: Option<(Vec<u8>, Vec<FileReport>)> = None;
    let mut total = 0;
    let mut done = 0;
    let mut stopped = None;
    // Cops whose edits made a pass fail validation: their corrections are
    // withheld for the rest of the file, and the other cops' still apply.
    let mut withheld: Vec<&'static str> = Vec::new();
    let mut withheld_panics = Vec::new();
    // The config warnings of every pass, as RuboCop warns in each.
    let mut warnings: Vec<String> = Vec::new();
    let mut warn = |reports: &[FileReport]| {
        for warning in reports.iter().flat_map(|report| &report.warnings) {
            if !warnings.contains(warning) {
                warnings.push(warning.clone());
            }
        }
    };
    warn(&reports);
    // The offenses that passes corrected, with their lines.
    let mut fixed: Vec<(Offense, String)> = Vec::new();
    let invalid = |reports: &[FileReport]| {
        reports
            .iter()
            .any(|report| !report.errors.is_empty() || !report.internal_errors.is_empty())
    };
    loop {
        let (source, pending) = accepted
            .as_ref()
            .map_or((original, &reports), |(bytes, pending)| {
                (bytes.as_slice(), pending)
            });
        let safe: Vec<_> = pending
            .iter()
            .flat_map(|report| &report.result.offenses)
            .filter(|offense| {
                !withheld.contains(&offense.cop)
                    && active.enabled.iter().chain(&active.disabled).any(|cop| {
                        cop.name() == offense.cop
                            && (config.safe_autocorrect(*cop)
                                || passes.unsafe_fixes && (cop.safe_fixes() || cop.unsafe_fixes()))
                    })
            })
            .cloned()
            .collect();
        let applied = match crate::corrections::apply(source, &safe) {
            Ok(applied) => applied,
            Err(error) => {
                stopped = Some(format!("could not apply corrections: {error}"));
                break;
            }
        };
        if applied.count == 0 {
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
        let relint_mode = if passes.explicit && done + 1 == max_passes {
            CorrectionMode::None
        } else {
            CorrectionMode::Collect
        };
        if max_passes > 1 && !seen.insert(content_key(&bytes)) {
            stopped = Some(
                "corrections restored an earlier version of the file; later passes were skipped"
                    .into(),
            );
            break;
        }
        // Re-lint each display path once per pass to validate the new Ruby and
        // report current positions (including unsafe, unfixable and deferred edits).
        let relint = |bytes: &[u8]| -> Vec<FileReport> {
            pending
                .iter()
                .map(|report| {
                    lint_one_in_mode(
                        read_path,
                        &report.result.path,
                        &report.result.shown,
                        SourceInput::DiskSnapshot(bytes, metadata),
                        active,
                        config,
                        relint_mode,
                    )
                })
                .collect()
        };
        let mut next = relint(&bytes);
        if invalid(&next) {
            // `safe` has no withheld cop, so each round withholds new ones.
            let breaking = breaking_cops(source, &safe, |bytes| invalid(&relint(bytes)));
            if breaking.is_empty() {
                stopped = Some("corrections failed validation".into());
                break;
            }
            withheld.extend(breaking);
            for report in &mut next {
                withheld_panics.append(&mut report.internal_errors);
            }
            continue;
        }
        total += applied.count;
        done += 1;
        warn(&next);
        // RuboCop's offense is corrected when its cop corrects it, even where
        // its edits clash with those of a cop before it in RuboCop's
        // registry, and is listed again when it comes back. RuboCop's edits
        // are mostly narrower than rustocop's single ranges, and clash where
        // rustocop's do not: an edit that lost here is corrected in a later
        // pass if its cop reports it again. But a cop that RuboCop corrects
        // by replacing the whole node clashes in RuboCop too: an edit that
        // lost to one before it in the registry, or a deletion that it
        // swallows, is corrected in this pass when no edit of a cop before
        // it clashes with it, and so is such a cop's edit that lost to an
        // insertion of a cop before it. An edit that another cop made too
        // was made.
        let lines: Vec<&[u8]> = source.split(|&b| b == b'\n').collect();
        let applied_set: HashSet<usize> = applied.applied.iter().copied().collect();
        let applied_edits: Vec<(&str, &Correction)> = (applied.applied.iter())
            .filter_map(|&index| Some((safe[index].cop, safe[index].correction.as_ref()?)))
            .collect();
        let made: HashSet<(usize, usize, &str)> = (applied_edits.iter())
            .map(|(_, edit)| (edit.range.start, edit.range.end, edit.replacement.as_str()))
            .collect();
        // Whether an edit inserts text, rather than delete it or only take
        // out spaces, as RuboCop's dedenting `AlignmentCorrector` does.
        let inserts = |edit: &Correction| {
            let (old, new) = (&source[edit.range.clone()], edit.replacement.as_bytes());
            if new.is_empty() || new.len() >= old.len() {
                return !new.is_empty();
            }
            let mut kept = 0;
            for &b in old {
                if new.get(kept) == Some(&b) {
                    kept += 1;
                } else if b != b' ' && b != b'\t' {
                    return true;
                }
            }
            kept != new.len()
        };
        let applied_inserts: Vec<bool> = applied_edits
            .iter()
            .map(|(_, edit)| inserts(edit))
            .collect();
        let lost_edits: Vec<(&str, &Correction)> = (safe.iter().enumerate())
            .filter(|(index, _)| !applied_set.contains(index))
            .filter_map(|(_, offense)| Some((offense.cop, offense.correction.as_ref()?)))
            .filter(|(_, edit)| inserts(edit))
            .collect();
        // Whether RuboCop keeps the whole-node edit at `index`, once each.
        let survived: Vec<std::cell::OnceCell<bool>> = applied_edits
            .iter()
            .map(|_| std::cell::OnceCell::new())
            .collect();
        let survives = |index: usize| {
            *survived[index].get_or_init(|| {
                let (won_cop, won) = applied_edits[index];
                let rank = registry_rank(won_cop);
                !lost_edits.iter().any(|(cop, edit)| {
                    overlap(&won.range, &edit.range) && registry_rank(cop) < rank
                })
            })
        };
        let wins_in_rubocop = |cop: &str, edit: &Correction| {
            if made.contains(&(edit.range.start, edit.range.end, edit.replacement.as_str())) {
                return false;
            }
            let from = applied_edits
                .partition_point(|(_, won)| won.range.start <= edit.range.start)
                .saturating_sub(1);
            let replaces_node = REPLACE_NODE.contains(&cop);
            let deletes = !inserts(edit);
            let rank = registry_rank(cop);
            (from..applied_edits.len())
                .take_while(|&index| applied_edits[index].1.range.start <= edit.range.end)
                .filter(|&index| overlap(&applied_edits[index].1.range, &edit.range))
                .all(|index| {
                    let (won_cop, _) = applied_edits[index];
                    let before = registry_rank(won_cop) < rank;
                    !(replaces_node && before && applied_inserts[index])
                        && !(REPLACE_NODE.contains(&won_cop)
                            && (before || deletes)
                            && survives(index))
                })
        };
        // The lines that the applied edits before an offset add.
        let newlines = |bytes: &[u8]| bytes.iter().filter(|&&b| b == b'\n').count() as i64;
        let mut added = vec![0];
        for (_, edit) in &applied_edits {
            let more =
                newlines(edit.replacement.as_bytes()) - newlines(&source[edit.range.clone()]);
            added.push(added.last().copied().unwrap_or(0) + more);
        }
        let again: HashSet<(&str, &str, i64)> = (next.iter())
            .flat_map(|report| &report.result.offenses)
            .map(|o| (o.cop, o.message.as_str(), i64::from(o.line)))
            .collect();
        let line_starts: Vec<usize> = std::iter::once(0)
            .chain(memchr::memchr_iter(b'\n', source).map(|at| at + 1))
            .collect();
        // The offense on its line as the edits moved it, which an applied
        // edit around it may have moved by up to the lines it adds or takes.
        let reported_again = |offense: &Offense, edit: &Correction| {
            let at =
                (line_starts.get(offense.line as usize - 1)).map_or(edit.range.start, |&start| {
                    // The column counts characters.
                    let line = &source[start..];
                    let chars = line
                        .iter()
                        .enumerate()
                        .filter(|(_, b)| (**b & 0xC0) != 0x80);
                    (chars.map(|(at, _)| start + at))
                        .nth(offense.col as usize - 1)
                        .unwrap_or(source.len())
                });
            let before = applied_edits.partition_point(|(_, won)| won.range.end <= at);
            let line = i64::from(offense.line) + added[before];
            let moved = applied_edits
                .get(before)
                .filter(|(_, won)| won.range.start <= at && at < won.range.end)
                .map_or(0, |_| added[before + 1] - added[before]);
            (line + moved.min(0)..=line + moved.max(0))
                .any(|line| again.contains(&(offense.cop, offense.message.as_str(), line)))
        };
        let deferred = |offense: &Offense, edit: &Correction| {
            wins_in_rubocop(offense.cop, edit) && reported_again(offense, edit)
        };
        fixed.extend(
            safe.iter()
                .enumerate()
                .filter(|(index, offense)| {
                    offense
                        .correction
                        .as_ref()
                        .is_some_and(|edit| applied_set.contains(index) || !deferred(offense, edit))
                })
                .map(|(_, offense)| {
                    let line = lines
                        .get(offense.line as usize - 1)
                        .copied()
                        .unwrap_or_default();
                    let line = line.strip_suffix(b"\r").unwrap_or(line);
                    (offense.clone(), String::from_utf8_lossy(line).into_owned())
                }),
        );
        accepted = Some((bytes, next));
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
        reports[0]
            .errors
            .extend(withheld.into_iter().chain(stopped));
        reports[0].internal_errors.append(&mut withheld_panics);
        return reports;
    };
    if let Err(error) = write_corrected(read_path, original, &bytes) {
        reports[0].errors.push(LintError {
            path: shown,
            position: None,
            message: format!("could not write corrections: {error:#}"),
        });
        return reports;
    }
    corrected[0].corrections_applied = total;
    corrected[0].result.corrected = fixed;
    corrected[0]
        .errors
        .extend(withheld.into_iter().chain(stopped));
    corrected[0].internal_errors.append(&mut withheld_panics);
    corrected[0].warnings = warnings;
    corrected
}

/// Cops whose RuboCop correction replaces a whole node, and so clashes
/// with any edit inside it.
const REPLACE_NODE: &[&str] = &[
    "Layout/HeredocIndentation",
    "Style/ConditionalAssignment",
    "Style/EmptyMethod",
    "Style/IfUnlessModifier",
    "Style/IfWithSemicolon",
    "Style/MultilineIfModifier",
    "Style/MultilineTernaryOperator",
    "Style/NegatedIfElseCondition",
    "Style/OneLineConditional",
    "Style/RedundantCondition",
    "Style/SingleLineMethods",
    "Style/WhileUntilModifier",
];

/// Whether two edits clash, as [`crate::corrections::apply`] decides.
fn overlap(a: &std::ops::Range<usize>, b: &std::ops::Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
        || (a.start == b.end || b.start == a.end) && (a.is_empty() || b.is_empty())
}

/// The cop's place in RuboCop's registry, the order in which RuboCop
/// merges the cops' corrections.
fn registry_rank(cop: &str) -> usize {
    static RANKS: std::sync::LazyLock<HashMap<&'static str, usize>> =
        std::sync::LazyLock::new(|| {
            (crate::source::registry_order::REGISTRY_ORDER.iter())
                .enumerate()
                .map(|(rank, name)| (*name, rank))
                .collect()
        });
    RANKS.get(cop).copied().unwrap_or(usize::MAX)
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
        let valid = crate::corrections::apply(source, &trial)
            .is_ok_and(|applied| !invalid(&lf_line_endings(applied.bytes)));
        if valid {
            passed.push(cop);
        } else {
            breaking.push(cop);
        }
    }
    breaking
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

/// Write a corrected file through [`replace_file`]. Lock files and files
/// without any write bit are refused, even for root.
fn write_corrected(path: &Path, original: &[u8], corrected: &[u8]) -> Result<()> {
    anyhow::ensure!(
        !crate::discovery::is_filename_only(&fs::canonicalize(path)?),
        "opaque gem lock files cannot be source-corrected"
    );
    anyhow::ensure!(
        !fs::metadata(path)?.permissions().readonly(),
        "file is read-only"
    );
    replace_file(path, original, corrected)
}

/// Overwrite the file at `path`, which must still hold `expected`, with `new`
/// in place, as RuboCop's `File.open(path, 'w')` does: the inode stays, and
/// with it the mode, owner, hard links and extended attributes, and a symlink
/// is written through. A file this user may not write is refused.
pub fn replace_file(path: &Path, expected: &[u8], new: &[u8]) -> Result<()> {
    use std::io::{Seek, Write};

    let mut file = fs::OpenOptions::new().read(true).write(true).open(path)?;
    let mut current = Vec::with_capacity(expected.len());
    file.read_to_end(&mut current)?;
    anyhow::ensure!(
        current == expected,
        "file changed during the run; not overwritten"
    );
    // Not atomic, as in RuboCop: a failed write leaves a partial file.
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
    let report = lint_one_in_mode(
        Path::new("test.rb"),
        Path::new("test.rb"),
        Path::new("test.rb"),
        SourceInput::Memory(source.as_bytes()),
        &CopSelection::explicit(active, config),
        config,
        CorrectionMode::Collect,
    );
    assert!(report.internal_errors.is_empty(), "{source:?}");
    assert!(report.errors.is_empty(), "{source:?}: {:?}", report.errors);
    report.result.offenses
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
    report.result.offenses
}

#[cfg(test)]
fn lint_str_in_mode(
    active: &[&dyn crate::cops::Cop],
    source: &str,
    mode: CorrectionMode,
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
    mode: CorrectionMode,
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
    report.result.offenses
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
        assert!(!report.errors.is_empty());
        assert!(
            report
                .errors
                .iter()
                .all(|error| error.message.starts_with("syntax error"))
        );
        assert!(report.result.offenses.is_empty());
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
        assert!(!report.errors.is_empty());
        assert!(report.errors[0].message.contains("syntax error"));
        assert_eq!(report.offense_count(), 0);
        assert!(report.has_errors());
    }

    #[test]
    fn syntax_errors_carry_their_position() {
        let report = run_files(&Registry::new(), &[("x.rb", "x = 1\nfoo(1, ]\n")]);
        // Prism reports several diagnostics, all at the stray `]`.
        assert!(!report.errors.is_empty());
        for error in &report.errors {
            assert_eq!(error.position, Some((2, 8)), "{error:?}");
            assert!(
                error.message.starts_with("syntax error on line 2: "),
                "{error:?}"
            );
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
            assert!(!report.errors.is_empty(), "{source:?}");
            for error in &report.errors {
                assert_eq!(error.position, Some((2, col + 7)), "{source:?}: {error:?}");
                assert!(error.message.starts_with("syntax error on line 2: "));
            }
        }
    }

    #[test]
    fn utf8_bom_does_not_shift_offense_columns() {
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
                        expected.col,
                        &expected.message
                    ),
                    "{source:?}"
                );
            }
        }
    }

    #[test]
    fn utf8_bom_does_not_shift_syntax_error_columns() {
        for (source, col) in [("foo(1, ]\n", 8), ("é = 1; foo(1, ]\n", 15)] {
            let registry = Registry::new();
            let plain = run_files(&registry, &[("x.rb", source)]);
            let bom = run_files(&registry, &[("x.rb", &format!("\u{feff}{source}"))]);
            assert!(!plain.errors.is_empty());
            assert_eq!(bom.errors.len(), plain.errors.len());
            for (actual, expected) in bom.errors.iter().zip(&plain.errors) {
                assert_eq!(expected.position, Some((1, col)));
                assert_eq!(actual.position, expected.position, "{source:?}");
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
        assert!(report.errors[0].message.contains("syntax error"));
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
