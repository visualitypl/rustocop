//! A RuboCop config, `.rubocop.yml`, read as RuboCop 1.92 reads it: found
//! as `ConfigFinder` finds it, loaded with its inheritance as
//! `ConfigLoader.load_file` and `ConfigLoaderResolver` load it, and laid over
//! RuboCop's defaults as `merge_with_default` lays it ([`resolve()`]).

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
};

use anyhow::{Context, Result, bail};

use super::{
    path_match::{expand_path, fnmatch, is_glob},
    yaml::{self, Node},
};
use crate::cops::Registry;

mod obsoletion;
mod resolve;
mod validate;

pub use resolve::resolve;
pub(crate) use resolve::rust_regex;

/// RuboCop's `config/default.yml`, a copy of RuboCop 1.92's (MIT License,
/// Copyright (c) 2012-26 Bozhidar Batsov).
const DEFAULT_YML: &str = include_str!("rubocop/default.yml");

/// rubocop-performance's `config/default.yml`, a copy of v1.27.0's (MIT
/// License, Copyright (c) 2012-26 Bozhidar Batsov).
const PERFORMANCE_YML: &str = include_str!("rubocop/performance.yml");

/// The default config of `plugin`, a plugin that rustocop has cops of.
fn plugin_defaults(plugin: &str) -> Option<Map> {
    let (text, name) = match plugin {
        crate::cops::performance::PLUGIN => {
            (PERFORMANCE_YML, "rubocop-performance/config/default.yml")
        }
        _ => return None,
    };
    match yaml::load(text, name)
        .expect("a plugin's default.yml is valid")
        .root
    {
        Node::Map(map) => Some(map),
        _ => None,
    }
}

/// The cops of `plugin`'s defaults, rustocop's copy, each with its
/// `Enabled`: `true`, `false` or `pending`.
pub(crate) fn plugin_cops(plugin: &str) -> &'static [(String, String)] {
    static PERFORMANCE: LazyLock<Vec<(String, String)>> = LazyLock::new(|| {
        let map = plugin_defaults(crate::cops::performance::PLUGIN).unwrap_or_default();
        let keys: Vec<&str> = map.iter().filter_map(|(key, _)| key.as_str()).collect();
        map.iter()
            .filter_map(|(key, value)| {
                let name = key.as_str()?;
                // A section that others are under is a department.
                let department = keys
                    .iter()
                    .any(|key| key.rsplit_once('/').is_some_and(|(d, _)| d == name));
                if !name.contains('/') || department {
                    return None;
                }
                let enabled = match value.get("Enabled") {
                    Some(Node::Bool(enabled)) => enabled.to_string(),
                    Some(Node::Str(value)) => value.clone(),
                    _ => "true".to_owned(),
                };
                Some((name.to_owned(), enabled))
            })
            .collect()
    });
    match plugin {
        crate::cops::performance::PLUGIN => &PERFORMANCE,
        _ => &[],
    }
}

/// The `Enabled` of a plugin's cop `name` in rustocop's copy of the plugin's
/// defaults. `None` for another cop.
pub(crate) fn plugin_cop_enabled(name: &str) -> Option<&'static str> {
    let department = crate::offense::Department::parse(name.split_once('/')?.0)?;
    plugin_cops(department.plugin()?)
        .iter()
        .find(|(cop, _)| cop == name)
        .map(|(_, enabled)| enabled.as_str())
}

/// RuboCop's default config, as its `config/default.yml` gives it.
pub(crate) fn default_config() -> &'static Map {
    static DEFAULT: LazyLock<Map> = LazyLock::new(|| {
        match yaml::load(DEFAULT_YML, "default.yml")
            .expect("RuboCop's default.yml is valid")
            .root
        {
            Node::Map(map) => map,
            _ => Map::new(),
        }
    });
    &DEFAULT
}

/// The `Safe` of cop `name` in RuboCop's defaults, or in those of the plugin
/// rustocop has: true unless they say `false`.
pub(crate) fn default_safe(name: &str) -> bool {
    default_value(name, "Safe") != Some(&Node::Bool(false))
}

/// Whether the `AutoCorrect` of cop `name` is `contextual` in the same
/// defaults.
pub(crate) fn default_contextual(name: &str) -> bool {
    default_value(name, "AutoCorrect") == Some(&Node::from("contextual"))
}

/// `key` of cop `name` in RuboCop's defaults, or in those of the plugin
/// rustocop has.
fn default_value(name: &str, key: &str) -> Option<&'static Node> {
    static PERFORMANCE: LazyLock<Map> =
        LazyLock::new(|| plugin_defaults(crate::cops::performance::PLUGIN).unwrap_or_default());
    match get(default_config(), name).or_else(|| get(&PERFORMANCE, name)) {
        Some(Node::Map(section)) => get(section, key),
        _ => None,
    }
}

/// The cop's `Details`, and its style guide and reference URLs, in RuboCop's
/// defaults or those of the plugin rustocop has, as `MessageAnnotator`
/// appends them with `-E` and `-S`.
pub(crate) fn cop_annotations(name: &str) -> (Option<String>, Vec<String>) {
    static PERFORMANCE: LazyLock<Map> =
        LazyLock::new(|| plugin_defaults(crate::cops::performance::PLUGIN).unwrap_or_default());
    let defaults = if get(default_config(), name).is_some() {
        default_config()
    } else {
        &*PERFORMANCE
    };
    let Some(Node::Map(section)) = get(defaults, name) else {
        return (None, Vec::new());
    };
    let department = name
        .rsplit_once('/')
        .map_or(name, |(department, _)| department);
    let map = |node: Option<&'static Node>| match node {
        Some(Node::Map(map)) => Some(map),
        _ => None,
    };
    annotations(
        section,
        &[
            map(get(defaults, department)),
            map(get(defaults, "AllCops")),
            map(get(default_config(), "AllCops")),
        ],
    )
}

/// RuboCop's `MessageAnnotator`: the `Details` of a cop's config,
/// `section`, and its style guide URL, joined to the first
/// `StyleGuideBaseURL` of `bases` (its department's, then `AllCops`'), and
/// its references.
pub(crate) fn annotations(section: &Map, bases: &[Option<&Map>]) -> (Option<String>, Vec<String>) {
    let text = |node: Option<&Node>| match node {
        Some(Node::Str(text)) if !text.is_empty() => Some(text.clone()),
        _ => None,
    };
    let details = text(get(section, "Details"));
    let mut urls = Vec::new();
    if let Some(url) = text(get(section, "StyleGuide")) {
        let base = (bases.iter().flatten()).find_map(|base| text(get(base, "StyleGuideBaseURL")));
        urls.push(match base {
            // `URI.join(base, url)`.
            Some(base) if url.starts_with('#') => {
                format!("{}{url}", base.split('#').next().unwrap_or(&base))
            }
            Some(base) if !url.contains("://") => {
                let base = base
                    .rsplit_once('/')
                    .map_or(base.as_str(), |(base, _)| base);
                format!("{base}/{}", url.trim_start_matches('/'))
            }
            _ => url,
        });
    }
    for key in ["References", "Reference"] {
        match get(section, key) {
            Some(Node::Str(url)) if !url.is_empty() => urls.push(url.clone()),
            Some(Node::Seq(list)) => {
                urls.extend(list.iter().filter_map(|url| text(Some(url))));
            }
            _ => {}
        }
    }
    (details, urls)
}

/// The name of a RuboCop config file.
pub const DOTFILE: &str = ".rubocop.yml";

/// The config in the user's XDG config folder.
const XDG_CONFIG: &str = "rubocop/config.yml";

/// A config hash: its keys in file order, as a Ruby `Hash` keeps them.
pub(crate) type Map = Vec<(Node, Node)>;

