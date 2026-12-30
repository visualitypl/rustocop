//! The names that directives use, resolved as RuboCop's `Badge` and
//! `Registry` do (MIT, Copyright (c) 2012-26 Bozhidar Batsov).
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use super::comments::{DirectiveComment, department};
use crate::{cops::Registry, source::registry_order::REGISTRY_ORDER};

const SYNTAX: &str = "Lint/Syntax";
const REDUNDANT_DISABLE: &str = "Lint/RedundantCopDisableDirective";

/// RuboCop's cop registry for a config, by cop, department and bare name.
#[derive(Debug)]
pub(crate) struct CopIndex {
    /// The cops in the order of the registry.
    names: Vec<&'static str>,
    cops: HashSet<&'static str>,
    departments: HashMap<&'static str, Vec<&'static str>>,
    bare: HashMap<&'static str, Vec<&'static str>>,
}

impl CopIndex {
    pub fn new(names: &[&'static str]) -> Self {
        let order: HashMap<_, _> = (REGISTRY_ORDER.iter().enumerate())
            .map(|(index, name)| (*name, index))
            .collect();
        let mut names = names.to_vec();
        names.sort_by_key(|name| order.get(name).copied().unwrap_or(usize::MAX));
        let mut departments: HashMap<_, Vec<_>> = HashMap::new();
        let mut bare: HashMap<_, Vec<_>> = HashMap::new();
        for &name in &names {
            departments.entry(department(name)).or_default().push(name);
            bare.entry(base(name)).or_default().push(name);
        }
        Self {
            cops: names.iter().copied().collect(),
            names,
            departments,
            bare,
        }
    }

    /// The index of rustocop's own cops.
    pub fn own() -> &'static Self {
        static OWN: LazyLock<CopIndex> =
            LazyLock::new(|| CopIndex::new(&Registry::new().cop_names()));
        &OWN
    }

    pub fn names(&self) -> &[&'static str] {
        &self.names
    }

    pub fn into_names(self) -> Vec<&'static str> {
        self.names
    }

    /// Whether `name` is a cop's exact name.
    pub fn has_cop(&self, name: &str) -> bool {
        self.cops.contains(name)
    }

    /// `Registry#find_by_cop_name`.
    pub fn find(&self, name: &str) -> Option<&'static str> {
        (self.cops.get(name).or_else(|| self.cops.get(&*badge(name)))).copied()
    }

    /// `Registry.qualified_cop_name(name, …, correct_namespace: false)`:
    /// a bare name gets its department, however it is spelled. Any other name
    /// stays as written, also one whose badge names a cop. `Err` has the cops
    /// of an ambiguous name.
    pub fn qualify(&self, name: &str) -> Result<Cow<'static, str>, &[&'static str]> {
        if let Some(cop) = self.cops.get(name) {
            return Ok(Cow::Borrowed(cop));
        }
        if !name.contains('/')
            && let Some(cops) = self.bare.get(&*badge(name))
        {
            return match cops[..] {
                [cop] => Ok(Cow::Borrowed(cop)),
                _ => Err(cops),
            };
        }
        Ok(Cow::Owned(name.to_owned()))
    }

    /// Whether a directive in `source` can name a cop without its department
    /// where several departments have one; there may be none that does.
    pub fn may_be_ambiguous(&self, source: &[u8]) -> bool {
        let Some(start) = memchr::memmem::find(source, b"ocop") else {
            return false;
        };
        source[start..]
            .split(|&b| !super::is_word(b))
            .filter_map(|word| std::str::from_utf8(word).ok())
            .any(|word| self.qualify(word).is_err())
    }

    /// `DirectiveComment#cop_names`: the names as written, with those of a
    /// department's cops, or of every cop for `all`.
    pub fn cop_names<'a>(&'a self, directive: &'a DirectiveComment) -> Vec<&'a str> {
        let without = |names: &'a [&'static str], left_out: &'static [&'static str]| {
            names
                .iter()
                .copied()
                .filter(move |name| !left_out.contains(name))
        };
        if directive.all_cops() {
            return without(&self.names, &[REDUNDANT_DISABLE, SYNTAX]).collect();
        }
        let mut names = Vec::new();
        for name in &directive.names {
            match self.department(name) {
                Some(cops) if name == "Lint" => {
                    names.extend(without(cops, &[REDUNDANT_DISABLE, SYNTAX]));
                }
                Some(cops) => names.extend(cops),
                None if name == SYNTAX => {}
                None => names.push(name),
            }
        }
        names
    }

    /// `Registry#names_for_department`, for the name of a department.
    pub fn department(&self, name: &str) -> Option<&[&'static str]> {
        self.departments.get(name).map(Vec::as_slice)
    }
}

/// The last part of a cop's name.
pub(crate) fn base(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

/// `Badge.parse(name).to_s`.
pub(crate) fn badge(name: &str) -> Cow<'_, str> {
    if name.split('/').all(|part| {
        part != "rspec"
            && !part.starts_with(|c: char| c.is_ascii_lowercase())
            && !part
                .as_bytes()
                .windows(2)
                .any(|pair| pair[0] == b'_' && pair[1].is_ascii_lowercase())
    }) {
        return Cow::Borrowed(name);
    }
    Cow::Owned(
        name.split('/')
            .map(camel_case)
            .collect::<Vec<_>>()
            .join("/"),
    )
}

/// RuboCop Badge.camel_case: `rspec` is `RSpec`; otherwise uppercase an
/// initial lowercase letter and replace underscore + lowercase pairs (not
/// arbitrary underscore or case folding).
pub(crate) fn camel_case(part: &str) -> String {
    if part == "rspec" {
        return "RSpec".to_owned();
    }
    let mut result = String::with_capacity(part.len());
    let mut bytes = part.bytes().enumerate().peekable();
    while let Some((i, byte)) = bytes.next() {
        if byte == b'_'
            && bytes
                .peek()
                .is_some_and(|(_, next)| next.is_ascii_lowercase())
        {
            result.push(bytes.next().unwrap().1.to_ascii_uppercase() as char);
        } else if i == 0 {
            result.push(byte.to_ascii_uppercase() as char);
        } else {
            result.push(byte as char);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camel_case_follows_rubocops_badge() {
        assert_eq!(camel_case("rspec"), "RSpec");
        assert_eq!(camel_case("line_length"), "LineLength");
        assert_eq!(camel_case("Layout"), "Layout");
    }

    #[test]
    fn qualifies_bare_names_however_they_are_spelled() {
        let index = CopIndex::own();
        for (name, cop) in [
            ("Layout/LineLength", "Layout/LineLength"),
            ("LineLength", "Layout/LineLength"),
            ("line_length", "Layout/LineLength"),
            // A name with a department stays as it is, though its badge
            // names a cop.
            ("layout/line_length", "layout/line_length"),
            ("Style/LineLength", "Style/LineLength"),
            ("LINE_LENGTH", "LINE_LENGTH"),
            ("Layout", "Layout"),
        ] {
            assert_eq!(index.qualify(name).unwrap(), cop);
        }
        assert_eq!(
            index.qualify("self_assignment").unwrap_err(),
            ["Lint/SelfAssignment", "Style/SelfAssignment"]
        );
        assert_eq!(index.find("layout/line_length"), Some("Layout/LineLength"));
        assert_eq!(index.find("line_length"), None);
    }
}
