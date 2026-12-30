//! Config loading, discovery, strict validation, and resolution.
//!
//! Design decisions (see docs/configuration.md):
//! - A `rustocop.toml`, else a `.rubocop.yml` read as RuboCop reads it
//!   ([`rubocop`]); without either, RuboCop's defaults.
//! - `rustocop.toml` is discovered by walking up from the current directory
//!   to the git root, first hit wins.
//! - Strict: unknown keys, unknown cops/departments, or invalid settings fail
//!   the run instead of being silently ignored.
//! - Per-cop and per-department `enabled`, per-cop and global `exclude`
//!   globs, per-cop `include` globs and `autocorrect`, the top-level
//!   `new_cops`, and for each cop the settings that it declares
//!   (`Cop::settings`), such as `max` for `Layout/LineLength`.

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, bail};
use globset::{GlobBuilder, GlobMatcher};
use serde::Deserialize;

pub mod path_match;
pub mod patterns;
pub mod rubocop;
pub(crate) mod ruby_version;
pub(crate) mod target_ruby;
pub mod yaml;

use self::patterns::Patterns;
use crate::{
    cops::{
        Cop, Registry,
        policy::{DEFAULT_RUBY_VERSION, RubyVersion},
        settings::{Value, Values},
    },
    offense::{Department, Severity},
};

/// The config file name.
pub const CONFIG_FILE_NAME: &str = "rustocop.toml";

/// RuboCop's default `AllCops: Exclude`, relative to the current directory,
/// which a `rustocop.toml`'s `exclude` adds to.
pub const BUILTIN_EXCLUDES: &[&str] =
    &["node_modules/**/*", "tmp/**/*", "vendor/**/*", ".git/**/*"];

/// The raw, deserialized config file.
#[derive(Deserialize, Debug, Default)]
#[serde(deny_unknown_fields, default)]
pub struct RawConfig {
    /// The Ruby version the code runs on, as `"3.4"` or `"4.0"`.
    pub ruby_version: Option<String>,
    /// RuboCop's `AllCops: NewCops`: whether the cops RuboCop has pending
    /// run, `"enable"`, or not, `"disable"` or `"pending"`.
    pub new_cops: Option<String>,
    /// Glob patterns for paths to skip, relative to the config file, besides
    /// RuboCop's default ones.
    pub exclude: Vec<String>,
    /// RuboCop's `plugins`: the plugins whose cops run, of those rustocop
    /// has (`rubocop-performance`).
    pub plugins: Vec<String>,
    /// RuboCop's `AllCops: ActiveSupportExtensionsEnabled`: the cops that
    /// know Active Support's methods (`many?`, `present?`, `squish`, …)
    /// treat them as they treat Ruby's.
    pub active_support_extensions: bool,
    /// RuboCop's `AllCops: StringLiteralsFrozenByDefault`: whether a string
    /// literal of a file without a `frozen_string_literal` comment is frozen.
    pub string_literals_frozen_by_default: Option<bool>,
    /// Per-cop or per-department settings, keyed by full cop name (`Lint/Debugger`)
    /// or department name (`Style`).
    pub cops: BTreeMap<String, RawCopSettings>,
}

/// Settings for a single cop or a whole department.
#[derive(Deserialize, Debug, Default)]
#[serde(default)]
pub struct RawCopSettings {
    /// Whether the cop(s) run at all.
    pub enabled: Option<bool>,
    /// Glob patterns for paths this cop should skip (not valid for departments).
    /// Preserve presence so even an explicitly empty department setting is rejected.
    pub exclude: Option<Vec<String>>,
    /// Glob patterns for the only paths this cop checks, RuboCop's `Include`
    /// of a cop (not valid for departments).
    pub include: Option<Vec<String>>,
    /// RuboCop's `AutoCorrect` of a cop: `false` reports its offenses without
    /// corrections (not valid for departments).
    pub autocorrect: Option<bool>,
    /// Every other key: the cop's own settings, such as `max`. A key is
    /// valid when the cop declares it (`Cop::settings`), which `resolve`
    /// checks.
    #[serde(flatten)]
    pub settings: BTreeMap<String, toml::Value>,
}

/// The validated, run-ready config.
#[derive(Debug)]
pub struct ResolvedConfig {
    /// The directory the config file lives in (or the cwd when there is no
    /// config file). Glob patterns are matched against paths relative to it.
    pub root: PathBuf,
    /// The Ruby version the run targets: the parser grammar and the cops that apply.
    pub ruby_version: RubyVersion,
    /// Whether the cops RuboCop has pending run (`new_cops`); false without
    /// the key, as in RuboCop. `ResolvedConfig::default()`, the seam of the
    /// cop tests, runs them.
    pub new_cops: bool,
    /// Where `ruby_version` comes from.
    pub ruby_version_source: RubyVersionSource,
    /// The paths to skip: RuboCop's `AllCops: Exclude`.
    pub global_excludes: Patterns,
    /// The files that a folder yields besides Ruby files, RuboCop's
    /// `AllCops: Include`, when a `.rubocop.yml` changes it.
    pub include: Option<Patterns>,
    /// The current directory, which RuboCop resolves some paths against.
    pub cwd: PathBuf,
    /// Warnings about the config, to print before the run.
    pub warnings: Vec<String>,
    /// The `.rubocop.yml` that the config is read from, if it is one.
    pub rubocop_file: Option<PathBuf>,
    /// Whether the files of a folder with a `.rubocop.yml` of its own run
    /// with that, as in RuboCop: true for a config that is found, false for
    /// `--config` and `rustocop.toml`.
    pub per_folder: bool,
    /// Settings keyed by full cop name or department name.
    pub cop_settings: BTreeMap<String, CopSettings>,
    /// The values of the settings that cops declare, keyed by cop name.
    pub settings: BTreeMap<String, Values>,
    /// The cops `settings` configure, built with their values, keyed by
    /// cop name. `cops::select_active` runs these instead of the
    /// registry's.
    pub configured: BTreeMap<String, Box<dyn Cop>>,
    /// Style/HashLookupMethod as it runs when `--only` names
    /// Style/FetchEnvVar: RuboCop asks `registry.enabled?`, which counts a cop
    /// named in `--only` as running. The pipeline's cop selection uses it.
    /// `None` when that changes nothing.
    pub hash_lookup_with_fetch_env_var: Option<Box<dyn Cop>>,
    /// The cops of the extensions the `.rubocop.yml` loads, for directives.
    pub extension_cops: Arc<ExtensionCops>,
    /// The plugins the config loads that rustocop has cops of.
    pub plugins: Vec<String>,
    /// The lowest severity that fails the run: `AllCops: FailLevel`.
    pub fail_level: Severity,
    /// `AllCops: ActiveSupportExtensionsEnabled`.
    pub active_support_extensions: bool,
    /// `AllCops: StringLiteralsFrozenByDefault`, when set.
    pub string_literals_frozen_by_default: Option<bool>,
    /// RuboCop's error for a target Ruby that its parser engine does not
    /// parse, which it raises when it parses a Ruby file.
    pub parser_error: Option<String>,
    /// `AllCops: DefaultFormatter`: the format of a run without `--format`.
    pub default_formatter: crate::output::Format,
    /// `AllCops: DisplayCopNames`: messages start with the cop's name.
    pub display_cop_names: bool,
    /// `AllCops: ExtraDetails`: messages end with the cop's `Details`.
    pub extra_details: bool,
    /// `AllCops: DisplayStyleGuide`: messages end with the cop's URLs.
    pub display_style_guide: bool,
    /// `--enable-pending-cops` (`true`) or `--disable-pending-cops`: whether
    /// the cops RuboCop has pending run, whatever the config says.
    pub pending_cops: Option<bool>,
    /// `--editor-mode`: the cops whose `AutoCorrect` is `contextual` do not
    /// correct.
    pub editor_mode: bool,
    /// `--safe`: the cops that RuboCop marks unsafe are off, but for those
    /// that `--only` names.
    pub safe_cops: bool,
}

/// The cops that the extensions a `.rubocop.yml` loads (`plugins`,
/// `require`) add to RuboCop's registry, which rustocop does not have. A
/// directive may name them: they are not unknown cops.
#[derive(Debug, Default)]
pub struct ExtensionCops {
    /// From the extensions' default configs, in their order.
    pub cops: Vec<ExtensionCop>,
    /// rustocop's cops, then `cops` and, with `open`, the others that the
    /// config has a section for: RuboCop's registry for the config.
    pub names: Vec<&'static str>,
    /// Whether an extension's cops could not be listed: its gem was not
    /// found, or it is a local file. Then a name outside rustocop's
    /// departments may be one of them.
    pub open: bool,
    /// `names` for the lookups of directives, built once.
    pub(crate) index: std::sync::OnceLock<crate::directives::names::CopIndex>,
}

