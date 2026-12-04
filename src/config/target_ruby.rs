//! RuboCop's `TargetRuby#version`, the target Ruby version that RuboCop
//! finds for a config, as Gemspec/RequiredRubyVersion compares with it. Its
//! sources, in order: `RUBOCOP_TARGET_RUBY_VERSION`, `TargetRubyVersion`,
//! the project's gemspec, `.ruby-version`, `mise.toml`, `.tool-versions`,
//! the Bundler lock file, and 2.7.

use std::path::{Path, PathBuf};

use regex::Regex;
use ruby_prism::Node;

use crate::cops::walk::{NodeVisitor, walk};

/// The Ruby versions RuboCop 1.92 knows, oldest first.
pub(crate) const KNOWN_RUBIES: &[f64] = &[
    2.0, 2.1, 2.2, 2.3, 2.4, 2.5, 2.6, 2.7, 3.0, 3.1, 3.2, 3.3, 3.4, 4.0, 4.1,
];

/// Whether RuboCop knows `version` (`check_target_ruby`): what
/// `ruby_version` takes.
pub(crate) fn known(version: f64) -> bool {
    KNOWN_RUBIES.contains(&version)
}

/// RuboCop's `TargetRuby::DEFAULT_VERSION`.
const DEFAULT_VERSION: f64 = 2.7;

/// RuboCop's `TargetRuby`: the version and its source's name.
pub(crate) struct Target {
    pub version: f64,
    /// `Source#name`, as `check_target_ruby` names it.
    pub source: String,
}

impl Target {
    /// `check_target_ruby`: RuboCop's error for a version it does not know.
    pub(crate) fn check(&self) -> anyhow::Result<()> {
        let version = self.version;
        if KNOWN_RUBIES.contains(&version) {
            return Ok(());
        }
        let supported: Vec<String> = KNOWN_RUBIES.iter().map(|v| format!("{v:?}")).collect();
        let source = &self.source;
        if let Some((_, last)) = OBSOLETE_RUBIES.iter().find(|(o, _)| *o == version) {
            anyhow::bail!(
                "RuboCop found unsupported Ruby version {version:?} in {source}. {version:?}-compatible analysis was dropped after version {last}.\nSupported versions: {}",
                supported.join(", ")
            );
        }
        anyhow::bail!(
            "RuboCop found unknown Ruby version {version:?} in {source}.\nSupported versions: {}",
            supported.join(", ")
        )
    }
}

/// RuboCop's error for a target that its parser engine does not parse
/// (`ProcessedSource#parser_class`), which a Ruby file of the config raises.
/// `default` is the `parser` gem before 3.3 and Prism from 3.3.
pub(crate) fn parser_error(version: f64, engine: &str) -> Option<String> {
    if !["default", "parser_whitequark", "parser_prism", "prism"].contains(&engine) {
        return Some(format!(
            "The keyword argument `parser_engine` accepts `default`, `parser_whitequark`, `parser_prism`, or `prism`, but `{engine}` was passed."
        ));
    }
    let parser = engine == "parser_whitequark" || (engine == "default" && version < 3.3);
    if parser {
        const PARSER: &[f64] = &[
            1.9, 2.0, 2.1, 2.2, 2.3, 2.4, 2.5, 2.6, 2.7, 2.8, 3.0, 3.1, 3.2, 3.3, 3.4,
        ];
        (!PARSER.contains(&version)).then(|| {
            format!("RuboCop supports target Ruby versions 3.4 and below with `parser`. Specified target Ruby version: {version:?}")
        })
    } else {
        (![3.3, 3.4, 3.5, 4.0, 4.1].contains(&version)).then(|| {
            format!("RuboCop supports target Ruby versions 3.3 and above with Prism. Specified target Ruby version: {version:?}")
        })
    }
}