/// A loaded config, before RuboCop's defaults are laid under it.
#[derive(Debug)]
pub struct Loaded {
    /// The settings of the file over those of the files it inherits from.
    pub hash: Map,
    /// The file, absolute.
    pub path: PathBuf,
    /// The current directory of the run, absolute.
    pub cwd: PathBuf,
    /// The home directory, as RuboCop's `Dir.home`.
    pub home: Option<PathBuf>,
    /// The extensions that `require` and `plugins` name, in the file and
    /// in those it inherits from.
    pub extensions: Vec<String>,
    /// Warnings, as RuboCop prints them, and about what rustocop leaves out.
    pub warnings: Vec<String>,
    /// RuboCop's default config with the defaults of the extensions the
    /// config loads.
    pub defaults: Map,
    /// Whether the config was found rather than named with `--config`.
    pub discovered: bool,
    /// The plugins among `extensions` that rustocop has cops of.
    pub plugins: Vec<String>,
    /// Whether an extension's cops are unknown: its gem was not found, or
    /// it is a local file.
    pub open_extensions: bool,
}

/// RuboCop's `ConfigFinder.find_config_path(dir)`: the config for the files
/// in `dir`. `None` means RuboCop's defaults.
pub fn find(dir: &Path, cwd: &Path) -> Option<PathBuf> {
    let root = project_root(cwd);
    if let Some(file) = find_file_upwards(DOTFILE, dir, root.as_deref()) {
        return Some(file);
    }
    if let Some(root) = &root {
        let candidates = [
            root.join(".config").join(DOTFILE),
            root.join(".config").join(XDG_CONFIG),
        ];
        if let Some(file) = candidates.into_iter().find(|file| file.exists()) {
            return Some(file);
        }
    }
    let home = home();
    if let Some(file) = home.as_ref().map(|home| home.join(DOTFILE))
        && file.exists()
    {
        return Some(file);
    }
    let xdg = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(dir) => PathBuf::from(expand_path(&dir.to_string_lossy(), cwd)),
        None => home?.join(".config"),
    };
    Some(xdg.join(XDG_CONFIG)).filter(|file| file.exists())
}

/// Load the config at `path`, as `ConfigLoader.configuration_from_file`
/// does for a config that is found, or as `--config` loads one
/// (`discovered` false): the latter takes no `AllCops: Exclude` from the
/// configs of the folders above.
pub fn load(path: &Path, cwd: &Path, registry: &Registry, discovered: bool) -> Result<Loaded> {
    let path = PathBuf::from(expand_path(&path.to_string_lossy(), cwd));
    let mut defaults = default_config().clone();
    make_excludes_absolute(&mut defaults, cwd, cwd);
    let mut loader = Loader {
        cwd,
        home: home(),
        registry,
        gems: HashMap::new(),
        extensions: Vec::new(),
        warnings: Vec::new(),
        loading: Vec::new(),
        defaults,
        configured_all_cops: Vec::new(),
        open_extensions: false,
        integrated: Vec::new(),
        remote: HashMap::new(),
    };
    // RuboCop's registry keeps a plugin that a config of the run loads, and
    // its defaults join the default config of every one.
    // RuboCop's `loaded_plugins` is global too, so no config of the run
    // finds a plugin's department extracted.
    for plugin in registry.plugins() {
        loader.integrate_plugin(plugin);
        loader.extensions.push(plugin.to_string());
    }
    let mut hash = loader.load_file(&path)?;
    if discovered {
        loader.add_excludes_from_files(&mut hash, &path)?;
    }
    let mut warnings = Vec::new();
    for warning in loader.warnings {
        if !warnings.contains(&warning) {
            warnings.push(warning);
        }
    }
    let plugins = loader
        .extensions
        .iter()
        .filter(|name| crate::cops::Registry::PLUGINS.contains(&name.as_str()))
        .cloned()
        .collect();
    Ok(Loaded {
        hash,
        path,
        cwd: cwd.to_path_buf(),
        home: loader.home,
        extensions: loader.extensions,
        warnings,
        plugins,
        defaults: loader.defaults,
        discovered,
        open_extensions: loader.open_extensions,
    })
}

/// The home directory, as RuboCop's `Dir.home` when `HOME` is set.
fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

/// RuboCop's `ConfigFinder.project_root`: the folder of the outermost
/// `Gemfile`, else `gems.rb`, above the current directory.
pub(crate) fn project_root(cwd: &Path) -> Option<PathBuf> {
    ["Gemfile", "gems.rb"]
        .iter()
        .find_map(|name| find_last_file_upwards(name, cwd, None))
        .and_then(|file| file.parent().map(Path::to_path_buf))
}

/// RuboCop's `FileFinder#find_file_upwards`: `name` in `start` or a folder
/// above it, up to `stop`.
fn find_file_upwards(name: &str, start: &Path, stop: Option<&Path>) -> Option<PathBuf> {
    upwards(start, stop)
        .map(|dir| dir.join(name))
        .find(|file| file.exists())
}

/// RuboCop's `FileFinder#find_last_file_upwards`: the outermost `name` from
/// `start` up to `stop`.
fn find_last_file_upwards(name: &str, start: &Path, stop: Option<&Path>) -> Option<PathBuf> {
    upwards(start, stop)
        .map(|dir| dir.join(name))
        .filter(|file| file.exists())
        .last()
}

/// `start` and the folders above it, up to and including `stop`.
fn upwards<'a>(start: &'a Path, stop: Option<&'a Path>) -> impl Iterator<Item = &'a Path> {
    let mut done = false;
    start.ancestors().take_while(move |dir| {
        let take = !done;
        done = done || Some(*dir) == stop;
        take
    })
}

struct Loader<'a> {
    cwd: &'a Path,
    home: Option<PathBuf>,
    registry: &'a Registry,
    /// The folders of the gems that `inherit_gem` names.
    gems: HashMap<String, PathBuf>,
    extensions: Vec<String>,
    warnings: Vec<String>,
    /// The files being loaded, to stop an inheritance cycle.
    loading: Vec<PathBuf>,
    /// RuboCop's default config with the extensions' defaults.
    defaults: Map,
    /// The `AllCops` keys that an extension's defaults set.
    configured_all_cops: Vec<String>,
    /// Whether an extension's cops are unknown: its gem was not found, or
    /// it is a local file.
    open_extensions: bool,
    /// The plugins whose default config rustocop's copy has laid over.
    integrated: Vec<&'static str>,
    /// The URL of each remote config, by the file that caches it.
    remote: HashMap<PathBuf, String>,
}