/// A cop of [`ExtensionCops`].
#[derive(Debug, Clone, Copy)]
pub struct ExtensionCop {
    pub name: &'static str,
    /// Whether RuboCop runs it (`Registry#enabled?`).
    pub enabled: bool,
    /// Pending, and not run without `NewCops: enable`.
    pub pending_held_back: bool,
}

impl ExtensionCops {
    /// Whether `name`, which names no cop of the registry, may name a cop of
    /// an extension whose cops are unknown: its department is not one of
    /// rustocop's, or the config has a section for it.
    pub fn may_name(&self, name: &str) -> bool {
        let department = name.split('/').next().unwrap_or(name);
        self.open
            && (crate::offense::Department::parse(department).is_none()
                || self.names.contains(&name))
    }

    /// `names` for the lookups of directives.
    pub(crate) fn cop_index(&self) -> &crate::directives::names::CopIndex {
        use crate::directives::names::CopIndex;
        if self.names.is_empty() {
            CopIndex::own()
        } else {
            (self.index).get_or_init(|| CopIndex::new(&self.names))
        }
    }
}

/// RuboCop's `ConfigStore`: the config of each folder of a run, the run's
/// own unless another applies to the folder (its own `.rubocop.yml`, or
/// RuboCop's defaults when none does), each loaded once.
pub struct FolderConfigs<'a> {
    run: &'a ResolvedConfig,
    registry: &'a Registry,
    cwd: PathBuf,
    /// The slot in `configs` of each folder asked about, by expanded path.
    by_dir: HashMap<PathBuf, Option<usize>>,
    /// The slot in `configs` of each `.rubocop.yml` loaded.
    by_file: HashMap<PathBuf, usize>,
    /// The configs of the folders that have their own, with their files,
    /// and the registry of one that loads a plugin the run does not.
    configs: Vec<(PathBuf, ResolvedConfig, Option<Registry>)>,
}

impl<'a> FolderConfigs<'a> {
    /// The folder configs of a run with the config `run` in `cwd`.
    pub fn new(run: &'a ResolvedConfig, registry: &'a Registry, cwd: &Path) -> Self {
        FolderConfigs {
            run,
            registry,
            cwd: cwd.to_path_buf(),
            by_dir: HashMap::new(),
            by_file: HashMap::new(),
            configs: Vec::new(),
        }
    }

    /// RuboCop's `ConfigStore#for_dir`: the slot of the config that the
    /// files of the folder `dir` run with, `None` for the run's.
    pub fn slot(&mut self, dir: &Path) -> Result<Option<usize>> {
        if !self.run.per_folder {
            return Ok(None);
        }
        let dir = PathBuf::from(path_match::expand_path(&dir.to_string_lossy(), &self.cwd));
        if let Some(&slot) = self.by_dir.get(&dir) {
            return Ok(slot);
        }
        // RuboCop's `ConfigFinder.find_config_path`: the nearest config, or
        // RuboCop's defaults, the empty path here, when there is none.
        let file = rubocop::find(&dir, &self.cwd);
        let slot = if file == self.run.rubocop_file {
            None
        } else {
            let key = file.clone().unwrap_or_default();
            Some(match self.by_file.get(&key) {
                Some(&slot) => slot,
                None => {
                    let (config, registry) = match &file {
                        Some(file) => self.load(file)?,
                        None => (ResolvedConfig::defaults(self.registry)?, None),
                    };
                    self.by_file.insert(key.clone(), self.configs.len());
                    self.configs.push((key, config, registry));
                    self.configs.len() - 1
                }
            })
        };
        self.by_dir.insert(dir, slot);
        Ok(slot)
    }

    /// RuboCop's `ConfigStore#for_file`: the slot of the config that the
    /// file `path` runs with, `None` for the run's.
    pub fn slot_of_file(&mut self, path: &Path) -> Result<Option<usize>> {
        if !self.run.per_folder {
            return Ok(None);
        }
        let path = PathBuf::from(path_match::expand_path(&path.to_string_lossy(), &self.cwd));
        self.slot(path.parent().unwrap_or(&path))
    }

    /// The config of the `.rubocop.yml` at `file`, with a registry of its
    /// own when it loads a plugin the run does not: RuboCop's registry then
    /// gains the plugin's cops, which only the configs that load it enable.
    fn load(&self, file: &Path) -> Result<(ResolvedConfig, Option<Registry>)> {
        let loaded = rubocop::load(file, &self.cwd, self.registry, true)?;
        let run = self.registry.plugins();
        let registry = loaded
            .plugins
            .iter()
            .any(|p| !run.contains(&p.as_str()))
            .then(|| {
                let mut plugins: Vec<&str> = run.to_vec();
                plugins.extend(loaded.plugins.iter().map(String::as_str));
                Registry::with_plugins(&plugins)
            });
        let config =
            ResolvedConfig::from_loaded(loaded, registry.as_ref().unwrap_or(self.registry), true)?;
        Ok((config, registry))
    }

    /// The config of `slot`.
    pub fn get(&self, slot: Option<usize>) -> &ResolvedConfig {
        slot.map_or(self.run, |slot| &self.configs[slot].1)
    }

    /// The configs of the folders that have their own, with the
    /// `.rubocop.yml` each is read from and its own registry, by slot.
    pub fn into_configs(self) -> Vec<(PathBuf, ResolvedConfig, Option<Registry>)> {
        self.configs
    }
}

/// Where the Ruby version of a run comes from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum RubyVersionSource {
    /// No file declares a version.
    #[default]
    Default,
    /// `ruby_version = "declared"` in this config file.
    Config { path: PathBuf, declared: String },
    /// `TargetRubyVersion` in this `.rubocop.yml`.
    RubocopConfig { path: PathBuf, declared: String },
    /// The target that RuboCop finds for a `.rubocop.yml` without
    /// `TargetRubyVersion`: `declared`, in `source` (RuboCop's name of it).
    RubocopTarget { source: String, declared: String },
}

/// Validated settings for a cop or department.
#[derive(Debug, Default)]
pub struct CopSettings {
    /// Explicit enable/disable override, if set.
    pub enabled: Option<bool>,
    /// `Enabled: pending` of a `.rubocop.yml`: the cop runs as one that
    /// RuboCop has pending, with `new_cops`.
    pub pending: bool,
    /// Whether a pending cop runs, when the `.rubocop.yml` decides it for the
    /// cop (`NewCops` of its department, or a version); else `new_cops`.
    pub new_cops: Option<bool>,
    /// Exclude patterns for this cop (always empty for department settings).
    pub excludes: Patterns,
    /// Whether `excludes` replaces the paths the cop is fixed to skip, as a
    /// `.rubocop.yml`'s `Exclude` replaces RuboCop's default one.
    pub excludes_replace_pinned: bool,
    /// Include patterns for this cop, which replace those of its pinned path
    /// policy; `None` when the config sets none.
    pub includes: Option<Patterns>,
    /// `autocorrect = false`: the cop's offenses carry no corrections.
    pub autocorrect_disabled: bool,
    /// Whether the cop's `AutoCorrect` is `contextual`, when a `.rubocop.yml`
    /// decides it.
    pub autocorrect_contextual: Option<bool>,
    /// The `Severity` of the cop's offenses, when a `.rubocop.yml` sets one
    /// for the cop or its department.
    pub severity: Option<Severity>,
    /// RuboCop's warning for a `Severity` that is not one, printed when the
    /// cop reports an offense.
    pub severity_warning: Option<String>,
    /// RuboCop's `safe_autocorrect?` (`Safe` and `SafeAutoCorrect`) when a
    /// `.rubocop.yml` decides it: whether `-a` applies the cop's
    /// corrections. Else the cop's own `safe_fixes` decides.
    pub safe_autocorrect: Option<bool>,
    /// The cop's `Safe`, when a `.rubocop.yml` decides it.
    pub safe: Option<bool>,
    /// The `Details` and the style guide and reference URLs that `-E` and
    /// `-S` append, from a `.rubocop.yml`.
    pub annotations: Option<(Option<String>, Vec<String>)>,
}

impl Default for ResolvedConfig {
    fn default() -> Self {
        ResolvedConfig {
            root: PathBuf::new(),
            ruby_version: DEFAULT_RUBY_VERSION,
            new_cops: true,
            ruby_version_source: RubyVersionSource::Default,
            global_excludes: Patterns::default(),
            include: None,
            cwd: PathBuf::new(),
            warnings: Vec::new(),
            rubocop_file: None,
            per_folder: false,
            cop_settings: BTreeMap::new(),
            settings: BTreeMap::new(),
            configured: BTreeMap::new(),
            hash_lookup_with_fetch_env_var: None,
            extension_cops: Arc::default(),
            plugins: Vec::new(),
            fail_level: Severity::Refactor,
            active_support_extensions: false,
            string_literals_frozen_by_default: None,
            parser_error: None,
            default_formatter: crate::output::Format::Text,
            display_cop_names: true,
            extra_details: false,
            display_style_guide: false,
            pending_cops: None,
            editor_mode: false,
            safe_cops: false,
        }
    }
}