/// The Ruby versions that RuboCop no longer supports, with the last RuboCop
/// version that did.
const OBSOLETE_RUBIES: &[(f64, &str)] = &[
    (1.9, "0.41"),
    (2.0, "0.50"),
    (2.1, "0.57"),
    (2.2, "0.68"),
    (2.3, "0.81"),
    (2.4, "1.12"),
    (2.5, "1.28"),
    (2.6, "1.50"),
];

/// The target version, with its source, of a config shown as `shown` whose
/// `TargetRubyVersion` is `declared`, with its paths relative to `base_dir`,
/// in a run from `cwd`. `prism` is `ParserEngine: parser_prism`, with which
/// RuboCop reads the gemspec as Ruby 3.3 instead of 2.7.
pub(crate) fn target(
    declared: Option<f64>,
    shown: &str,
    base_dir: &Path,
    cwd: &Path,
    prism: bool,
) -> Target {
    let found = |version: f64, source: String| Target { version, source };
    if let Ok(text) = std::env::var("RUBOCOP_TARGET_RUBY_VERSION") {
        return found(
            to_f(&text),
            "`RUBOCOP_TARGET_RUBY_VERSION` environment variable".into(),
        );
    }
    if let Some(version) = declared {
        return found(
            version,
            format!("`TargetRubyVersion` parameter (in {shown})"),
        );
    }
    // A deep gemspec recurses as deep as the walk of the cops.
    let gemspec = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(crate::cops::depth::STACK_SIZE)
            .spawn_scoped(scope, || gemspec(base_dir, cwd, prism))
            .ok()?
            .join()
            .ok()
            .flatten()
    });
    if let Some((version, file)) = gemspec {
        return found(
            version,
            format!("`required_ruby_version` parameter (in {})", file.display()),
        );
    }
    for (name, pattern) in [
        (".ruby-version", r"\A(?:ruby-)?(\d+\.\d+)"),
        ("mise.toml", r#"(?m)^ruby = ["'](\d+\.\d+)"#),
        (".tool-versions", r"(?m)^(?:ruby )(\d+\.\d+)"),
    ] {
        if let Some(version) = version_file(base_dir, name, pattern) {
            return found(version, format!("`{name}`"));
        }
    }
    if let Some((version, file)) = lock_file(base_dir) {
        return found(version, format!("`{}`", file.display()));
    }
    found(DEFAULT_VERSION, "default".into())
}

/// Ruby's `String#to_f`.
pub(crate) fn to_f(text: &str) -> f64 {
    let text = text.trim_start();
    let mut end = 0;
    let mut dot = false;
    for (index, c) in text.char_indices() {
        match c {
            '0'..='9' => end = index + 1,
            '.' if !dot => dot = true,
            '-' | '+' if index == 0 => {}
            _ => break,
        }
    }
    text[..end].parse().unwrap_or(0.0)
}

/// `find_file_upwards(name, dir)`, to the root.
fn find_upwards(name: &str, dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .map(|dir| dir.join(name))
        .find(|file| file.exists())
}

/// `RubyVersionFile`, `MiseTomlFile` and `ToolVersionsFile`.
fn version_file(base_dir: &Path, name: &str, pattern: &str) -> Option<f64> {
    let file = find_upwards(name, base_dir).filter(|file| file.is_file())?;
    let text = std::fs::read_to_string(file).ok()?;
    let captures = Regex::new(pattern).ok()?.captures(&text)?;
    Some(to_f(captures.get(1)?.as_str()))
}

/// `BundlerLockFile`: the `RUBY VERSION` of `Gemfile.lock`, else of
/// `gems.locked`.
fn lock_file(base_dir: &Path) -> Option<(f64, PathBuf)> {
    let file = ["Gemfile.lock", "gems.locked"]
        .iter()
        .find_map(|name| find_upwards(name, base_dir))?;
    let text = std::fs::read_to_string(&file).ok()?;
    let section = Regex::new(r"^\s*RUBY\s*VERSION\s*$").ok()?;
    let version = Regex::new(r"^\s*ruby\s+(\d+\.\d+)[p.\d]*\s*$").ok()?;
    let mut in_section = false;
    for line in text.lines() {
        in_section |= section.is_match(line);
        if in_section && let Some(captures) = version.captures(line) {
            return Some((to_f(captures.get(1)?.as_str()), file));
        }
    }
    None
}