impl Loader<'_> {
    /// RuboCop's `ConfigLoader.load_file`, with `check: true`.
    fn load_file(&mut self, path: &Path) -> Result<Map> {
        self.load_file_checked(path, true)
    }

    /// RuboCop's `ConfigLoader.load_file`: `check` validates the file.
    fn load_file_checked(&mut self, path: &Path, check: bool) -> Result<Map> {
        if self.loading.iter().any(|file| file == path) {
            bail!("{}: the config inherits from itself", self.smart_path(path));
        }
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                bail!("Configuration file not found: {}", path.display())
            }
            Err(err) => bail!("could not read {}: {err}", path.display()),
        };
        // RuboCop runs a config through ERB first, in its folder.
        let text = if text.contains("<%") {
            erb(&text, path.parent().unwrap_or(path))?
        } else {
            text
        };
        let loaded = yaml::load(&text, &self.smart_path(path))?;
        self.warnings.extend(loaded.warnings);
        let mut hash = match loaded.root {
            Node::Map(map) => map,
            Node::Null => Map::new(),
            _ => bail!("Malformed configuration in {}", path.display()),
        };
        let mut extensions = Vec::new();
        for key in ["plugins", "require"] {
            if let Some(value) = remove(&mut hash, key) {
                for entry in array(&value) {
                    let name = match &entry {
                        // A plugin with options is a hash keyed by its name;
                        // `enabled: false` (or nil) leaves it unloaded.
                        Node::Map(map) => map.first().and_then(|(name, options)| {
                            let off = matches!(
                                options.get("enabled"),
                                Some(Node::Bool(false) | Node::Null)
                            );
                            name.as_str().filter(|_| !off)
                        }),
                        other => other.as_str(),
                    };
                    let Some(name) = name else { continue };
                    if key == "require" && crate::cops::Registry::PLUGINS.contains(&name) {
                        self.warnings.push(format!(
                            "{name} extension supports plugin, specify `plugins: {name}` instead of `require: {name}` in {}.\nFor more information, see https://docs.rubocop.org/rubocop/plugin_migration_guide.html.",
                            path.display()
                        ));
                    }
                    extensions.push((key, name.to_owned()));
                }
            }
        }
        let shown = self.smart_path(path);
        self.load_extensions(&extensions, &hash, &shown)?;
        self.resolve_inheritance_from_gems(&mut hash)?;
        self.loading.push(path.to_path_buf());
        let resolved = self.resolve_inheritance(path, &mut hash);
        self.loading.pop();
        resolved?;
        remove(&mut hash, "inherit_from");
        // An extension's own config names its cops, which RuboCop has
        // loaded by then.
        if check {
            self.add_missing_namespaces(path, &mut hash)?;
        }
        self.deprecation_check(path, &mut hash);
        if check {
            let checks = validate::Checks {
                defaults: &self.defaults,
                registry: self.registry,
                extensions: &self.extensions,
                open_extensions: self.open_extensions,
            };
            validate::validate(&hash, &shown, &checks, &mut self.warnings)?;
        }
        let base_dir = base_dir_for_path_parameters(path, self.home.as_deref(), self.cwd);
        make_excludes_absolute(&mut hash, &base_dir, self.cwd);
        Ok(hash)
    }

    /// The extensions that `plugins` and `require` name: their default
    /// configs join RuboCop's, as RuboCop's `ConfigurationIntegrator` and an
    /// extension's `inject_defaults!` add them. A gem's config is found as
    /// `inherit_gem` finds the gem.
    fn load_extensions(
        &mut self,
        extensions: &[(&str, String)],
        hash: &Map,
        shown: &str,
    ) -> Result<()> {
        let new: Vec<(&str, String)> = extensions
            .iter()
            .filter(|(_, name)| !self.extensions.contains(name))
            .cloned()
            .collect();
        if new.is_empty() {
            return Ok(());
        }
        self.extensions
            .extend(new.iter().map(|(_, name)| name.clone()));
        // A plugin that rustocop has cops of comes with its defaults.
        let new: Vec<(&str, String)> = new
            .into_iter()
            .filter(|(_, name)| !self.integrate_plugin(name))
            .collect();
        // A local file or a path in a gem defines cops rustocop cannot know.
        let gems: Vec<String> = new
            .iter()
            .filter(|(_, name)| !name.starts_with('.') && !name.contains('/'))
            .map(|(_, name)| name.clone())
            .collect();
        let mut lookup = gems.clone();
        if let Some(Node::Map(inherited)) = get(hash, "inherit_gem") {
            lookup.extend(inherited.iter().filter_map(|(name, _)| scalar_string(name)));
        }
        if !gems.is_empty() && self.find_gems(&lookup).is_err() {
            self.open_extensions = true;
        }
        for (key, name) in &new {
            let config = self
                .gems
                .get(name)
                .map(|dir| dir.join("config").join("default.yml"))
                .filter(|file| file.is_file());
            match config {
                Some(file) => self.integrate(&file)?,
                None => {
                    self.open_extensions = true;
                    if gems.contains(name) && !self.gems.contains_key(name) {
                        self.warnings.push(format!(
                            "Warning: rustocop could not find the gem {name} that `{key}` names in {shown}; its defaults are left out."
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// Lay the default config of an extension, at `path`, over RuboCop's
    /// defaults, as `ConfigurationIntegrator` does: its `AllCops` lists join
    /// RuboCop's, and its sections merge into RuboCop's.
    fn integrate(&mut self, path: &Path) -> Result<()> {
        // The files it inherits from name its cops too.
        let open = std::mem::replace(&mut self.open_extensions, true);
        let config = self.load_file_checked(path, false);
        self.open_extensions = open;
        self.integrate_map(config?);
        Ok(())
    }

    /// Lay rustocop's copy of the default config of `plugin` over RuboCop's
    /// defaults, once. False for a plugin that rustocop has no cops of.
    fn integrate_plugin(&mut self, plugin: &str) -> bool {
        let Some(&known) = crate::cops::Registry::PLUGINS
            .iter()
            .find(|&&p| p == plugin)
        else {
            return false;
        };
        if !self.integrated.contains(&known) {
            self.integrated.push(known);
            if let Some(config) = plugin_defaults(known) {
                self.integrate_map(config);
            }
        }
        true
    }

    /// [`Loader::integrate`] of a loaded default config.
    fn integrate_map(&mut self, mut config: Map) {
        let mut all_cops = match get(&self.defaults, "AllCops") {
            Some(Node::Map(all_cops)) => all_cops.clone(),
            _ => Map::new(),
        };
        if let Some(Node::Map(own)) = get(&config, "AllCops") {
            for (key, value) in own {
                let Some(name) = key.as_str() else {
                    continue;
                };
                match (get(&all_cops, name), value) {
                    (Some(Node::Seq(existing)), Node::Seq(more)) => {
                        let joined = union(existing.clone(), more.clone());
                        set(&mut all_cops, name, Node::Seq(joined));
                    }
                    _ if !self.configured_all_cops.iter().any(|k| k == name) => {
                        set(&mut all_cops, name, value.clone());
                        self.configured_all_cops.push(name.to_owned());
                    }
                    _ => {}
                }
            }
        }
        set(&mut config, "AllCops", Node::Map(all_cops));
        make_excludes_absolute(&mut config, self.cwd, self.cwd);
        for (key, value) in config {
            let merged = match (get_node(&self.defaults, &key), &value) {
                (Some(Node::Map(base)), Node::Map(own)) => {
                    Node::Map(merge(base, own, &MergeOptions::default()))
                }
                _ => value,
            };
            set_node(&mut self.defaults, key, merged);
        }
    }

    /// RuboCop's `PathUtil.smart_path`: relative to the current directory
    /// when inside it.
    fn smart_path(&self, path: &Path) -> String {
        smart_path(path, self.cwd)
    }

    /// `resolve_inheritance_from_gems`: the configs of `inherit_gem` go first
    /// in `inherit_from`.
    fn resolve_inheritance_from_gems(&mut self, hash: &mut Map) -> Result<()> {
        let Some(Node::Map(gems)) = remove(hash, "inherit_gem") else {
            return Ok(());
        };
        let names: Vec<String> = gems
            .iter()
            .filter_map(|(name, _)| scalar_string(name))
            .collect();
        if names.iter().any(|name| name == "rubocop") {
            bail!("can't inherit configuration from the rubocop gem");
        }
        self.find_gems(&names)?;
        for (name, config_paths) in &gems {
            let Some(name) = scalar_string(name) else {
                continue;
            };
            let Some(dir) = self.gems.get(&name) else {
                bail!("Unable to find gem {name}; is the gem installed?");
            };
            let mut inherited = array(&get(hash, "inherit_from").cloned().unwrap_or(Node::Null));
            for config_path in array(config_paths).iter().rev() {
                if let Some(config_path) = scalar_string(config_path) {
                    let file = file_join(&dir.to_string_lossy(), &config_path);
                    inherited.insert(0, Node::Str(file));
                }
            }
            set(hash, "inherit_from", Node::Seq(inherited));
        }
        Ok(())
    }

    /// RuboCop's `RemoteConfig#file`: the file that caches the config at
    /// `url`, or at `relative` to it (`inherit_from_remote`), fetched again
    /// after a day. `ruby` fetches it, as RuboCop does.
    fn fetch_remote(&mut self, url: &str, relative: Option<&str>) -> Result<PathBuf> {
        // `CacheConfig.root_dir_from_toplevel_config`: the config of the
        // current directory may set `CacheRootDirectory`.
        let toplevel = find(self.cwd, self.cwd).unwrap_or_default();
        let output = Command::new("ruby")
            .arg("-e")
            .arg(REMOTE_CONFIG)
            .arg(&toplevel)
            .arg(url)
            .args(relative)
            .current_dir(self.cwd)
            .output()
            .context("could not run `ruby` to fetch a remote config that `inherit_from` names")?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut lines = stdout.lines();
        let (Some(url), Some(file), true) = (lines.next(), lines.next(), output.status.success())
        else {
            bail!("{}", String::from_utf8_lossy(&output.stderr).trim_end());
        };
        let file = PathBuf::from(file);
        self.remote.insert(file.clone(), url.to_owned());
        Ok(file)
    }

    /// Find the folders of `names`, as RuboCop's `gem_config_path` does under
    /// Bundler: `ruby` asks Bundler, else RubyGems.
    fn find_gems(&mut self, names: &[String]) -> Result<()> {
        let missing: Vec<&String> = names
            .iter()
            .filter(|name| !self.gems.contains_key(*name))
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        let output = Command::new("ruby")
            .arg("-e")
            .arg(GEM_DIRS)
            .args(&missing)
            .current_dir(self.cwd)
            .output()
            .context("could not run `ruby` to find the gems that the config names")?;
        let found = String::from_utf8_lossy(&output.stdout);
        for (name, dir) in missing.into_iter().zip(found.lines()) {
            if !dir.is_empty() {
                self.gems.insert(name.clone(), PathBuf::from(dir));
            }
        }
        Ok(())
    }

    /// `resolve_inheritance`: the files of `inherit_from`, laid under `hash`.
    fn resolve_inheritance(&mut self, path: &Path, hash: &mut Map) -> Result<()> {
        let dir = path.parent().unwrap_or(path);
        let mut bases = Vec::new();
        let named: Vec<String> = array(&get(hash, "inherit_from").cloned().unwrap_or(Node::Null))
            .iter()
            .filter_map(scalar_string)
            .collect();
        for file in named {
            // A glob is expanded against the current directory.
            let files = if is_glob(&file) {
                glob(&file, self.cwd)
            } else {
                vec![file]
            };
            for file in files {
                // A remote config, or a path relative to the URL of a remote
                // config (`inherited_file`).
                let remote = if file.starts_with("http://") || file.starts_with("https://") {
                    Some(self.fetch_remote(&file, None)?)
                } else if let Some(url) = self.remote.get(path).cloned()
                    && !is_absolute(&file)
                {
                    let cached = self.fetch_remote(&url, Some(&file))?;
                    // `inherit_from_remote` changes the path of the parent's
                    // URL too (`URI#dup` is shallow): the next relative file
                    // is relative to this one.
                    let url = self.remote[&cached].clone();
                    self.remote.insert(path.to_path_buf(), url);
                    Some(cached)
                } else {
                    None
                };
                if let Some(cached) = remote {
                    let base = self.load_file(&cached)?;
                    bases.push((cached, base));
                    continue;
                }
                let file = match (file.strip_prefix('~'), &self.home) {
                    (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
                        format!("{}{rest}", home.display())
                    }
                    _ => file,
                };
                let base_path = PathBuf::from(expand_path(&file, dir));
                let base = self.load_file(&base_path)?;
                bases.push((base_path, base));
            }
        }
        // `inherited_preview?`: the first `AllCops: Preview` of the file and
        // then of the files it inherits from, the last first.
        let preview = std::iter::once(&*hash)
            .chain(bases.iter().rev().map(|(_, base)| base))
            .find_map(|config| match get(config, "AllCops") {
                Some(Node::Map(all_cops)) => get(all_cops, "Preview"),
                _ => None,
            })
            == Some(&Node::Bool(true));
        for (base_path, base) in bases.iter().rev() {
            override_department_setting_for_cops(base, hash);
            override_enabled_for_disabled_departments(base, hash);
            for (key, value) in base {
                let Node::Map(section) = value else {
                    continue;
                };
                let only_base_has_include =
                    get(section, "Include").is_some() && !truthy(dig(hash, key, "Include"));
                let merged = match get_node(hash, key) {
                    Some(Node::Map(derived)) => {
                        let inherit_mode =
                            with_preview_exclude_merge(determine_inherit_mode(hash, key), preview);
                        let options = MergeOptions {
                            inherit_mode: inherit_mode.as_ref(),
                            unset_nil: false,
                        };
                        Node::Map(merge(section, derived, &options))
                    }
                    // RuboCop fails on a section that is not a hash; the
                    // validation reports it.
                    Some(other) => other.clone(),
                    None => value.clone(),
                };
                set_node(hash, key.clone(), merged.clone());
                if only_base_has_include {
                    fix_include_paths(base_path, hash, path, key, &merged);
                }
            }
        }
        Ok(())
    }

    /// `add_missing_namespaces`: a cop named without its department, or
    /// with the wrong core department, is given its own.
    fn add_missing_namespaces(&mut self, path: &Path, hash: &mut Map) -> Result<()> {
        let keys: Vec<String> = hash
            .iter()
            .filter_map(|(key, _)| key.as_str().map(str::to_owned))
            .collect();
        for key in keys {
            let Some(qualified) = self.qualified_cop_name(&key, path)? else {
                continue;
            };
            if let Some(value) = remove(hash, &key) {
                set(hash, &qualified, value);
            }
        }
        Ok(())
    }

    /// RuboCop's `Registry.qualified_cop_name`, when it names another cop.
    /// The cops are those of RuboCop's and the extensions' defaults.
    fn qualified_cop_name(&mut self, name: &str, path: &Path) -> Result<Option<String>> {
        let registered = get(&self.defaults, name).is_some() && name.contains('/');
        if obsoletion::deprecated_cop_name(name) || registered || self.registry.has_cop(name) {
            return Ok(None);
        }
        let (department, cop) = match name.rsplit_once('/') {
            Some((department, cop)) => (Some(department), cop),
            None => (None, name),
        };
        // The cop of an extension whose cops are unknown is not rustocop's
        // to rename.
        if self.open_extensions
            && department
                .is_some_and(|department| crate::offense::Department::parse(department).is_none())
        {
            return Ok(None);
        }
        let found: Vec<String> = self
            .defaults
            .iter()
            .filter_map(|(key, _)| key.as_str())
            .filter(|key| key.rsplit_once('/').is_some_and(|(_, c)| c == cop))
            // A section that others are under is a department.
            .filter(|key| {
                !(self.defaults.iter()).any(|(other, _)| {
                    let department = other.as_str().and_then(|other| other.rsplit_once('/'));
                    department.is_some_and(|(department, _)| department == *key)
                })
            })
            .map(str::to_owned)
            .collect();
        let shown = self.smart_path(path);
        if department.is_none() && !found.is_empty() {
            self.warnings
                .push(format!("{shown}: Warning: no department given for {name}."));
        }
        let real = match found.as_slice() {
            [] => return Ok(None),
            [real] => real.clone(),
            several => bail!(
                "Ambiguous cop name `{name}` used in {} needs department qualifier. Did you mean {}?",
                path.display(),
                several.join(" or ")
            ),
        };
        if department.is_some() {
            self.warnings.push(format!(
                "{shown}: Warning: {name} has the wrong namespace - replace it with {real}"
            ));
        }
        Ok(Some(real))
    }

    /// `Config#deprecation_check`: `AllCops: Excludes` and `Includes` are
    /// `Exclude` and `Include`.
    fn deprecation_check(&mut self, path: &Path, hash: &mut Map) {
        let Some(Node::Map(all_cops)) = get_mut(hash, "AllCops") else {
            return;
        };
        for key in ["Exclude", "Include"] {
            let plural = format!("{key}s");
            if let Some(value) = remove(all_cops, &plural) {
                set(all_cops, key, value);
                self.warnings.push(format!(
                    "{} - AllCops/{plural} was renamed to AllCops/{key}",
                    path.display()
                ));
            }
        }
    }

    /// `add_excludes_from_files`: the `AllCops: Exclude` of the outermost
    /// `.rubocop.yml` up to the project root joins that of the config, when
    /// the config has an `AllCops` section.
    fn add_excludes_from_files(&mut self, hash: &mut Map, path: &Path) -> Result<()> {
        let root = project_root(self.cwd);
        let start = path.parent().unwrap_or(path);
        let Some(outermost) = find_last_file_upwards(DOTFILE, start, root.as_deref()) else {
            return Ok(());
        };
        if outermost == path {
            return Ok(());
        }
        let highest = self.load_file(&outermost)?;
        let Some(Node::Seq(parent_excludes)) = dig(&highest, &Node::from("AllCops"), "Exclude")
        else {
            return Ok(());
        };
        let Some(Node::Map(all_cops)) = get_mut(hash, "AllCops") else {
            return Ok(());
        };
        if !truthy(get(all_cops, "Exclude")) {
            set(all_cops, "Exclude", Node::Seq(Vec::new()));
        }
        let Some(Node::Seq(excludes)) = get_mut(all_cops, "Exclude") else {
            return Ok(());
        };
        let dir = outermost.parent().unwrap_or(&outermost).to_string_lossy();
        for exclude in parent_excludes {
            let exclude = match exclude {
                Node::Str(path) if !is_absolute(path) => Node::Str(file_join(&dir, path)),
                other => other.clone(),
            };
            if !excludes.contains(&exclude) {
                excludes.push(exclude);
            }
        }
        Ok(())
    }
}

/// Prints the folder of each gem named in `ARGV`, or an empty line: from
/// Bundler when the project has a Gemfile, else from RubyGems.
const GEM_DIRS: &str = r"
out = $stdout
$stdout = $stderr
specs = begin
  require 'bundler'
  Bundler.load.specs
rescue StandardError, LoadError
  nil
end
$stdout = out
ARGV.each do |name|
  spec = specs && specs[name].first
  dir = begin
    spec ? spec.full_gem_path : Gem::Specification.find_by_name(name).gem_dir
  rescue StandardError, LoadError
    nil
  end
  puts dir.to_s
end
";

/// `ERB.new(text).result`, run by `ruby` in `dir`, as RuboCop runs it: with
/// the config read as UTF-8, and with RuboCop loaded when it is installed,
/// or else some of the libraries it loads.
fn erb(text: &str, dir: &Path) -> Result<String> {
    let mut child = Command::new("ruby")
        .args(["-E", "UTF-8:UTF-8"])
        .args([
            "-rerb",
            "-ryaml",
            "-rjson",
            "-rpathname",
            "-rfileutils",
            "-rdigest",
        ])
        .args([
            "-ropen3",
            "-rfind",
            "-rset",
            "-rEnglish",
            "-rshellwords",
            "-rtime",
        ])
        .arg("-e")
        .arg(ERB_RESULT)
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("could not run `ruby` to run the ERB of a config")?;
    let mut stdin = child.stdin.take().expect("a piped stdin");
    let input = text.to_owned();
    let writer =
        std::thread::spawn(move || std::io::Write::write_all(&mut stdin, input.as_bytes()));
    let output = child.wait_with_output()?;
    let _ = writer.join();
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim_end());
    }
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8(output.stdout)
        .context("the ERB of a config gave text that is not UTF-8")?;
    let (printed, result) = text
        .rsplit_once('\0')
        .context("the ERB of a config ended ruby")?;
    print!("{printed}");
    Ok(result.to_owned())
}

/// Prints a NUL and `ERB.new($stdin.read).result` after what the ERB itself
/// prints, or the message of what it raises.
const ERB_RESULT: &str = r"
begin
  require 'rubocop'
rescue StandardError, ScriptError
  nil
end
begin
  result = ERB.new($stdin.read).result
  print 0.chr, result
rescue StandardError, ScriptError => e
  abort e.message
end
";

/// RuboCop's `RemoteConfig` (MIT License, Copyright (c) 2012-26 Bozhidar
/// Batsov) and `CacheConfig.root_dir_from_toplevel_config`. Arguments: the
/// config of the current directory, or an empty one, the URL, and a path
/// relative to it. Prints the URL and the file that caches it.
const REMOTE_CONFIG: &str = r##"
require 'digest'
require 'fileutils'
require 'net/http'
require 'time'
require 'uri'

# RuboCop prints the message of what goes wrong.
begin
toplevel, url, relative = ARGV
root = ENV.fetch('RUBOCOP_CACHE_ROOT', nil)
root ||= begin
  text = toplevel.empty? ? '' : File.read(toplevel)
  if text.include?('CacheRootDirectory')
    require 'erb'
    require 'yaml'
    yaml = YAML.safe_load(ERB.new(text).result, permitted_classes: [Regexp, Symbol], aliases: true)
    yaml.is_a?(Hash) ? yaml.dig('AllCops', 'CacheRootDirectory') : nil
  end
end
root ||= if ENV.key?('XDG_CACHE_HOME')
           File.join(ENV.fetch('XDG_CACHE_HOME'), Process.uid.to_s)
         else
           File.join(File.realpath(Dir.home), '.cache')
         end
cache_root = File.join(root, 'rubocop_cache')

parse = lambda do |text|
  URI.parse(text)
rescue URI::InvalidURIError
  abort "Failed to resolve configuration: '#{text}' is not a valid URI"
end
uri = parse.(url)
if relative
  uri = uri.dup
  uri.path.gsub!(%r{/[^/]*$}, "/#{relative.delete_prefix('./')}")
  uri = parse.(uri.to_s)
end

filename = File.basename(uri.path).gsub(/\.ya?ml\z/i, '').byteslice(0, 217).scrub('')
cache_path = File.expand_path("#{filename}-#{Digest::MD5.hexdigest(uri.to_s)}.yml", cache_root)
exists = File.exist?(cache_path)
expired = !exists || (Time.now - File.stat(cache_path).mtime).to_f / (24 * 60 * 60) > 1

cloned_url = lambda do
  clone = uri.clone
  clone.user = nil if clone.user
  clone.password = nil if clone.password
  clone
end

request = lambda do |target, limit, &block|
  raise ArgumentError, 'HTTP redirect too deep' if limit.zero?

  http = Net::HTTP.new(target.hostname, target.port)
  http.use_ssl = target.instance_of?(URI::HTTPS)
  get = Net::HTTP::Get.new(target.request_uri)
  get.basic_auth(target.user, target.password) if target.user
  get['If-Modified-Since'] = File.stat(cache_path).mtime.rfc2822 if exists
  response = begin
    http.request(get)
  rescue SocketError => e
    e
  end
  case response
  when Net::HTTPSuccess, Net::HTTPNotModified, SocketError
    block.(response)
  when Net::HTTPRedirection
    request.(URI.join(target, response['location']), limit - 1, &block)
  else
    begin
      response.error!
    rescue StandardError => e
      abort "#{e.message} while downloading remote config file #{cloned_url.()}"
    end
  end
end

if expired
  request.(uri, 10) do |response|
    next if response.is_a?(Net::HTTPNotModified)
    next if response.is_a?(SocketError)

    FileUtils.mkdir_p(File.dirname(cache_path))
    File.write(cache_path, response.body)
  end
end
puts uri
puts cache_path
rescue StandardError, ScriptError => e
  abort e.message
end
"##;

/// RuboCop's `Config#base_dir_for_path_parameters`: the folder of a
/// `.rubocop*` file other than `~/.rubocop.yml`, else the current directory.
pub(crate) fn base_dir_for_path_parameters(
    path: &Path,
    home: Option<&Path>,
    cwd: &Path,
) -> PathBuf {
    let rubocop_file = path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with(".rubocop"));
    let home_file = home.is_some_and(|home| home.join(DOTFILE) == path);
    match path.parent() {
        Some(dir) if rubocop_file && !home_file => dir.to_path_buf(),
        _ => cwd.to_path_buf(),
    }
}

/// RuboCop's `PathUtil.smart_path`.
pub(crate) fn smart_path(path: &Path, cwd: &Path) -> String {
    let text = path.to_string_lossy();
    let base = cwd.to_string_lossy();
    if text.starts_with(&*base) {
        relative_path(&text, &base)
    } else {
        text.into_owned()
    }
}

/// RuboCop's `PathUtil.relative_path(path, base_dir)`.
pub(crate) fn relative_path(path: &str, base_dir: &str) -> String {
    if let Some(rest) = path.strip_prefix(base_dir) {
        // Ruby cuts off one character after the base, not one byte.
        let mut rest = rest.chars();
        rest.next();
        return rest.as_str().to_owned();
    }
    let path = expand_path(path, Path::new(base_dir));
    let from: Vec<&str> = base_dir.split('/').filter(|c| !c.is_empty()).collect();
    let to: Vec<&str> = path.split('/').filter(|c| !c.is_empty()).collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<&str> = vec![".."; from.len() - common];
    parts.extend(&to[common..]);
    if parts.is_empty() {
        ".".to_owned()
    } else {
        parts.join("/")
    }
}

/// Ruby's `File.join` of two parts.
pub(crate) fn file_join(dir: &str, path: &str) -> String {
    format!(
        "{}/{}",
        dir.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

/// RuboCop's `PathUtil.absolute?`.
pub(crate) fn is_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.first() == Some(&b'/')
        || (bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'/')
}

/// `Dir.glob(pattern)` from `cwd`, sorted, as paths relative to it.
fn glob(pattern: &str, cwd: &Path) -> Vec<String> {
    let pattern = pattern.trim_start_matches("./");
    let absolute = is_absolute(pattern);
    // The folder the pattern names before its first wildcard.
    let fixed = pattern
        .split('/')
        .take_while(|part| !is_glob(part))
        .collect::<Vec<_>>()
        .join("/");
    let start = if absolute {
        PathBuf::from(&fixed)
    } else {
        cwd.join(&fixed)
    };
    let depth = if pattern.contains("**") {
        None
    } else {
        Some(pattern.split('/').count() - fixed.split('/').filter(|p| !p.is_empty()).count())
    };
    let mut found: Vec<String> = ignore::WalkBuilder::new(&start)
        .standard_filters(false)
        .max_depth(depth)
        .build()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let shown = if absolute {
                path.to_string_lossy().into_owned()
            } else {
                path.strip_prefix(cwd).ok()?.to_string_lossy().into_owned()
            };
            fnmatch(pattern, &shown, false).then_some(shown)
        })
        .collect();
    found.sort();
    found
}

/// RuboCop's `Config#make_excludes_absolute`.
fn make_excludes_absolute(hash: &mut Map, base_dir: &Path, cwd: &Path) {
    let base = base_dir.to_string_lossy();
    for (_, section) in hash.iter_mut() {
        let Node::Map(section) = section else {
            continue;
        };
        let Some(Node::Seq(excludes)) = get_mut(section, "Exclude") else {
            continue;
        };
        for exclude in excludes {
            if let Node::Str(path) = exclude
                && !is_absolute(path)
            {
                *path = expand_path(&file_join(&base, path), cwd);
            }
        }
    }
}

/// `override_department_setting_for_cops`: a cop that an inheriting file
/// enables in a department that one of the files disables runs.
fn override_department_setting_for_cops(base: &Map, derived: &mut Map) {
    let keys: Vec<String> = derived
        .iter()
        .filter_map(|(key, _)| key.as_str().map(str::to_owned))
        .collect();
    for key in keys {
        let Some((department, _)) = key.rsplit_once('/') else {
            continue;
        };
        if !disabled(derived, department) && !disabled(base, department) {
            continue;
        }
        if let Some(Node::Map(section)) = get_mut(derived, &key)
            && truthy(get(section, "Enabled"))
        {
            set(section, "Enabled", Node::from("override_department"));
        }
    }
}

/// `override_enabled_for_disabled_departments`: the cops that `base`
/// enables in a department that `derived` disables are disabled, unless
/// `derived` says otherwise.
pub(crate) fn override_enabled_for_disabled_departments(base: &Map, derived: &mut Map) {
    let mut cops = Vec::new();
    for (key, _) in derived.iter() {
        let Some(key) = key.as_str() else {
            continue;
        };
        if !disabled(derived, key) {
            continue;
        }
        let prefix = format!("{key}/");
        cops.extend(
            base.iter()
                .filter_map(|(name, _)| name.as_str())
                .filter(|name| name.starts_with(&prefix))
                .map(str::to_owned),
        );
    }
    for cop in cops {
        if dig(base, &Node::from(cop.as_str()), "Enabled") != Some(&Node::Bool(true)) {
            continue;
        }
        let forced = vec![(
            Node::from(cop.as_str()),
            Node::Map(vec![(Node::from("Enabled"), Node::Bool(false))]),
        )];
        *derived = merge(&forced, derived, &MergeOptions::default());
    }
}

/// `fix_include_paths`: the `Include` of a `.rubocop*` file in another
/// folder, made relative to the inheriting file.
fn fix_include_paths(base_path: &Path, hash: &mut Map, path: &Path, key: &Node, value: &Node) {
    let rubocop_file = base_path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with(".rubocop"));
    let (Some(base_dir), Some(derived_dir)) = (base_path.parent(), path.parent()) else {
        return;
    };
    let Node::Map(section) = value else {
        return;
    };
    let Some(Node::Seq(includes)) = get(section, "Include") else {
        return;
    };
    if !rubocop_file {
        return;
    }
    let (base_dir, derived_dir) = (base_dir.to_string_lossy(), derived_dir.to_string_lossy());
    let fixed = includes
        .iter()
        .map(|include| match include {
            Node::Str(include) => {
                Node::Str(relative_path(&file_join(&base_dir, include), &derived_dir))
            }
            other => other.clone(),
        })
        .collect();
    if let Some(Node::Map(section)) = get_node_mut(hash, key) {
        set(section, "Include", Node::Seq(fixed));
    }
}

/// `with_preview_exclude_merge`: under `Preview: true`, `Exclude` lists
/// merge unless `inherit_mode` says otherwise.
pub(crate) fn with_preview_exclude_merge(mode: Option<Node>, preview: bool) -> Option<Node> {
    if !preview {
        return mode;
    }
    let mut mode = match mode {
        Some(Node::Map(mode)) => mode,
        _ => Map::new(),
    };
    let exclude = Node::from("Exclude");
    let names = |which: &str, mode: &Map| array(get(mode, which).unwrap_or(&Node::Null));
    if names("override", &mode).contains(&exclude) || names("merge", &mode).contains(&exclude) {
        return Some(Node::Map(mode));
    }
    let mut merged = names("merge", &mode);
    merged.push(exclude);
    set(&mut mode, "merge", Node::Seq(merged));
    Some(Node::Map(mode))
}

/// `determine_inherit_mode`: a section's own `inherit_mode`, else the file's.
fn determine_inherit_mode(hash: &Map, key: &Node) -> Option<Node> {
    let local = match get_node(hash, key) {
        Some(Node::Map(section)) => get(section, "inherit_mode"),
        _ => None,
    };
    [local, get(hash, "inherit_mode")]
        .into_iter()
        .flatten()
        .find(|mode| truthy(Some(mode)))
        .cloned()
}

/// The options of RuboCop's `ConfigLoaderResolver#merge`.
#[derive(Default)]
pub(crate) struct MergeOptions<'a> {
    pub(crate) inherit_mode: Option<&'a Node>,
    /// A `nil` of `derived` removes the key.
    pub(crate) unset_nil: bool,
}