impl ResolvedConfig {
    /// Load, discover, and validate the config: `file` (`--config`), else
    /// the `rustocop.toml` found, else the `.rubocop.yml` that RuboCop would
    /// read, else RuboCop's defaults. Without a Ruby version in the config,
    /// it is the target that RuboCop finds. The registry of the run comes
    /// with it: RuboCop's cops
    /// and those of the plugins the config loads.
    pub fn load(file: Option<&Path>) -> Result<(ResolvedConfig, Registry)> {
        let cwd = std::env::current_dir().context("could not determine the current directory")?;
        let toml = |path: &Path, raw: RawConfig| -> Result<(ResolvedConfig, Registry)> {
            let registry = Registry::with_plugins(&raw.plugins);
            let config = ResolvedConfig::resolve(raw, Some(path), &registry)?;
            Ok((config, registry))
        };
        // The plugins a `.rubocop.yml` loads come with their defaults, so
        // their cops' settings check out before the registry has the cops.
        let rubocop = |path: &Path, discovered: bool| -> Result<(ResolvedConfig, Registry)> {
            let loaded = rubocop::load(path, &cwd, &Registry::new(), discovered)?;
            let registry = Registry::with_plugins(&loaded.plugins);
            let config = ResolvedConfig::from_loaded(loaded, &registry, discovered)?;
            Ok((config, registry))
        };
        match file {
            Some(path) => {
                // Normalised, as the folder that the config's target is
                // found from (`File.expand_path`).
                let path = PathBuf::from(path_match::expand_path(&path.to_string_lossy(), &cwd));
                if path.extension().is_some_and(|ext| ext == "toml") {
                    toml(&path, read_toml(&path)?)
                } else {
                    rubocop(&path, false)
                }
            }
            None => match find_config_from(&cwd)? {
                Some((path, raw)) => toml(&path, raw),
                None => match rubocop::find(&cwd, &cwd) {
                    Some(path) => rubocop(&path, true),
                    // No config file means what an empty one means: the
                    // same resolution, rooted at the current directory.
                    None => {
                        let registry = Registry::new();
                        Ok((ResolvedConfig::defaults(&registry)?, registry))
                    }
                },
            },
        }
    }

    /// RuboCop's defaults, rooted at the current directory, which let a
    /// folder with a `.rubocop.yml` of its own run with it.
    pub fn defaults(registry: &Registry) -> Result<ResolvedConfig> {
        let mut config = ResolvedConfig::resolve(RawConfig::default(), None, registry)?;
        config.per_folder = true;
        Ok(config)
    }

    /// The config of a loaded `.rubocop.yml`, as RuboCop reads one that it
    /// finds (`discovered`) or one that `--config` names.
    fn from_loaded(
        loaded: rubocop::Loaded,
        registry: &Registry,
        discovered: bool,
    ) -> Result<ResolvedConfig> {
        let mut config = rubocop::resolve(loaded, registry)?;
        config.per_folder = discovered;
        // The version is RuboCop's target, which `resolve` found.
        Ok(config)
    }

    /// The current directory of the run, as the config has it.
    pub fn cwd(&self) -> Result<PathBuf> {
        if self.cwd.as_os_str().is_empty() {
            std::env::current_dir().context("could not determine the current directory")
        } else {
            Ok(self.cwd.clone())
        }
    }

    /// Whether the config keeps `cop`'s corrections: false for
    /// `autocorrect = false`, and in [`ResolvedConfig::editor_mode`] for
    /// `AutoCorrect: contextual`.
    pub fn autocorrects(&self, cop: &str) -> bool {
        let settings = self.cop_settings.get(cop);
        let contextual = || {
            (settings.and_then(|settings| settings.autocorrect_contextual))
                .unwrap_or_else(|| rubocop::default_contextual(cop))
        };
        settings.is_none_or(|settings| !settings.autocorrect_disabled)
            && !(self.editor_mode && contextual())
    }

    /// The severity of `cop`'s offenses that the config sets, if any.
    pub fn severity(&self, cop: &str) -> Option<Severity> {
        self.cop_settings
            .get(cop)
            .and_then(|settings| settings.severity)
    }

    /// The cop's `Safe`: its config's, else RuboCop's default (`--safe`).
    pub fn safe(&self, cop: &str) -> bool {
        (self
            .cop_settings
            .get(cop)
            .and_then(|settings| settings.safe))
        .unwrap_or_else(|| rubocop::default_safe(cop))
    }

    /// Whether `--safe` turns `cop` off.
    pub fn held_back_as_unsafe(&self, cop: &str) -> bool {
        self.safe_cops && !self.safe(cop)
    }

    /// The `Details` and the URLs of `cop` that `-E` and `-S` append: from
    /// the `.rubocop.yml`, else from RuboCop's defaults.
    pub fn annotations(&self, cop: &str) -> (Option<String>, Vec<String>) {
        (self.cop_settings.get(cop))
            .and_then(|settings| settings.annotations.clone())
            .unwrap_or_else(|| rubocop::cop_annotations(cop))
    }

    /// The warning about an invalid `Severity` of `cop`, if it has one.
    pub fn severity_warning(&self, cop: &str) -> Option<&str> {
        (self.cop_settings.get(cop)).and_then(|settings| settings.severity_warning.as_deref())
    }

    /// Whether `-a` applies `cop`'s corrections; `-A` applies those of every
    /// cop that has corrections.
    pub fn safe_autocorrect(&self, cop: &dyn Cop) -> bool {
        match (self.cop_settings.get(cop.name())).and_then(|settings| settings.safe_autocorrect) {
            Some(safe) => safe && (cop.safe_fixes() || cop.unsafe_fixes()),
            None => cop.safe_fixes(),
        }
    }

    /// Whether `-a`, or `-A` with `unsafe_fixes`, applies `cop`'s corrections.
    pub(crate) fn corrects(&self, cop: &dyn Cop, unsafe_fixes: bool) -> bool {
        self.safe_autocorrect(cop) || unsafe_fixes && (cop.safe_fixes() || cop.unsafe_fixes())
    }

    /// One line that names the Ruby version of the run and where it comes from.
    pub fn ruby_version_report(&self) -> String {
        let source = match &self.ruby_version_source {
            RubyVersionSource::Default => "default; no file declares a version".into(),
            RubyVersionSource::Config { path, declared } => {
                format!("ruby_version {declared} in {}", path.display())
            }
            RubyVersionSource::RubocopConfig { path, declared } => {
                format!("TargetRubyVersion {declared} in {}", path.display())
            }
            RubyVersionSource::RubocopTarget { source, declared } => {
                format!("{declared} in {source}")
            }
        };
        format!("Ruby {} ({source})", self.ruby_version)
    }