/// `GemspecFile`: the oldest known Ruby that the `required_ruby_version` of
/// the gemspec takes, the only one in the first folder from `base_dir` up
/// to the project root that has exactly one, and the gemspec.
fn gemspec(base_dir: &Path, cwd: &Path, prism: bool) -> Option<(f64, PathBuf)> {
    let root = super::rubocop::project_root(cwd);
    let mut file = None;
    for dir in base_dir.ancestors() {
        let mut candidates: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    // `Pathname.glob("*.gemspec")`: not a hidden file.
                    .filter(|path| {
                        path.extension().is_some_and(|ext| ext == "gemspec")
                            && !path
                                .file_name()
                                .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
                    })
                    .collect()
            })
            .unwrap_or_default();
        if candidates.len() == 1 {
            file = candidates.pop();
            break;
        }
        if root.as_deref() == Some(dir) {
            break;
        }
    }
    let file = file?;
    let source = std::fs::read(&file).ok()?;
    let result = ruby_prism::parse(&source);
    if result.errors().next().is_some() {
        return None;
    }
    crate::cops::depth::check(&result.node().as_program_node()?).ok()?;
    // RuboCop's default engine reads it as Ruby 2.7, which rejects these.
    if !prism && newer_than_2_7(&result.node()) {
        return None;
    }
    let requirements = required_ruby_version(&result.node())?;
    Some((minimal_known_ruby(&requirements)?, file))
}

/// Whether `root` has syntax that Ruby 2.7 rejects: an endless method, a
/// value left out of a hash or keyword argument, an anonymous `*`, `**` or
/// `&` argument or `&` parameter, or a rightward pattern match.
fn newer_than_2_7(root: &Node<'_>) -> bool {
    struct Finder(bool);
    impl<'pr> NodeVisitor<'pr> for Finder {
        fn enter(&mut self, node: Node<'pr>) {
            // An anonymous `**` and a left-out value, in a hash or keywords.
            let pairs = |elements: ruby_prism::NodeList<'pr>| {
                elements.iter().any(|element| {
                    element
                        .as_assoc_splat_node()
                        .is_some_and(|splat| splat.value().is_none())
                        || element
                            .as_assoc_node()
                            .is_some_and(|pair| pair.value().as_implicit_node().is_some())
                })
            };
            self.0 |= node
                .as_def_node()
                .is_some_and(|def| def.equal_loc().is_some())
                || node
                    .as_hash_node()
                    .is_some_and(|hash| pairs(hash.elements()))
                || node
                    .as_keyword_hash_node()
                    .is_some_and(|hash| pairs(hash.elements()))
                || node.as_arguments_node().is_some_and(|arguments| {
                    arguments.arguments().iter().any(|argument| {
                        argument
                            .as_splat_node()
                            .is_some_and(|splat| splat.expression().is_none())
                    })
                })
                || node
                    .as_block_argument_node()
                    .is_some_and(|block| block.expression().is_none())
                || node
                    .as_block_parameter_node()
                    .is_some_and(|block| block.name().is_none())
                || node.as_match_required_node().is_some();
        }
    }
    let mut finder = Finder(false);
    walk(&mut finder, root);
    finder.0
}

/// The requirements of the first `required_ruby_version=` of a gemspec
/// (`version_from_right_hand_side`).
fn required_ruby_version(root: &Node<'_>) -> Option<Vec<String>> {
    struct Finder(Option<Option<Vec<String>>>);
    impl<'pr> NodeVisitor<'pr> for Finder {
        fn enter(&mut self, node: Node<'pr>) {
            if self.0.is_some() {
                return;
            }
            let Some(call) = node.as_call_node() else {
                return;
            };
            if call.name().as_slice() != b"required_ruby_version="
                || call.block().is_some()
                || call.is_safe_navigation()
            {
                return;
            }
            let arguments: Vec<Node<'pr>> = call
                .arguments()
                .map(|a| a.arguments().iter().collect())
                .unwrap_or_default();
            if let [value] = arguments.as_slice() {
                self.0 = Some(right_hand_side(value));
            }
        }
    }
    let mut finder = Finder(None);
    walk(&mut finder, root);
    finder.0.flatten()
}