/// RuboCop's `ConfigLoaderResolver#merge`: `derived` over `base`, hashes
/// merged key by key and arrays joined where `inherit_mode` merges them.
pub(crate) fn merge(base: &Map, derived: &Map, options: &MergeOptions) -> Map {
    let mut result = base.clone();
    for (key, value) in derived {
        set_node(&mut result, key.clone(), value.clone());
    }
    for (key, base_value) in base {
        let Some(derived_value) = get_node(derived, key) else {
            continue;
        };
        if options.unset_nil && derived_value.is_null() {
            remove_node(&mut result, key);
        } else if let (Node::Map(base_section), Node::Map(derived_section)) =
            (base_value, derived_value)
        {
            let merged = merge(base_section, derived_section, options);
            set_node(&mut result, key.clone(), Node::Map(merged));
        } else if should_union(derived, base, options.inherit_mode, key) {
            let joined = union(array(base_value), array(derived_value));
            set_node(&mut result, key.clone(), Node::Seq(joined));
        }
    }
    result
}

/// `should_union?`: whether the lists of `key` in `base` and `derived` are
/// joined.
pub(crate) fn should_union(
    derived: &Map,
    base: &Map,
    root_mode: Option<&Node>,
    key: &Node,
) -> bool {
    let is_list = |map: &Map| matches!(get_node(map, key), Some(Node::Seq(_)));
    if !is_list(base) && !is_list(derived) {
        return false;
    }
    for mode in [get(derived, "inherit_mode"), get(base, "inherit_mode")] {
        if mode_names(mode, "override", key) {
            return false;
        }
        if mode_names(mode, "merge", key) {
            return true;
        }
    }
    mode_names(root_mode, "merge", key)
}