    /// Validate the raw config against the cop registry and compile globs.
    pub fn resolve(
        raw: RawConfig,
        config_path: Option<&Path>,
        registry: &Registry,
    ) -> Result<Self> {
        let root = match config_path.and_then(Path::parent) {
            Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
            _ => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        };

        // A version that RuboCop knows, as `TargetRubyVersion` takes it,
        // checked as the nearest supported one.
        let shown =
            config_path.map_or_else(|| CONFIG_FILE_NAME.into(), |p| p.display().to_string());
        let mut warnings = Vec::new();
        let declared_version = match raw.ruby_version.as_deref() {
            None => None,
            Some(text) => {
                let version = (text.parse::<f64>().ok())
                    .filter(|version| target_ruby::known(*version))
                    .with_context(|| {
                        format!(
                            "unsupported `ruby_version = \"{text}\"` in {shown}; use a Ruby version that RuboCop knows, from \"2.0\" to \"4.1\""
                        )
                    })?;
                Some(format!("{version:?}"))
            }
        };
        let mut ruby_version_source = match &declared_version {
            None => RubyVersionSource::Default,
            Some(declared) => RubyVersionSource::Config {
                path: config_path.map_or_else(|| CONFIG_FILE_NAME.into(), Path::to_path_buf),
                declared: declared.clone(),
            },
        };
        let mut ruby_version = match &declared_version {
            None => DEFAULT_RUBY_VERSION,
            Some(declared) => {
                let supported = ruby_version::supported(declared).unwrap_or(DEFAULT_RUBY_VERSION);
                if target_ruby::to_f(declared) < 3.4 {
                    let shown = match (config_path, std::env::current_dir()) {
                        (Some(path), Ok(cwd)) => rubocop::smart_path(path, &cwd),
                        _ => shown.clone(),
                    };
                    warnings.push(format!(
                        "Warning: rustocop checks Ruby 3.4 or newer; ruby_version {declared} (in {shown}) is checked as {supported}, and its corrections may not run on Ruby {declared}."
                    ));
                }
                supported
            }
        };

        let new_cops = match raw.new_cops.as_deref() {
            Some("enable") => true,
            None | Some("disable" | "pending") => false,
            Some(other) => bail!(
                "unsupported `new_cops = \"{other}\"` in {}; use \"enable\", \"disable\" or \"pending\"",
                config_path.map_or_else(|| CONFIG_FILE_NAME.into(), |p| p.display().to_string())
            ),
        };

        let shown =
            || config_path.map_or_else(|| CONFIG_FILE_NAME.into(), |p| p.display().to_string());
        for plugin in &raw.plugins {
            if !Registry::PLUGINS.contains(&plugin.as_str()) {
                bail!(
                    "unknown plugin `{plugin}` in {}; rustocop has the cops of {}",
                    shown(),
                    Registry::PLUGINS.join(", ")
                );
            }
        }
        let plugins = raw.plugins;
        let (active_support_extensions, string_literals_frozen_by_default) = (
            raw.active_support_extensions,
            raw.string_literals_frozen_by_default,
        );

        let mut cop_settings = BTreeMap::new();
        let mut settings = BTreeMap::new();
        for (key, raw) in raw.cops {
            let is_cop = registry.has_cop(&key);
            // A plugin's department is one when the config loads the plugin.
            let loaded = |name: &str| {
                Department::parse(name).is_some_and(|department| {
                    department
                        .plugin()
                        .is_none_or(|plugin| registry.plugins().contains(&plugin))
                })
            };
            let is_department = loaded(&key);
            let department = key.split('/').next().unwrap_or(&key);
            if !is_cop && loaded(department) && rubocop::plugin_cop_enabled(&key).is_some() {
                bail!(
                    "`{key}` in {} is a cop that rustocop has not ported yet",
                    shown()
                );
            }
            if !is_cop && !is_department {
                let suggestion = registry
                    .suggest_name(&key)
                    .map(|name| format!("; did you mean `{name}`?"))
                    .unwrap_or_default();
                bail!(
                    "unknown cop or department `{key}` in {}{suggestion}",
                    shown()
                );
            }
            if is_department && raw.exclude.is_some() {
                bail!(
                    "`exclude` is not a valid setting for department `{key}`; use global or per-cop exclusions"
                );
            }
            if is_department && raw.include.is_some() {
                bail!("`include` is not a valid setting for department `{key}`; set it per cop");
            }
            if is_department && raw.autocorrect.is_some() {
                bail!(
                    "`autocorrect` is not a valid setting for department `{key}`; set it per cop"
                );
            }
            let declared = registry.cop(&key).map_or(&[][..], |cop| cop.settings());
            let mut values = Values::default();
            for (name, value) in &raw.settings {
                let Some(setting) = declared.iter().find(|setting| setting.name == name) else {
                    bail!("`{name}` is not a valid setting for `{key}`");
                };
                values = values.with(setting.name, setting.parse(&key, value)?);
            }
            let excludes = compile_globs(raw.exclude.as_deref().unwrap_or_default(), &key)?;
            let includes = match &raw.include {
                Some(patterns) => Some(Patterns::globs(compile_globs(patterns, &key)?)),
                None => None,
            };
            cop_settings.insert(
                key.clone(),
                CopSettings {
                    enabled: raw.enabled,
                    excludes: Patterns::globs(excludes),
                    includes,
                    autocorrect_disabled: raw.autocorrect == Some(false),
                    autocorrect_contextual: raw.autocorrect.map(|_| false),
                    ..CopSettings::default()
                },
            );
            if !values.is_empty() {
                settings.insert(key, values);
            }
        }

        let cwd = std::env::current_dir().unwrap_or_else(|_| root.clone());
        let mut global_excludes = builtin_excludes(&cwd);
        global_excludes.extend(Patterns::globs(compile_globs(&raw.exclude, "exclude")?));
        // `ruby_version`, else the target that RuboCop finds for a config in
        // the folder of this one (the current directory without one): the
        // Ruby of the run, and the version that Gemspec/RequiredRubyVersion
        // compares with.
        let mut parser_error = None;
        let gemspec_target = match declared_version {
            Some(declared) => declared,
            None => {
                let target = target_ruby::target(None, "", &root, &cwd, false);
                let declared = format!("{:?}", target.version);
                // With the default engine, as RuboCop's default config.
                parser_error = target_ruby::parser_error(target.version, "default");
                if target.source != "default" {
                    ruby_version =
                        ruby_version::supported(&declared).unwrap_or(DEFAULT_RUBY_VERSION);
                    ruby_version_source = RubyVersionSource::RubocopTarget {
                        source: target.source,
                        declared: declared.clone(),
                    };
                }
                declared
            }
        };
        // The plugin's cops that rustocop does not have yet, from its
        // defaults, as a `.rubocop.yml` gets them.
        let mut extension_cops = ExtensionCops::default();
        for plugin in registry.plugins() {
            for (name, enabled) in rubocop::plugin_cops(plugin) {
                if registry.has_cop(name) {
                    continue;
                }
                let department = name.split('/').next().unwrap_or(name);
                let off = cop_settings
                    .get(department)
                    .is_some_and(|settings: &CopSettings| settings.enabled == Some(false));
                let (enabled, pending_held_back) = match enabled.as_str() {
                    "true" => (!off, false),
                    "pending" => (new_cops && !off, !new_cops && !off),
                    _ => (false, false),
                };
                extension_cops.cops.push(ExtensionCop {
                    name,
                    enabled,
                    pending_held_back,
                });
            }
        }
        if !registry.plugins().is_empty() {
            extension_cops.names = registry.cop_names();
            extension_cops
                .names
                .extend(extension_cops.cops.iter().map(|cop| cop.name));
        }
        let mut config = ResolvedConfig::finish(
            Parts {
                root,
                ruby_version,
                ruby_version_source,
                new_cops,
                global_excludes,
                cop_settings,
                settings,
                gemspec_target,
            },
            registry,
        )?;
        config.cwd = cwd;
        config.warnings.extend(warnings);
        config.plugins = plugins;
        config.extension_cops = Arc::new(extension_cops);
        config.active_support_extensions = active_support_extensions;
        config.string_literals_frozen_by_default = string_literals_frozen_by_default;
        config.parser_error = parser_error;
        Ok(config)
    }

