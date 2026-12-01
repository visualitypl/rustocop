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

/// RuboCop's `TargetRuby::DEFAULT_VERSION`.
const DEFAULT_VERSION: f64 = 2.7;

/// The target version, as Ruby's `Float#to_s` writes it, of a config whose
/// `TargetRubyVersion` is `declared`, with its paths relative to `base_dir`,
/// in a run from `cwd`. `prism` is `ParserEngine: parser_prism`, with which
/// RuboCop reads the gemspec as Ruby 3.3 instead of 2.7.
pub(crate) fn target_ruby_version(
    declared: Option<f64>,
    base_dir: &Path,
    cwd: &Path,
    prism: bool,
) -> String {
    let version = std::env::var("RUBOCOP_TARGET_RUBY_VERSION")
        .ok()
        .map(|text| to_f(&text))
        .or(declared)
        .or_else(|| {
            // A deep gemspec recurses as deep as the walk of the cops.
            std::thread::scope(|scope| {
                std::thread::Builder::new()
                    .stack_size(crate::cops::depth::STACK_SIZE)
                    .spawn_scoped(scope, || gemspec(base_dir, cwd, prism))
                    .ok()?
                    .join()
                    .ok()
                    .flatten()
            })
        })
        .or_else(|| version_file(base_dir, ".ruby-version", r"\A(?:ruby-)?(\d+\.\d+)"))
        .or_else(|| version_file(base_dir, "mise.toml", r#"(?m)^ruby = ["'](\d+\.\d+)"#))
        .or_else(|| version_file(base_dir, ".tool-versions", r"(?m)^(?:ruby )(\d+\.\d+)"))
        .or_else(|| lock_file(base_dir))
        .unwrap_or(DEFAULT_VERSION);
    format!("{version:?}")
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
fn lock_file(base_dir: &Path) -> Option<f64> {
    let file = ["Gemfile.lock", "gems.locked"]
        .iter()
        .find_map(|name| find_upwards(name, base_dir))?;
    let text = std::fs::read_to_string(file).ok()?;
    let section = Regex::new(r"^\s*RUBY\s*VERSION\s*$").ok()?;
    let version = Regex::new(r"^\s*ruby\s+(\d+\.\d+)[p.\d]*\s*$").ok()?;
    let mut in_section = false;
    for line in text.lines() {
        in_section |= section.is_match(line);
        if in_section && let Some(captures) = version.captures(line) {
            return Some(to_f(captures.get(1)?.as_str()));
        }
    }
    None
}

/// `GemspecFile`: the oldest known Ruby that the `required_ruby_version` of
/// the gemspec takes, the only one in the first folder from `base_dir` up
/// to the project root that has exactly one.
fn gemspec(base_dir: &Path, cwd: &Path, prism: bool) -> Option<f64> {
    let root = super::rubocop::project_root(cwd);
    let mut file = None;
    for dir in base_dir.ancestors() {
        let mut candidates: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().is_some_and(|ext| ext == "gemspec"))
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
    let source = std::fs::read(file?).ok()?;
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
    minimal_known_ruby(&requirements)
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
            if call.name().as_slice() != b"required_ruby_version=" || call.block().is_some() {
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
    match arguments.as_slice() {
        [array] if array.as_array_node().is_some() => array
            .as_array_node()?
            .elements()
            .iter()
            .map(|e| frozen(&e))
            .collect(),
        [] => None,
        many => many.iter().map(frozen).collect(),
    }
}

/// `find_minimal_known_ruby`: the oldest known Ruby `v` whose `v.99`
/// satisfies every requirement.
fn minimal_known_ruby(requirements: &[String]) -> Option<f64> {
    let parsed: Vec<(String, Vec<u64>)> = requirements
        .iter()
        .map(|text| parse_requirement(text))
        .collect::<Option<_>>()?;
    KNOWN_RUBIES.iter().copied().find(|known| {
        let version = parse_version(&format!("{known:?}.99")).unwrap_or_default();
        parsed
            .iter()
            .all(|(op, wanted)| satisfies(&version, op, wanted))
    })
}

/// A `Gem::Requirement` string: its operator and version.
fn parse_requirement(text: &str) -> Option<(String, Vec<u64>)> {
    let text = text.trim();
    let op = ["~>", ">=", "<=", "!=", "=", ">", "<"]
        .iter()
        .find(|op| text.starts_with(**op))
        .copied()
        .unwrap_or("=");
    let rest = text.strip_prefix(op).unwrap_or(text).trim();
    Some((op.to_owned(), parse_version(rest)?))
}

/// The numeric segments of a version, without trailing zeros.
fn parse_version(text: &str) -> Option<Vec<u64>> {
    let mut segments: Vec<u64> = text
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    while segments.len() > 1 && segments.last() == Some(&0) {
        segments.pop();
    }
    Some(segments)
}

fn compare(a: &[u64], b: &[u64]) -> std::cmp::Ordering {
    let length = a.len().max(b.len());
    let at = |v: &[u64], i: usize| v.get(i).copied().unwrap_or(0);
    (0..length)
        .map(|i| at(a, i).cmp(&at(b, i)))
        .find(|ordering| ordering.is_ne())
        .unwrap_or(std::cmp::Ordering::Equal)
}

fn satisfies(version: &[u64], op: &str, wanted: &[u64]) -> bool {
    use std::cmp::Ordering::{Equal, Greater, Less};
    let ordering = compare(version, wanted);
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