/// `mode && mode[which]&.include?(key)`.
fn mode_names(mode: Option<&Node>, which: &str, key: &Node) -> bool {
    let Some(Node::Map(mode)) = mode else {
        return false;
    };
    match (get(mode, which), key) {
        (Some(Node::Seq(names)), key) => names.contains(key),
        (Some(Node::Str(names)), Node::Str(key)) => names.contains(key.as_str()),
        _ => false,
    }
}

/// Ruby's `Array#|`.
pub(crate) fn union(first: Vec<Node>, second: Vec<Node>) -> Vec<Node> {
    let mut joined: Vec<Node> = Vec::new();
    for node in first.into_iter().chain(second) {
        if !joined.contains(&node) {
            joined.push(node);
        }
    }
    joined
}

/// Ruby's `Array(value)`.
pub(crate) fn array(value: &Node) -> Vec<Node> {
    match value {
        Node::Null => Vec::new(),
        Node::Seq(items) => items.clone(),
        Node::Map(pairs) => pairs
            .iter()
            .map(|(key, value)| Node::Seq(vec![key.clone(), value.clone()]))
            .collect(),
        other => vec![other.clone()],
    }
}

/// A string, or a symbol's name, as `File.join` and `Gem` take them.
fn scalar_string(node: &Node) -> Option<String> {
    match node {
        Node::Str(text) | Node::Sym(text) => Some(text.clone()),
        _ => None,
    }
}