    /// The config of `parts`: the cops built with their settings and with
    /// those of the cops they follow.
    pub(crate) fn finish(parts: Parts, registry: &Registry) -> Result<Self> {
        let Parts {
            root,
            ruby_version,
            ruby_version_source,
            new_cops,
            global_excludes,
            cop_settings,
            mut settings,
            gemspec_target,
        } = parts;
        let mut configured = BTreeMap::new();

        // The quotes that other cops take from Style/StringLiterals: those of
        // its style, and single quotes when the cop is disabled, as in
        // RuboCop.
        // Whether the configuration enables a cop that others follow, as
        // RuboCop's `cop_enabled?` sees it through `enable_cop?`: its own
        // setting, else false when its department says `enabled = false`,
        // else its default, where a pending cop counts as enabled. A
        // department's `enabled = true` switches nothing on.
        let own = |name: &str| cop_settings.get(name).and_then(|s| s.enabled);
        let pending = |name: &str| cop_settings.get(name).is_some_and(|s| s.pending);
        let enabled = |name: &str| {
            own(name).unwrap_or_else(|| {
                own(name.split('/').next().unwrap_or(name)) != Some(false)
                    && (pending(name) || crate::cops::policy::default_enabled(name))
            })
        };
        let style = |cop: &str| settings.get(cop)?.choice("enforced_style");
        // `enforce_double_quotes?`: the cop is enabled with double quotes.
        let double_quotes = enabled("Style/StringLiterals")
            && style("Style/StringLiterals") == Some("double_quotes");
        // Quoted symbols have them unless Style/QuotedSymbols names a style
        // of its own.
        if let None | Some("same_as_string_literals") = style("Style/QuotedSymbols")
            && double_quotes
            && registry.has_cop("Style/QuotedSymbols")
        {
            let own: &mut Values = settings
                .entry("Style/QuotedSymbols".to_owned())
                .or_default();
            *own = std::mem::take(own).with("enforced_style", Value::Choice("double_quotes"));
        }

        for (name, values) in &settings {
            let cop = registry.cop(name).and_then(|cop| cop.configure(values));
            let Some(cop) = cop else {
                bail!("`{name}` declares settings that it cannot be built with");
            };
            configured.insert(name.clone(), cop);
        }

        let hash_alignment = settings.get("Layout/HashAlignment");
        // Upstream's `for_enabled_cop(cop)['EnforcedStyle']`.
        let fixed_indentation = |cop: &str| {
            enabled(cop)
                && settings
                    .get(cop)
                    .and_then(|values| values.choice("enforced_style"))
                    == Some("with_fixed_indentation")
        };
        // `for_cop('Style/CollectionMethods').dig('PreferredMethods', 'map')`:
        // RuboCop's default table has no `map` entry.
        let collection_map_method = settings
            .get("Style/CollectionMethods")
            .and_then(|values| values.table("preferred_methods"))
            .and_then(|table| table.iter().rev().find(|(key, _)| key == "map"))
            .and_then(|(_, value)| value.as_deref())
            .map(|value| value.strip_prefix(':').unwrap_or(value).to_owned());
        // `...['PreferredMethods']['detect'] || 'detect'`, over RuboCop's
        // default table, whose `detect` is `find`.
        let collection_detect_method = match settings
            .get("Style/CollectionMethods")
            .and_then(|values| values.table("preferred_methods"))
            .and_then(|table| table.iter().rev().find(|(key, _)| key == "detect"))
        {
            Some((_, Some(value))) => value.strip_prefix(':').unwrap_or(value).to_owned(),
            Some((_, None)) => "detect".to_owned(),
            None => "find".to_owned(),
        };
        let companions = crate::cops::Companions {
            collection_map_method,
            collection_detect_method,
            line_length_limit: enabled("Layout/LineLength").then(|| {
                settings
                    .get("Layout/LineLength")
                    .and_then(|v| v.count("max"))
                    .unwrap_or(120)
            }),
            // `for_enabled_cop('Lint/AssignmentInCondition')['AllowSafeAssignment']`.
            lint_allows_safe_assignment: enabled("Lint/AssignmentInCondition")
                && settings
                    .get("Lint/AssignmentInCondition")
                    .and_then(|values| values.flag("allow_safe_assignment"))
                    != Some(false),
            // `disallow_endless_method_style?`.
            endless_method: enabled("Style/EndlessMethod")
                && settings
                    .get("Style/EndlessMethod")
                    .and_then(|values| values.choice("enforced_style"))
                    != Some("disallow"),
            // `for_enabled_cop('Naming/BlockForwarding')['EnforcedStyle']`:
            // a pending cop counts as enabled there.
            block_forwarding_explicit: enabled("Naming/BlockForwarding")
                && settings
                    .get("Naming/BlockForwarding")
                    .and_then(|values| values.choice("enforced_style"))
                    == Some("explicit"),
            // `registry.enabled?(Style::FetchEnvVar, config)`: unlike
            // `cop_enabled?`, a pending cop runs only with `new_cops`.
            fetch_env_var: enabled("Style/FetchEnvVar")
                && (new_cops
                    || !crate::cops::policy::pending("Style/FetchEnvVar")
                    || own("Style/FetchEnvVar") == Some(true)),
            bitwise_predicate: enabled("Style/BitwisePredicate"),
            guard_clause: enabled("Style/GuardClause"),
            unless_else: enabled("Style/UnlessElse"),
            // `missing_cfg.fetch('Enabled') ? missing_cfg['EnforcedStyle'] : nil`.
            missing_else: enabled("Style/MissingElse").then(|| {
                settings
                    .get("Style/MissingElse")
                    .and_then(|values| values.choice("enforced_style"))
                    .unwrap_or("both")
            }),
            empty_else_style: settings
                .get("Style/EmptyElse")
                .and_then(|values| values.choice("enforced_style"))
                .unwrap_or("both"),
            frozen_string_literal_comment: enabled("Style/FrozenStringLiteralComment"),
            dig_chain: enabled("Style/DigChain"),
            constant_resolution: enabled("Lint/ConstantResolution"),
            // Upstream's `cop_enabled?`: only the cop's own setting enables
            // the opt-in SingleLineBlockChain, never its department.
            single_line_block_chain: own("Layout/SingleLineBlockChain").unwrap_or(false),
            space_inside_parens: enabled("Layout/SpaceInsideParens"),
            double_quotes,
            end_align_with: settings
                .get("Layout/EndAlignment")
                .and_then(|values| values.choice("enforced_style_align_with"))
                .map_or_else(Default::default, crate::cops::layout::EndAlignWith::parse),
            annotation_keywords: settings
                .get("Style/CommentAnnotation")
                .and_then(|values| values.strings("keywords"))
                .map(std::sync::Arc::from),
            compact_array_brackets: enabled("Layout/SpaceInsideArrayLiteralBrackets")
                && settings
                    .get("Layout/SpaceInsideArrayLiteralBrackets")
                    .and_then(|values| values.choice("enforced_style"))
                    == Some("compact"),
            array_alignment_fixed: fixed_indentation("Layout/ArrayAlignment"),
            argument_alignment_fixed: fixed_indentation("Layout/ArgumentAlignment"),
            // Upstream's `cop_enabled?`: only the cop's own setting enables
            // the opt-in FirstMethodArgumentLineBreak.
            first_method_argument_line_break: own("Layout/FirstMethodArgumentLineBreak")
                .unwrap_or(false),
            // `for_cop('Layout/HashAlignment')[key] == 'separator'`.
            hash_alignment_separator: crate::cops::HashSeparator {
                colon: hash_alignment.and_then(|v| v.choice("enforced_colon_style"))
                    == Some("separator"),
                rocket: hash_alignment.and_then(|v| v.choice("enforced_hash_rocket_style"))
                    == Some("separator"),
            },
            // `for_enabled_cop('Layout/HashAlignment')[key]&.include?('separator')`.
            hash_argument_with_separator: enabled("Layout/HashAlignment")
                && ["enforced_colon_style", "enforced_hash_rocket_style"]
                    .iter()
                    .any(|key| {
                        hash_alignment
                            .and_then(|v| v.choices(key))
                            .is_some_and(|styles| styles.contains(&"separator"))
                    }),
            indented_internal_methods: settings
                .get("Layout/IndentationConsistency")
                .and_then(|values| values.choice("enforced_style"))
                == Some("indented_internal_methods"),
            def_end_align_def: settings
                .get("Layout/DefEndAlignment")
                .and_then(|values| values.choice("enforced_style_align_with"))
                == Some("def"),
            outdent_access_modifiers: settings
                .get("Layout/AccessModifierIndentation")
                .and_then(|values| values.choice("enforced_style"))
                == Some("outdent"),
            // `conf['Enabled'] && conf['EnforcedStyleAlignWith']`.
            begin_end_align_start_of_line: enabled("Layout/BeginEndAlignment")
                && settings
                    .get("Layout/BeginEndAlignment")
                    .and_then(|values| values.choice("enforced_style_align_with"))
                    .unwrap_or("start_of_line")
                    == "start_of_line",
            // `for_enabled_cop('Layout/EmptyLinesAroundBlockBody')['EnforcedStyle']`.
            block_body_no_empty_lines: enabled("Layout/EmptyLinesAroundBlockBody")
                && settings
                    .get("Layout/EmptyLinesAroundBlockBody")
                    .and_then(|values| values.choice("enforced_style"))
                    .unwrap_or("no_empty_lines")
                    == "no_empty_lines",
            percent_delimiters: crate::cops::style::PercentDelimiters::new(
                settings
                    .get("Style/PercentLiteralDelimiters")
                    .and_then(|values| values.delimiters("preferred_delimiters"))
                    .unwrap_or(&[]),
            ),
            hash_braces_no_space: settings
                .get("Layout/SpaceInsideHashLiteralBraces")
                .and_then(|values| values.choice("enforced_style"))
                == Some("no_space"),
            ternary_parentheses_required: enabled("Style/TernaryParentheses")
                && matches!(
                    settings
                        .get("Style/TernaryParentheses")
                        .and_then(|values| values.choice("enforced_style")),
                    Some("require_parentheses" | "require_parentheses_when_complex")
                ),
            // `for_enabled_cop('Style/SingleLineMethods')['AllowIfMethodIsEmpty'] == false`.
            single_line_methods_disallow_empty: enabled("Style/SingleLineMethods")
                && settings
                    .get("Style/SingleLineMethods")
                    .and_then(|values| values.flag("allow_if_method_is_empty"))
                    == Some(false),
            // `for_enabled_cop('Style/ParenthesesAroundCondition')['AllowInMultilineConditions']`.
            multiline_conditions_allowed: enabled("Style/ParenthesesAroundCondition")
                && settings
                    .get("Style/ParenthesesAroundCondition")
                    .and_then(|values| values.flag("allow_in_multiline_conditions"))
                    == Some(true),
            // `cop_enabled?('Lint/SafeNavigationChain')`.
            safe_navigation_chain: enabled("Lint/SafeNavigationChain"),
            // `for_cop('Layout/LineLength')['AllowedPatterns']`.
            line_length_allowed_patterns: settings
                .get("Layout/LineLength")
                .and_then(|values| values.patterns("allowed_patterns"))
                .map(|patterns| patterns.iter().map(|p| p.as_str().to_owned()).collect()),
            // `for_cop('Layout/SpaceInsideBlockBraces')['EnforcedStyle'] || 'space'`.
            block_braces_no_space: settings
                .get("Layout/SpaceInsideBlockBraces")
                .and_then(|values| values.choice("enforced_style"))
                == Some("no_space"),
            // `for_cop(...).fetch('Enabled', true) && EnforcedStyle == 'no_space'`.
            no_space_before_block_braces: enabled("Layout/SpaceBeforeBlockBraces")
                && settings
                    .get("Layout/SpaceBeforeBlockBraces")
                    .and_then(|values| values.choice("enforced_style"))
                    == Some("no_space"),
            // `Array(for_cop('Layout/HashAlignment')['EnforcedHashRocketStyle'])
            // .include?('table')`.
            hash_rocket_table: hash_alignment
                .and_then(|values| values.choices("enforced_hash_rocket_style"))
                .is_some_and(|styles| styles.contains(&"table")),
            gemspec_target,
        };
        let hash_lookup_with_fetch_env_var = (!companions.fetch_env_var)
            .then(|| {
                let base = configured.get("Style/HashLookupMethod").map_or_else(
                    || registry.cop("Style/HashLookupMethod"),
                    |configured| Some(configured.as_ref()),
                )?;
                base.with_companions(&crate::cops::Companions {
                    fetch_env_var: true,
                    ..companions.clone()
                })
            })
            .flatten();
        for cop in registry.cops() {
            let base = configured
                .get(cop.name())
                .map_or(cop.as_ref(), |configured| configured.as_ref());
            if let Some(configured_cop) = base.with_companions(&companions) {
                configured.insert(cop.name().to_owned(), configured_cop);
            }
        }

        Ok(ResolvedConfig {
            root,
            ruby_version,
            new_cops,
            ruby_version_source,
            global_excludes,
            include: None,
            cwd: PathBuf::new(),
            warnings: Vec::new(),
            rubocop_file: None,
            per_folder: false,
            cop_settings,
            settings,
            configured,
            hash_lookup_with_fetch_env_var,
            extension_cops: Arc::default(),
            plugins: Vec::new(),
            fail_level: Severity::Refactor,
            active_support_extensions: false,
            string_literals_frozen_by_default: None,
            parser_error: None,
            default_formatter: crate::output::Format::Text,
            display_cop_names: true,
            extra_details: false,
            display_style_guide: false,
            pending_cops: None,
            editor_mode: false,
            safe_cops: false,
        })
    }
}