/// `version_from_right_hand_side`: a string, an array of strings, or
/// `Gem::Requirement.new` of strings or an array of them, frozen or not.
fn right_hand_side(value: &Node<'_>) -> Option<Vec<String>> {
    let string = |node: &Node<'_>| {
        node.as_string_node()
            .map(|s| String::from_utf8_lossy(s.unescaped()).into_owned())
    };
    let frozen = |node: &Node<'_>| {
        string(node).or_else(|| {
            let call = node.as_call_node()?;
            (call.name().as_slice() == b"freeze" && call.arguments().is_none())
                .then(|| call.receiver())
                .flatten()
                .and_then(|receiver| string(&receiver))
        })
    };
    if let Some(text) = string(value) {
        return Some(vec![text]);
    }
    if let Some(array) = value.as_array_node() {
        return array.elements().iter().map(|e| string(&e)).collect();
    }
    let call = value.as_call_node()?;
    let receiver = call.receiver()?;
    let gem_requirement = call.name().as_slice() == b"new"
        && receiver.as_constant_path_node().is_some_and(|path| {
            path.name().is_some_and(|n| n.as_slice() == b"Requirement")
                && path.parent().is_some_and(|parent| {
                    parent
                        .as_constant_read_node()
                        .is_some_and(|c| c.name().as_slice() == b"Gem")
                        || parent
                            .as_constant_path_node()
                            .is_some_and(|p| p.name().is_some_and(|n| n.as_slice() == b"Gem"))
                })
        });
    if !gem_requirement {
        return None;
    }
    let arguments: Vec<Node<'_>> = call
        .arguments()
        .map(|a| a.arguments().iter().collect())
        .unwrap_or_default();
    // `{$str+ | (send $str :freeze)+ | (array $str+) | (array (send $str
    // :freeze)+)}`: one or more strings, all frozen or none.
    let strings = |nodes: &[Node<'_>]| -> Option<Vec<String>> {
        if nodes.is_empty() {
            return None;
        }
        nodes
            .iter()
            .map(string)
            .collect::<Option<Vec<_>>>()
            .or_else(|| {
                nodes
                    .iter()
                    .map(|node| {
                        node.as_string_node()
                            .is_none()
                            .then(|| frozen(node))
                            .flatten()
                    })
                    .collect()
            })
    };
    match arguments.as_slice() {
        [array] if array.as_array_node().is_some() => {
            let elements: Vec<Node<'_>> = array.as_array_node()?.elements().iter().collect();
            strings(&elements)
        }
        many => strings(many),
    }
}

/// `find_minimal_known_ruby`: the oldest known Ruby `v` whose `v.99`
/// satisfies every requirement.
fn minimal_known_ruby(requirements: &[String]) -> Option<f64> {
    let parsed: Vec<(String, Version)> = requirements
        .iter()
        .map(|text| parse_requirement(text))
        .collect::<Option<_>>()?;
    KNOWN_RUBIES.iter().copied().find(|known| {
        let version = parse_version(&format!("{known:?}.99")).unwrap_or_default();
        parsed
            .iter()
            .all(|(op, wanted)| satisfies(&version.segments, op, wanted))
    })
}

/// A `Gem::Version`: its numbers up to the first letters, and whether it
/// has letters, which make it a prerelease (`3.0.0.preview1`, `3.2.0-rc1`).
#[derive(Default)]
struct Version {
    segments: Vec<u64>,
    prerelease: bool,
}