/// Ruby's truthiness of a value that may be missing.
pub(crate) fn truthy(node: Option<&Node>) -> bool {
    !matches!(node, None | Some(Node::Null | Node::Bool(false)))
}

/// `hash[department]['Enabled'] == false` for a hash section.
fn disabled(hash: &Map, department: &str) -> bool {
    matches!(get(hash, department), Some(Node::Map(section)) if get(section, "Enabled") == Some(&Node::Bool(false)))
}

/// `hash.dig(key, inner)` for a hash section.
pub(crate) fn dig<'a>(hash: &'a [(Node, Node)], key: &Node, inner: &str) -> Option<&'a Node> {
    match get_node(hash, key)? {
        Node::Map(section) => get(section, inner),
        _ => None,
    }
}

/// The value of the string key `key`.
pub(crate) fn get<'a>(map: &'a [(Node, Node)], key: &str) -> Option<&'a Node> {
    map.iter()
        .find(|(name, _)| matches!(name, Node::Str(name) if name == key))
        .map(|(_, value)| value)
}

fn get_mut<'a>(map: &'a mut Map, key: &str) -> Option<&'a mut Node> {
    map.iter_mut()
        .find(|(name, _)| matches!(name, Node::Str(name) if name == key))
        .map(|(_, value)| value)
}