/// What [`ResolvedConfig::finish`] builds a config from.
pub(crate) struct Parts {
    pub(crate) root: PathBuf,
    pub(crate) ruby_version: RubyVersion,
    pub(crate) ruby_version_source: RubyVersionSource,
    pub(crate) new_cops: bool,
    pub(crate) global_excludes: Patterns,
    pub(crate) cop_settings: BTreeMap<String, CopSettings>,
    pub(crate) settings: BTreeMap<String, Values>,
    /// See [`crate::cops::Companions::gemspec_target`].
    pub(crate) gemspec_target: String,
}

/// Find `rustocop.toml` walking up from `start` to the git root, first hit wins.
///
/// Returns the config path and its parsed contents.
pub fn find_config_from(start: &Path) -> Result<Option<(PathBuf, RawConfig)>> {
    let git_root = find_git_root(start);
    for dir in start.ancestors() {
        let candidate = dir.join(CONFIG_FILE_NAME);
        if candidate.is_file() {
            let raw = read_toml(&candidate)?;
            return Ok(Some((candidate, raw)));
        }
        if git_root == Some(dir) {
            break;
        }
    }
    Ok(None)
}

/// The `rustocop.toml` at `path`.
fn read_toml(path: &Path) -> Result<RawConfig> {
    let text =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("invalid config in {}", path.display()))
}

/// The closest ancestor of `start` that contains a `.git` entry.
fn find_git_root(start: &Path) -> Option<&Path> {
    start.ancestors().find(|dir| dir.join(".git").exists())
}

/// Compile glob patterns, with good error messages. As in RuboCop's, `*`,
/// `?` and `[...]` do not match a `/`.
pub fn compile_globs<S: AsRef<str>>(patterns: &[S], context: &str) -> Result<Vec<GlobMatcher>> {
    patterns
        .iter()
        .map(|pattern| {
            GlobBuilder::new(pattern.as_ref())
                .literal_separator(true)
                .build()
                .with_context(|| {
                    format!("invalid glob pattern `{}` in `{context}`", pattern.as_ref())
                })
                .map(|glob| glob.compile_matcher())
        })
        .collect()
}

/// RuboCop's default `AllCops: Exclude`, made absolute against `cwd` as
/// RuboCop makes it.
pub fn builtin_excludes(cwd: &Path) -> Patterns {
    let mut patterns = Patterns::default();
    for pattern in BUILTIN_EXCLUDES {
        let path = rubocop::file_join(&cwd.to_string_lossy(), pattern);
        patterns.push(patterns::Pattern::Path(path_match::expand_path(&path, cwd)));
    }
    patterns
}