/// A `Gem::Requirement` string: its operator and version.
fn parse_requirement(text: &str) -> Option<(String, Version)> {
    let text = text.trim();
    let op = ["~>", ">=", "<=", "!=", "=", ">", "<"]
        .iter()
        .find(|op| text.starts_with(**op))
        .copied()
        .unwrap_or("=");
    let rest = text.strip_prefix(op).unwrap_or(text).trim();
    Some((op.to_owned(), parse_version(rest)?))
}

/// A version that `Gem::Version` takes, as its segments
/// (`scan(/[0-9]+|[a-z]+/i)`) give it.
fn parse_version(text: &str) -> Option<Version> {
    static PATTERN: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
        Regex::new(r"\A[0-9]+(?:\.[0-9a-zA-Z]+)*(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?\z")
            .expect("a valid pattern")
    });
    if !PATTERN.is_match(text) {
        return None;
    }
    let mut version = Version::default();
    let mut digits = String::new();
    for c in text.chars().chain(std::iter::once('.')) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        if !digits.is_empty() {
            if !version.prerelease {
                version.segments.push(digits.parse().ok()?);
            }
            digits.clear();
        }
        // `-` is `.pre.`: a prerelease.
        if c.is_ascii_alphabetic() || c == '-' {
            version.prerelease = true;
        }
    }
    Some(version)
}

fn compare(a: &[u64], b: &[u64]) -> std::cmp::Ordering {
    let length = a.len().max(b.len());
    let at = |v: &[u64], i: usize| v.get(i).copied().unwrap_or(0);
    (0..length)
        .map(|i| at(a, i).cmp(&at(b, i)))
        .find(|ordering| ordering.is_ne())
        .unwrap_or(std::cmp::Ordering::Equal)
}