pub(crate) fn get_node<'a>(map: &'a [(Node, Node)], key: &Node) -> Option<&'a Node> {
    map.iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

fn get_node_mut<'a>(map: &'a mut Map, key: &Node) -> Option<&'a mut Node> {
    map.iter_mut()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

/// `map[key] = value`: in place when the key is there, else last.
pub(crate) fn set(map: &mut Map, key: &str, value: Node) {
    set_node(map, Node::from(key), value);
}

pub(crate) fn set_node(map: &mut Map, key: Node, value: Node) {
    match get_node_mut(map, &key) {
        Some(slot) => *slot = value,
        None => map.push((key, value)),
    }
}

pub(crate) fn remove(map: &mut Map, key: &str) -> Option<Node> {
    remove_node(map, &Node::from(key))
}

fn remove_node(map: &mut Map, key: &Node) -> Option<Node> {
    let index = map.iter().position(|(name, _)| name == key)?;
    Some(map.remove(index).1)
}

impl From<&str> for Node {
    fn from(text: &str) -> Self {
        Node::Str(text.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_path_cuts_one_character_after_the_base() {
        assert_eq!(relative_path("/x/ab/c.rb", "/x/ab"), "c.rb");
        // RuboCop's string-prefix quirk, with a character of two bytes.
        assert_eq!(relative_path("/x/abé/c.rb", "/x/ab"), "/c.rb");
        assert_eq!(
            smart_path(Path::new("/x/abé/c.rb"), Path::new("/x/ab")),
            "/c.rb"
        );
        assert_eq!(
            smart_path(Path::new("/y/c.rb"), Path::new("/x/ab")),
            "/y/c.rb"
        );
    }

    #[test]
    fn the_copies_of_rubocops_configs_match_the_pinned_ones() {
        let Some(src) = std::env::var_os("RUBOCOP_SRC") else {
            return;
        };
        let config = Path::new(&src).join("config");
        let read = |name: &str| std::fs::read_to_string(config.join(name)).unwrap();
        assert_eq!(DEFAULT_YML, read("default.yml"));
        assert_eq!(
            include_str!("rubocop/obsoletion.yml"),
            read("obsoletion.yml")
        );
    }

    #[test]
    fn the_copy_of_the_performance_plugins_defaults_matches_the_pinned_one() {
        let Some(src) = std::env::var_os("RUBOCOP_PERFORMANCE_SRC") else {
            return;
        };
        let pinned = std::fs::read_to_string(Path::new(&src).join("config/default.yml")).unwrap();
        assert_eq!(PERFORMANCE_YML, pinned);
        // Its departments are not cops.
        let cops = plugin_cops(crate::cops::performance::PLUGIN);
        assert_eq!(cops.len(), 52);
        assert_eq!(plugin_cop_enabled("Performance/Count"), Some("true"));
        assert_eq!(
            plugin_cop_enabled("Performance/MapCompact"),
            Some("pending")
        );
        assert_eq!(plugin_cop_enabled("Performance/Casecmp"), Some("false"));
        assert_eq!(plugin_cop_enabled("Style/Alias"), None);
        // The registry order of its cops, as its `performance.rb` registers them.
        let registers =
            std::fs::read_to_string(Path::new(&src).join("lib/rubocop/cop/performance.rb"))
                .unwrap();
        let required: Vec<String> = registers
            .lines()
            .filter_map(|line| line.trim().strip_prefix("register_cop :"))
            .filter_map(|rest| rest.split(',').next())
            .map(|name| format!("Performance/{name}"))
            .collect();
        assert_eq!(crate::cops::performance::NAMES, required);
        let mut names: Vec<&str> = cops.iter().map(|(name, _)| name.as_str()).collect();
        names.sort_unstable();
        let mut sorted = crate::cops::performance::NAMES.to_vec();
        sorted.sort_unstable();
        assert_eq!(names, sorted);
    }

    #[test]
    fn the_cops_own_correction_safety_is_rubocops_default() {
        // A `.rubocop.yml` run reads `Safe` and `SafeAutoCorrect` from the
        // defaults, which must say what each cop's `safe_fixes` says.
        let performance = plugin_defaults(crate::cops::performance::PLUGIN).unwrap();
        let registry = crate::cops::Registry::new();
        let cops = registry.cops().iter().map(|cop| cop.as_ref());
        let plugin = crate::cops::performance::cops();
        let mut wrong = Vec::new();
        for cop in cops.chain(plugin.iter().map(|cop| cop.as_ref())) {
            if !cop.safe_fixes() && !cop.unsafe_fixes() {
                continue;
            }
            let section = match get(default_config(), cop.name()).or(get(&performance, cop.name()))
            {
                Some(Node::Map(section)) => section,
                _ => panic!("{} has no defaults", cop.name()),
            };
            let safe = |key| get(section, key).is_none_or(|value| truthy(Some(value)));
            if cop.safe_fixes() != (safe("Safe") && safe("SafeAutoCorrect")) {
                wrong.push(cop.name());
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// The config at `files[0]`, loaded with `files` in a folder that is the
    /// current directory, and the folder.
    fn load_files(files: &[(&str, &str)]) -> (Loaded, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        for (name, text) in files {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let loaded = load(&root.join(files[0].0), &root, &Registry::new(), true).unwrap();
        (loaded, dir)
    }

    fn section<'a>(hash: &'a Map, name: &str) -> &'a Map {
        match get(hash, name) {
            Some(Node::Map(section)) => section,
            other => panic!("{name}: {other:?}"),
        }
    }

    fn strings(node: Option<&Node>) -> Vec<String> {
        array(node.unwrap_or(&Node::Null))
            .iter()
            .filter_map(|n| n.as_str().map(str::to_owned))
            .collect()
    }

    #[test]
    fn an_inheriting_file_replaces_lists_unless_inherit_mode_merges_them() {
        let todo = "Lint/Debugger:\n  Exclude:\n    - a.rb\n  Enabled: true\n";
        let (loaded, dir) = load_files(&[
            (
                ".rubocop.yml",
                "inherit_from: .rubocop_todo.yml\nLint/Debugger:\n  Exclude:\n    - b.rb\n",
            ),
            (".rubocop_todo.yml", todo),
        ]);
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let debugger = section(&loaded.hash, "Lint/Debugger");
        assert_eq!(
            strings(get(debugger, "Exclude")),
            [format!("{}/b.rb", root.display())]
        );
        assert_eq!(get(debugger, "Enabled"), Some(&Node::Bool(true)));

        let (loaded, dir) = load_files(&[
            (
                ".rubocop.yml",
                "inherit_from: .rubocop_todo.yml\ninherit_mode:\n  merge:\n    - Exclude\nLint/Debugger:\n  Exclude:\n    - b.rb\n",
            ),
            (".rubocop_todo.yml", todo),
        ]);
        let root = std::fs::canonicalize(dir.path()).unwrap();
        assert_eq!(
            strings(get(section(&loaded.hash, "Lint/Debugger"), "Exclude")),
            [
                format!("{}/a.rb", root.display()),
                format!("{}/b.rb", root.display())
            ]
        );
    }

    #[test]
    fn excludes_are_relative_to_the_rubocop_file_that_names_them() {
        let (loaded, dir) = load_files(&[
            (
                "sub/.rubocop.yml",
                "inherit_from:\n  - ../config/base.yml\n  - ../.rubocop_base.yml\n",
            ),
            (
                "config/base.yml",
                "Style/Documentation:\n  Exclude:\n    - x.rb\n",
            ),
            (
                ".rubocop_base.yml",
                "Lint/Debugger:\n  Exclude:\n    - y.rb\n  Include:\n    - 'lib/**/*'\n",
            ),
        ]);
        let root = std::fs::canonicalize(dir.path()).unwrap();
        // A file not named `.rubocop*` has paths relative to the current
        // directory; another's are relative to its folder.
        assert_eq!(
            strings(get(section(&loaded.hash, "Style/Documentation"), "Exclude")),
            [format!("{}/x.rb", root.display())]
        );
        let debugger = section(&loaded.hash, "Lint/Debugger");
        assert_eq!(
            strings(get(debugger, "Exclude")),
            [format!("{}/y.rb", root.display())]
        );
        // `fix_include_paths`: relative to the inheriting file.
        assert_eq!(strings(get(debugger, "Include")), ["../lib/**/*"]);
    }

    #[test]
    fn a_cop_enabled_in_a_disabled_department_overrides_it() {
        let (loaded, _dir) = load_files(&[
            (
                ".rubocop.yml",
                "inherit_from: base.yml\nLint/Debugger:\n  Enabled: true\n",
            ),
            (
                "base.yml",
                "Lint:\n  Enabled: false\nLint/Void:\n  Enabled: true\n",
            ),
        ]);
        let enabled = |name| get(section(&loaded.hash, name), "Enabled").cloned();
        assert_eq!(
            enabled("Lint/Debugger"),
            Some(Node::from("override_department"))
        );
        assert_eq!(enabled("Lint/Void"), Some(Node::Bool(true)));
    }

    #[test]
    fn short_and_misplaced_cop_names_are_qualified_with_a_warning() {
        let (loaded, _dir) = load_files(&[(
            ".rubocop.yml",
            "Debugger:\n  Enabled: false\nStyle/Void:\n  Enabled: false\nRails/SafeNavigation:\n  Enabled: false\n",
        )]);
        // Without rubocop-rails, RuboCop takes its cop for the core one.
        let names: Vec<_> = loaded.hash.iter().filter_map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            names,
            ["Lint/Debugger", "Lint/Void", "Style/SafeNavigation"]
        );
        assert_eq!(
            loaded.warnings,
            [
                ".rubocop.yml: Warning: no department given for Debugger.",
                ".rubocop.yml: Warning: Style/Void has the wrong namespace - replace it with Lint/Void",
                ".rubocop.yml: Warning: Rails/SafeNavigation has the wrong namespace - replace it with Style/SafeNavigation"
            ]
        );
    }

    #[test]
    fn a_parent_configs_excludes_join_an_all_cops_section() {
        let (loaded, dir) = load_files(&[
            ("sub/.rubocop.yml", "AllCops:\n  NewCops: enable\n"),
            (".rubocop.yml", "AllCops:\n  Exclude:\n    - gen/**/*\n"),
            ("Gemfile", ""),
        ]);
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let all_cops = section(&loaded.hash, "AllCops");
        assert_eq!(
            strings(get(all_cops, "Exclude")),
            [format!("{}/gen/**/*", root.display())]
        );
        // Without an `AllCops` section, RuboCop adds them to a hash it drops.
        let (loaded, _dir) = load_files(&[
            ("sub/.rubocop.yml", "Lint/Debugger:\n  Enabled: false\n"),
            (".rubocop.yml", "AllCops:\n  Exclude:\n    - gen/**/*\n"),
            ("Gemfile", ""),
        ]);
        assert!(get(&loaded.hash, "AllCops").is_none());
    }

    #[test]
    fn the_config_is_found_up_to_the_project_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join("app/lib")).unwrap();
        std::fs::write(root.join("Gemfile"), "").unwrap();
        std::fs::write(root.join(DOTFILE), "").unwrap();
        let found = find(&root.join("app/lib"), &root.join("app"));
        assert_eq!(found, Some(root.join(DOTFILE)));
        std::fs::write(root.join("app").join(DOTFILE), "").unwrap();
        assert_eq!(
            find(&root.join("app/lib"), &root),
            Some(root.join("app").join(DOTFILE))
        );
    }

    #[test]
    fn merge_follows_rubocops_resolver() {
        let map = |pairs: &[(&str, Node)]| -> Map {
            pairs
                .iter()
                .map(|(k, v)| (Node::from(*k), v.clone()))
                .collect()
        };
        let list = |items: &[&str]| Node::Seq(items.iter().map(|i| Node::from(*i)).collect());
        let base = map(&[("Exclude", list(&["a", "b"])), ("Max", Node::Int(1))]);
        let derived = map(&[("Exclude", list(&["b", "c"])), ("Max", Node::Null)]);
        let merged = merge(&base, &derived, &MergeOptions::default());
        assert_eq!(get(&merged, "Exclude"), Some(&list(&["b", "c"])));
        assert_eq!(get(&merged, "Max"), Some(&Node::Null));
        let mode = Node::Map(map(&[("merge", list(&["Exclude"]))]));
        let options = MergeOptions {
            inherit_mode: Some(&mode),
            unset_nil: true,
        };
        let merged = merge(&base, &derived, &options);
        assert_eq!(get(&merged, "Exclude"), Some(&list(&["a", "b", "c"])));
        assert_eq!(get(&merged, "Max"), None);
        assert_eq!(relative_path("/a/b/c", "/a/b"), "c");
        assert_eq!(relative_path("/a/x/c", "/a/b"), "../x/c");
    }
}