/// Whether any matcher matches the given (relative) path string.
pub fn matches_any(matchers: &[GlobMatcher], path: &Path) -> bool {
    matchers.iter().any(|m| patterns::glob_matches(m, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn include_is_a_cop_setting() {
        let registry = Registry::new();
        let resolve = |text: &str| {
            ResolvedConfig::resolve(toml::from_str(text).unwrap(), None, &registry)
                .map_err(|error| error.to_string())
        };
        let config =
            resolve("[cops.\"Style/StringLiterals\"]\ninclude = [\"app/**/*\"]\n").unwrap();
        let includes = config.cop_settings["Style/StringLiterals"]
            .includes
            .as_ref()
            .unwrap();
        assert!(includes.matches("app/models/a.rb"));
        assert!(!includes.matches("spec/a_spec.rb"));
        assert!(
            config.cop_settings["Style/StringLiterals"]
                .excludes
                .is_empty()
        );
        assert_eq!(
            resolve("[cops.\"Style\"]\ninclude = [\"app/**/*\"]\n").unwrap_err(),
            "`include` is not a valid setting for department `Style`; set it per cop"
        );
    }

    #[test]
    fn spacing_cops_follow_block_brace_and_hash_rocket_styles() {
        let registry = Registry::new();
        // The cop's offenses on `source` under `toml`.
        let count = |toml: &str, cop: &str, source: &str| {
            let config =
                ResolvedConfig::resolve(toml::from_str(toml).unwrap(), None, &registry).unwrap();
            let active = crate::cops::select_active(&registry, &config, &[cop.into()], &[]);
            crate::pipeline::lint_str_with(&active, source).len()
        };
        // `for_cop`: SpaceInsideBlockBraces' style counts, enabled or not.
        let braces = "[cops.\"Layout/SpaceInsideBlockBraces\"]\nenforced_style = \"no_space\"\n";
        for toml in [braces.to_owned(), format!("{braces}enabled = false\n")] {
            assert_eq!(
                count(&toml, "Layout/SpaceBeforeSemicolon", "test { ; }\n"),
                1
            );
            assert_eq!(count(&toml, "Layout/SpaceAfterSemicolon", "test { ;}\n"), 0);
        }
        assert_eq!(count("", "Layout/SpaceBeforeSemicolon", "test { ; }\n"), 0);
        assert_eq!(count("", "Layout/SpaceAfterSemicolon", "test { ;}\n"), 1);
        // `fetch('Enabled', true)`: SpaceBeforeBlockBraces only while enabled.
        let keyword =
            |toml: &str| count(toml, "Layout/SpaceAroundKeyword", "def f\n  super{}\nend\n");
        let before = "[cops.\"Layout/SpaceBeforeBlockBraces\"]\nenforced_style = \"no_space\"\n";
        assert_eq!(keyword(before), 0);
        assert_eq!(keyword(&format!("{before}enabled = false\n")), 1);
        assert_eq!(keyword(""), 1);
        // `for_cop`: HashAlignment's rocket styles, enabled or not.
        let operators = |toml: &str| {
            count(
                toml,
                "Layout/SpaceAroundOperators",
                "{\n  1=>2,\n  a: b\n}\n",
            )
        };
        let table =
            "[cops.\"Layout/HashAlignment\"]\nenforced_hash_rocket_style = [\"key\", \"table\"]\n";
        assert_eq!(operators(table), 0);
        assert_eq!(operators(&format!("{table}enabled = false\n")), 0);
        assert_eq!(operators(""), 1);
    }

    #[test]
    fn a_department_only_disables_the_cops_that_others_follow() {
        let registry = Registry::new();
        // The cop's offenses on `source` under `toml`, and how many of them
        // carry a correction.
        let found = |toml: &str, cop: &str, source: &str| {
            let config =
                ResolvedConfig::resolve(toml::from_str(toml).unwrap(), None, &registry).unwrap();
            let active = crate::cops::select_active(&registry, &config, &[cop.into()], &[]);
            let offenses = crate::pipeline::lint_str_with_corrections(&active, source);
            let corrected = offenses.iter().filter(|o| o.correction.is_some()).count();
            (offenses.len(), corrected)
        };
        // `[cops.Lint] enabled = true` leaves the opt-in ConstantResolution
        // off, so RedundantConstantBase still reports.
        let base = |toml: &str| found(toml, "Style/RedundantConstantBase", "x = ::Foo\n").0;
        assert_eq!(base(""), 1);
        assert_eq!(base("[cops.Lint]\nenabled = true\n"), 1);
        assert_eq!(
            base("[cops.\"Lint/ConstantResolution\"]\nenabled = true\n"),
            0
        );
        // `[cops.Style] enabled = true` leaves the opt-in MissingElse off, so
        // EmptyElse still removes an empty `else`.
        let empty_else = |toml: &str| found(toml, "Style/EmptyElse", "if a\n  b\nelse\nend\n");
        assert_eq!(empty_else(""), (1, 1));
        assert_eq!(empty_else("[cops.Style]\nenabled = true\n"), (1, 1));
        assert_eq!(
            empty_else("[cops.\"Style/MissingElse\"]\nenabled = true\n"),
            (1, 0)
        );
        // `[cops.Naming] enabled = false` disables the pending
        // Naming/BlockForwarding too (`enable_cop?`), so its `explicit` no
        // longer holds, as in RuboCop 1.92.
        let block = |toml: &str| {
            found(
                toml,
                "Style/ArgumentsForwarding",
                "def foo(&block)\n  bar(&block)\nend\n",
            )
            .0
        };
        let explicit = "[cops.\"Naming/BlockForwarding\"]\nenforced_style = \"explicit\"\n";
        assert_eq!(block(explicit), 0);
        assert_eq!(
            block(&format!("[cops.Naming]\nenabled = false\n{explicit}")),
            2
        );
        assert_eq!(block(&format!("{explicit}enabled = false\n")), 2);
    }

    #[test]
    fn style_cops_read_the_cops_they_follow_through_their_departments() {
        let registry = Registry::new();
        let count = |toml: &str, cop: &str, source: &str| {
            let config =
                ResolvedConfig::resolve(toml::from_str(toml).unwrap(), None, &registry).unwrap();
            let active = crate::cops::select_active(&registry, &config, &[cop.into()], &[]);
            crate::pipeline::lint_str_with(&active, source).len()
        };
        let off = |department: &str| format!("[cops.{department}]\nenabled = false\n");
        // SafeNavigation: `cop_enabled?('Lint/SafeNavigationChain')`.
        let chain = |toml: &str| count(toml, "Style/SafeNavigation", "x && x.foo.bar\n");
        assert_eq!(chain(""), 1);
        assert_eq!(
            chain("[cops.\"Lint/SafeNavigationChain\"]\nenabled = false\n"),
            0
        );
        assert_eq!(chain(&off("Lint")), 0);
        // EmptyMethod: `for_enabled_cop('Style/SingleLineMethods')`.
        let empty = "[cops.\"Style/SingleLineMethods\"]\nallow_if_method_is_empty = false\n";
        let method = |toml: &str| count(toml, "Style/EmptyMethod", "def foo\nend\n");
        assert_eq!(method(empty), 0);
        assert_eq!(method(&format!("{}{empty}", off("Style"))), 1);
        // RedundantParentheses: `for_enabled_cop('Style/ParenthesesAroundCondition')`.
        let multiline =
            "[cops.\"Style/ParenthesesAroundCondition\"]\nallow_in_multiline_conditions = true\n";
        let parens = |toml: &str| count(toml, "Style/RedundantParentheses", "x = (a &&\n  b)\n");
        assert_eq!(parens(multiline), 0);
        assert_eq!(parens(&format!("{}{multiline}", off("Style"))), 1);
        // IfUnlessModifier: Layout/LineLength's `max` while it is enabled,
        // and its `allowed_patterns`.
        let length = "[cops.\"Layout/LineLength\"]\nmax = 40\n";
        let source = "puts 'a very long line of output text that goes on' if condition\n";
        let modifier = |toml: &str| count(toml, "Style/IfUnlessModifier", source);
        assert_eq!(modifier(length), 1);
        assert_eq!(
            modifier(&format!("{length}allowed_patterns = ['^\\s*puts']\n")),
            0
        );
        assert_eq!(modifier(&format!("{}{length}", off("Layout"))), 0);
    }

    #[test]
    fn rejects_unknown_top_level_keys() {
        let raw: Result<RawConfig> = toml::from_str("unknown_key = true\n").context("test");
        assert!(raw.is_err());
    }

    #[test]
    fn ruby_version_selects_a_supported_version_and_defaults_to_3_4() {
        let registry = Registry::new();
        let resolve = |text: &str| {
            ResolvedConfig::resolve(toml::from_str(text).unwrap(), None, &registry)
                .map(|config| config.ruby_version)
        };
        assert_eq!(resolve("").unwrap(), RubyVersion(3, 4));
        assert_eq!(
            resolve("ruby_version = \"3.4\"\n").unwrap(),
            RubyVersion(3, 4)
        );
        assert_eq!(
            resolve("ruby_version = \"4.0\"\n").unwrap(),
            RubyVersion(4, 0)
        );
        // A version that RuboCop knows, checked as the nearest supported one.
        for (known, checked) in [
            ("3.3", (3, 4)),
            ("2.7", (3, 4)),
            ("4.1", (4, 0)),
            ("4", (4, 0)),
        ] {
            assert_eq!(
                resolve(&format!("ruby_version = \"{known}\"\n")).unwrap(),
                RubyVersion(checked.0, checked.1),
                "{known}"
            );
        }
        for unsupported in ["1.9", "4.2", "4.0.9", "latest", ""] {
            let error = resolve(&format!("ruby_version = \"{unsupported}\"\n")).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!(
                    "unsupported `ruby_version = \"{unsupported}\"` in rustocop.toml; use a Ruby version that RuboCop knows, from \"2.0\" to \"4.1\""
                )
            );
        }
        assert!(toml::from_str::<RawConfig>("ruby_version = 4.0\n").is_err());
    }

    #[test]
    fn accepts_minimal_config() {
        let raw: RawConfig = toml::from_str("").unwrap();
        assert!(raw.exclude.is_empty());
        assert!(raw.cops.is_empty());
    }

    #[test]
    fn parses_cop_and_department_settings() {
        let raw: RawConfig = toml::from_str(
            r#"
exclude = ["spec/fixtures/**"]

[cops."Lint/Debugger"]
enabled = false
exclude = ["spec/support/debugger_stub.rb"]

[cops."Style"]
enabled = false
"#,
        )
        .unwrap();
        assert_eq!(raw.exclude, ["spec/fixtures/**"]);
        let debugger = raw.cops.get("Lint/Debugger").unwrap();
        assert_eq!(debugger.enabled, Some(false));
        assert_eq!(
            debugger.exclude.as_deref().unwrap(),
            ["spec/support/debugger_stub.rb"]
        );
        let style = raw.cops.get("Style").unwrap();
        assert_eq!(style.enabled, Some(false));
    }

    #[test]
    fn rejects_unknown_cop() {
        let registry = Registry::new();
        let raw: RawConfig = toml::from_str("[cops.\"Lint/NoSuchCop\"]\nenabled = true").unwrap();
        let err = ResolvedConfig::resolve(raw, None, &registry).unwrap_err();
        assert!(err.to_string().contains("Lint/NoSuchCop"));
    }

    #[test]
    fn unknown_cop_errors_suggest_the_closest_registered_name() {
        let registry = Registry::new();
        for (typo, expected) in [
            ("Lint/Debbuger", "Lint/Debugger"),
            ("Style/StringLiteral", "Style/StringLiterals"),
            ("Lnit/Debugger", "Lint/Debugger"),
        ] {
            let raw: RawConfig =
                toml::from_str(&format!("[cops.\"{typo}\"]\nenabled = false")).unwrap();
            let err =
                ResolvedConfig::resolve(raw, Some(Path::new("project/rustocop.toml")), &registry)
                    .unwrap_err()
                    .to_string();
            assert!(
                err.contains(&format!("unknown cop or department `{typo}`")),
                "{err}"
            );
            assert!(err.contains("project/rustocop.toml"), "{err}");
            assert!(
                err.contains(&format!("did you mean `{expected}`?")),
                "{err}"
            );
        }
    }

    #[test]
    fn unknown_department_errors_suggest_the_closest_department() {
        let registry = Registry::new();
        for (typo, expected) in [("Layot", "Layout"), ("lint", "Lint")] {
            let raw: RawConfig =
                toml::from_str(&format!("[cops.\"{typo}\"]\nenabled = false")).unwrap();
            let err = ResolvedConfig::resolve(raw, None, &registry)
                .unwrap_err()
                .to_string();
            assert!(
                err.contains(&format!("did you mean `{expected}`?")),
                "{err}"
            );
        }
    }

    #[test]
    fn unrelated_unknown_names_keep_the_documentation_hint_without_a_suggestion() {
        let registry = Registry::new();
        let raw: RawConfig =
            toml::from_str("[cops.\"Zzzzzzzzzzzzzzzz\"]\nenabled = false").unwrap();
        let err = ResolvedConfig::resolve(raw, None, &registry)
            .unwrap_err()
            .to_string();
        assert!(err.contains("Zzzzzzzzzzzzzzzz"), "{err}");
        assert!(err.contains("unknown cop or department"), "{err}");
        assert!(!err.contains("did you mean"), "{err}");
    }

    #[test]
    fn rejects_max_on_cop_without_it() {
        let registry = Registry::new();
        let raw: RawConfig = toml::from_str("[cops.\"Lint/Debugger\"]\nmax = 10").unwrap();
        let err = ResolvedConfig::resolve(raw, None, &registry).unwrap_err();
        assert!(err.to_string().contains("`max`"));
    }

    #[test]
    fn line_length_max_configures_the_cop_that_runs() {
        let registry = Registry::new();
        let raw: RawConfig = toml::from_str("[cops.\"Layout/LineLength\"]\nmax = 100").unwrap();
        let config = ResolvedConfig::resolve(raw, None, &registry).unwrap();
        assert_eq!(config.settings["Layout/LineLength"].count("max"), Some(100));
        let active = crate::cops::select_active(&registry, &config, &[], &[]);
        let line_length: Vec<_> = active
            .iter()
            .filter(|cop| cop.name() == "Layout/LineLength")
            .collect();
        assert_eq!(line_length.len(), 1, "{active:?}");
        let source = format!("{}\n", "a".repeat(101));
        let found = crate::pipeline::lint_str_with(&[*line_length[0]], &source);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].message, "Line is too long. [101/100]");

        // Without `max`, the default.
        let config = ResolvedConfig::default();
        let active = crate::cops::select_active(&registry, &config, &["Layout".into()], &[]);
        assert!(crate::pipeline::lint_str_with(&active, &source).is_empty());
    }

    #[test]
    fn cops_that_write_a_string_have_the_quotes_of_string_literals() {
        let registry = Registry::new();
        let lint = |toml: &str, cop: &str, source: &str| {
            let raw: RawConfig = toml::from_str(toml).unwrap();
            let config = ResolvedConfig::resolve(raw, None, &registry).unwrap();
            let active = crate::cops::select_active(&registry, &config, &[cop.into()], &[]);
            let found = crate::pipeline::lint_str_with(&active, source);
            found.into_iter().map(|o| o.message).collect::<Vec<_>>()
        };
        let double = "[cops.\"Style/StringLiterals\"]\nenforced_style = \"double_quotes\"\n";
        // EmptyLiteral leaves `String.new` alone while frozen string
        // literals are enforced, as they are by default.
        let unfrozen = "[cops.\"Style/FrozenStringLiteralComment\"]\nenabled = false\n";
        for (toml, q) in [("", '\''), (double, '"')] {
            let regexp = lint(toml, "Style/RedundantRegexpArgument", "'foo'.split(/f/)\n");
            let message = format!("Use string `{q}f{q}` as argument instead of regexp `/f/`.");
            assert_eq!(regexp, [message], "{toml}");
            let toml = format!("{toml}{unfrozen}");
            let literal = lint(&toml, "Style/EmptyLiteral", "x = String.new\n");
            let message = format!("Use string literal `{q}{q}` instead of `String.new`.");
            assert_eq!(literal, [message], "{toml}");
        }
        assert!(lint(double, "Style/EmptyLiteral", "x = String.new\n").is_empty());
        // A disabled Style/StringLiterals means single quotes, whatever its
        // style, for the quoted symbols too.
        let disabled = format!("{double}enabled = false\n");
        assert_eq!(
            lint(
                &format!("{disabled}{unfrozen}"),
                "Style/EmptyLiteral",
                "x = String.new\n"
            ),
            ["Use string literal `''` instead of `String.new`."]
        );
        for (toml, flagged) in [
            ("", ":\"a b\"\n"),
            (double, ":'a b'\n"),
            (&disabled, ":\"a b\"\n"),
        ] {
            assert_eq!(
                lint(toml, "Style/QuotedSymbols", flagged).len(),
                1,
                "{toml}"
            );
        }
        let own = format!(
            "{disabled}[cops.\"Style/QuotedSymbols\"]\nenforced_style = \"double_quotes\"\n"
        );
        assert_eq!(lint(&own, "Style/QuotedSymbols", ":'a b'\n").len(), 1);
    }

    #[test]
    fn line_length_max_must_be_positive() {
        let registry = Registry::new();
        let raw: RawConfig = toml::from_str("[cops.\"Layout/LineLength\"]\nmax = 0").unwrap();
        let err = ResolvedConfig::resolve(raw, None, &registry).unwrap_err();
        assert!(err.to_string().contains("at least 1"), "{err}");
        let raw: RawConfig = toml::from_str("[cops.\"Layout/LineLength\"]\nmax = -1").unwrap();
        let err = ResolvedConfig::resolve(raw, None, &registry).unwrap_err();
        assert!(err.to_string().contains("at least 1"), "{err}");
    }

    #[test]
    fn rejects_max_on_a_department() {
        let registry = Registry::new();
        let raw: RawConfig = toml::from_str("[cops.\"Layout\"]\nmax = 100").unwrap();
        let err = ResolvedConfig::resolve(raw, None, &registry).unwrap_err();
        assert!(
            err.to_string()
                .contains("`max` is not a valid setting for `Layout`")
        );
    }

    #[test]
    fn rejects_department_exclude_even_when_empty() {
        // Every department, the Performance plugin's too.
        let registry = Registry::with_plugins(Registry::PLUGINS);
        for department in Department::ALL {
            for exclude in ["[]", "[\"x.rb\"]"] {
                let raw: RawConfig =
                    toml::from_str(&format!("[cops.\"{department}\"]\nexclude = {exclude}"))
                        .unwrap();
                let err = ResolvedConfig::resolve(raw, None, &registry).unwrap_err();
                assert!(
                    err.to_string().contains(&format!(
                        "`exclude` is not a valid setting for department `{department}`"
                    )),
                    "{err}"
                );
            }
        }
    }

    #[test]
    fn rejects_invalid_glob() {
        let registry = Registry::new();
        let raw: RawConfig = toml::from_str("exclude = [\"[unclosed\"]").unwrap();
        let err = ResolvedConfig::resolve(raw, None, &registry).unwrap_err();
        assert!(err.to_string().contains("[unclosed"));
    }

    /// A test-owned tempdir laid out as `outer/repo/.git` plus
    /// `outer/repo/app/models`, with `files` (relative to `outer`) written
    /// into it. Returns the tempdir guard, the repo root and the subdirectory.
    ///
    /// Every file a discovery test writes lives under `outer`, and the `.git`
    /// entry bounds the walk-up inside it, so tests neither touch the shared
    /// temp directory nor see each other's (or anyone's) stray configs.
    fn repo_tree(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let outer = tempfile::tempdir().unwrap();
        let repo = outer.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let sub = repo.join("app/models");
        std::fs::create_dir_all(&sub).unwrap();
        for (name, contents) in files {
            std::fs::write(outer.path().join(name), contents).unwrap();
        }
        (outer, repo, sub)
    }

    #[test]
    fn discovers_config_from_subdirectory() {
        // The git-root boundary is covered by `stops_at_the_git_root`.
        let (_outer, repo, sub) = repo_tree(&[(
            "repo/rustocop.toml",
            "[cops.\"Lint/Debugger\"]\nenabled = false\n",
        )]);

        let (path, raw) = find_config_from(&sub)
            .unwrap()
            .expect("config should be discovered");
        assert_eq!(path, repo.join(CONFIG_FILE_NAME));
        assert_eq!(raw.cops["Lint/Debugger"].enabled, Some(false));
    }

    #[test]
    fn discovers_config_at_the_git_root_itself() {
        let (_outer, repo, _sub) = repo_tree(&[("repo/rustocop.toml", "")]);
        let (path, _) = find_config_from(&repo)
            .unwrap()
            .expect("config at the root");
        assert_eq!(path, repo.join(CONFIG_FILE_NAME));
    }

    #[test]
    fn nearest_config_wins() {
        let (_outer, repo, sub) = repo_tree(&[
            ("repo/rustocop.toml", "unused = true"),
            ("repo/app/rustocop.toml", ""),
        ]);
        let (path, _) = find_config_from(&sub).unwrap().expect("nearest config");
        assert_eq!(path, repo.join("app").join(CONFIG_FILE_NAME));
    }

    #[test]
    fn stops_at_the_git_root() {
        // A config above the git root is not part of the project.
        let (_outer, _repo, sub) = repo_tree(&[("rustocop.toml", "unused = true")]);
        assert!(find_config_from(&sub).unwrap().is_none());
    }

    #[test]
    fn finds_nothing_when_absent() {
        let (_outer, repo, sub) = repo_tree(&[]);
        assert!(find_config_from(&sub).unwrap().is_none());
        assert!(find_config_from(&repo).unwrap().is_none());
    }

    #[test]
    fn reports_invalid_config_with_its_path() {
        let (_outer, repo, sub) = repo_tree(&[("repo/rustocop.toml", "unused = true")]);
        let err = find_config_from(&sub).unwrap_err();
        assert!(
            err.to_string()
                .contains(&repo.join(CONFIG_FILE_NAME).display().to_string()),
            "{err:#}"
        );
    }
}