/// Whether a release `version` satisfies `op wanted`: a release that
/// `wanted`'s numbers lead to is newer than its prerelease.
fn satisfies(version: &[u64], op: &str, wanted: &Version) -> bool {
    use std::cmp::Ordering::{Equal, Greater, Less};
    let ordering = match compare(version, &wanted.segments) {
        Equal if wanted.prerelease => Greater,
        ordering => ordering,
    };
    let wanted = &wanted.segments;
    match op {
        "=" => ordering == Equal,
        "!=" => ordering != Equal,
        ">" => ordering == Greater,
        "<" => ordering == Less,
        ">=" => ordering != Less,
        "<=" => ordering != Greater,
        // `~> 3.1` is `>= 3.1` and `< 4`: Gem::Version#bump.
        _ => {
            let mut bump = wanted.to_vec();
            if bump.len() > 1 {
                bump.pop();
            }
            if let Some(last) = bump.last_mut() {
                *last += 1;
            }
            ordering != Less && compare(version, &bump) == Less
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The target version, as Ruby's `Float#to_s` writes it.
    fn target_ruby_version(
        declared: Option<f64>,
        base_dir: &Path,
        cwd: &Path,
        prism: bool,
    ) -> String {
        format!("{:?}", target(declared, "", base_dir, cwd, prism).version)
    }

    fn known(requirements: &[&str]) -> Option<f64> {
        let owned: Vec<String> = requirements.iter().map(|r| (*r).to_owned()).collect();
        minimal_known_ruby(&owned)
    }

    #[test]
    fn the_oldest_known_ruby_that_a_requirement_takes() {
        assert_eq!(known(&[">= 3.1"]), Some(3.1));
        assert_eq!(known(&["~> 3"]), Some(3.0));
        assert_eq!(known(&[">= 3"]), Some(3.0));
        assert_eq!(known(&[">= 1.9"]), Some(2.0));
        assert_eq!(known(&["< 3.0"]), Some(2.0));
        assert_eq!(known(&[">= 4.2"]), None);
        assert_eq!(known(&["~> 3.1.2"]), Some(3.1));
        assert_eq!(known(&[">= 2.7", "< 4"]), Some(2.7));
        assert_eq!(known(&["3.2.1"]), None);
        // Prereleases, as `Gem::Version` orders them.
        assert_eq!(known(&[">= 3.0.0.preview1"]), Some(3.0));
        assert_eq!(known(&[">= 3.2.0-rc1"]), Some(3.2));
        assert_eq!(known(&["~> 3.1.0.rc"]), Some(3.1));
        assert_eq!(known(&["> 3.3.0.a"]), Some(3.3));
        assert_eq!(known(&[">= 2.7, < 4"]), None);
    }

    #[test]
    fn requirement_shapes_and_sources() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
        write("Gemfile", "");
        let gemspec = |value: &str| {
            write(
                "a.gemspec",
                &format!(
                    "Gem::Specification.new do |s|\n  s.required_ruby_version = {value}\nend\n"
                ),
            );
            target(None, "", &root, &root, false).version
        };
        assert_eq!(gemspec("Gem::Requirement.new([])"), 2.7);
        assert_eq!(gemspec("[]"), 2.0);
        assert_eq!(gemspec("Gem::Requirement.new('>= 3.1'.freeze, '< 4')"), 2.7);
        assert_eq!(
            gemspec("Gem::Requirement.new('>= 3.1'.freeze, '< 4'.freeze)"),
            3.1
        );
        assert_eq!(gemspec("'>= 3.2.0-rc1'"), 3.2);
        let found = target(None, "", &root, &root, false);
        assert_eq!(
            found.source,
            format!(
                "`required_ruby_version` parameter (in {})",
                root.join("a.gemspec").display()
            )
        );
        // A hidden gemspec is not one of `*.gemspec`.
        write(".b.gemspec", "");
        assert_eq!(gemspec("'>= 3.3'"), 3.3);
        std::fs::remove_file(root.join("a.gemspec")).unwrap();
        write(".ruby-version", "1.9.3\n");
        let found = target(None, "", &root, &root, false);
        assert_eq!(
            (found.version, found.source.as_str()),
            (1.9, "`.ruby-version`")
        );
        assert_eq!(
            found.check().unwrap_err().to_string(),
            "RuboCop found unsupported Ruby version 1.9 in `.ruby-version`. 1.9-compatible analysis was dropped after version 0.41.\nSupported versions: 2.0, 2.1, 2.2, 2.3, 2.4, 2.5, 2.6, 2.7, 3.0, 3.1, 3.2, 3.3, 3.4, 4.0, 4.1"
        );
        let found = target(Some(3.9), ".rubocop.yml", &root, &root, false);
        assert_eq!(
            found.check().unwrap_err().to_string(),
            "RuboCop found unknown Ruby version 3.9 in `TargetRubyVersion` parameter (in .rubocop.yml).\nSupported versions: 2.0, 2.1, 2.2, 2.3, 2.4, 2.5, 2.6, 2.7, 3.0, 3.1, 3.2, 3.3, 3.4, 4.0, 4.1"
        );
    }

    #[test]
    fn the_gemspec_is_the_only_one_in_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let write = |name: &str, text: &str| {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("Gemfile", "");
        write(
            "a.gemspec",
            "Gem::Specification.new do |s|\n  s.required_ruby_version = Gem::Requirement.new(['>= 3.1'])\nend\n",
        );
        assert_eq!(target_ruby_version(None, &root, &root, false), "3.1");
        assert_eq!(target_ruby_version(Some(3.3), &root, &root, false), "3.3");
        // A gemspec that Ruby 2.7 does not parse is skipped, unless RuboCop
        // reads it with Prism.
        write(
            "a.gemspec",
            "x = 1\nh = {x:}\nGem::Specification.new do |s|\n  s.required_ruby_version = '>= 3.1'\nend\n",
        );
        assert_eq!(target_ruby_version(None, &root, &root, false), "2.7");
        assert_eq!(target_ruby_version(None, &root, &root, true), "3.1");
        write("b.gemspec", "");
        write(".ruby-version", "ruby-3.2.2\n");
        assert_eq!(target_ruby_version(None, &root, &root, false), "3.2");
        std::fs::remove_file(root.join(".ruby-version")).unwrap();
        assert_eq!(target_ruby_version(None, &root, &root, false), "2.7");
    }
}
