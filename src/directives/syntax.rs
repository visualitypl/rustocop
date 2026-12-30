//! Strict diagnostic view of the existing permissive directive grammar.
//! The scope parser intentionally honors the first captured prefix even when
//! trailing prose is malformed; validation must not change that behavior.
//! Follows RuboCop's DirectiveComment (MIT, Copyright (c) 2012-26
//! Bozhidar Batsov), with both accepted project prefixes.
use super::{MODES, cop_name_len, find_marker, skip_space};

pub(crate) const MODES_MESSAGE: &str = "The mode name must be one of `enable`, `disable`, `disable-next`, `enable-next`, `todo`, `todo-next`, `next`, `push`, or `pop`.";

pub(crate) fn marker_end(text: &[u8]) -> Option<usize> {
    let tail = skip_space(text.strip_prefix(b"#")?);
    let tail = tail
        .strip_prefix(b"rubocop")
        .or_else(|| tail.strip_prefix(b"rustocop"))?;
    let tail = skip_space(skip_space(tail).strip_prefix(b":")?);
    Some(text.len() - tail.len())
}

/// A match of `DIRECTIVE_COMMENT_REGEXP`.
#[derive(Debug)]
pub(crate) struct Match<'a> {
    pub start: usize,
    pub end: usize,
    pub mode: &'static str,
    /// The list of cops as written, with their signs when `signed`.
    pub cops: Option<&'a str>,
    pub signed: bool,
}

impl<'a> Match<'a> {
    /// `raw_cop_names`: a name keeps the blanks before its comma, and signed
    /// names, which no comma separates, are one.
    pub fn names(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        (self.cops.into_iter())
            .flat_map(|cops| cops.split(','))
            .map(|name| name.trim_start_matches(is_blank))
    }

    /// `signed_args`: the arguments of a `push` or `next`, each with whether
    /// its sign is `+`.
    pub fn signed_args(&self) -> impl Iterator<Item = (bool, &'a str)> + use<'a> {
        let cops = (self.cops)
            .filter(|_| self.signed && matches!(self.mode, "push" | "next"))
            .unwrap_or_default();
        cops.split(is_blank)
            .filter(|arg| !arg.is_empty())
            .map(|arg| (arg.starts_with('+'), &arg[1..]))
    }
}

fn is_blank(c: char) -> bool {
    c.is_ascii_whitespace() || c == '\x0B'
}

pub(crate) fn first(text: &[u8]) -> Option<Match<'_>> {
    let (start, _, rest) = find_marker(text)?;
    let header = &text[..text.len() - rest.len()];
    let (spelling, _) = MODES.iter().find(|(s, _)| header.ends_with(s))?;
    let list = skip_space(rest);
    // `(all|NAMES)` has no word boundary after `all`: `allowed_cop` is `all`.
    let (len, signed) = if list.len() == rest.len() {
        (0, false)
    } else if list.starts_with(b"all") {
        (3, false)
    } else if matches!(list.first(), Some(b'+' | b'-')) {
        (signed_len(list), true)
    } else {
        (list_len(list), false)
    };
    let end = if len == 0 {
        header.len()
    } else {
        text.len() - list.len() + len
    };
    Some(Match {
        start,
        end,
        mode: std::str::from_utf8(spelling).expect("ASCII modes"),
        cops: (len > 0).then(|| std::str::from_utf8(&list[..len]).expect("ASCII names")),
        signed: signed && len > 0,
    })
}

/// The length of `NAME(\s*,\s*NAME)*` at the start of `text`.
fn list_len(text: &[u8]) -> usize {
    let mut rest = text;
    let mut end = 0;
    while let Some(len) = cop_name_len(rest) {
        end = text.len() - rest.len() + len;
        match skip_space(&rest[len..]).strip_prefix(b",") {
            Some(next) => rest = skip_space(next),
            None => break,
        }
    }
    end
}

/// The length of `[+-]NAME(\s+[+-]NAME)*` at the start of `text`.
fn signed_len(text: &[u8]) -> usize {
    let mut rest = text;
    let mut end = 0;
    while let Some((b'+' | b'-', name)) = rest.split_first()
        && let Some(len) = cop_name_len(name)
    {
        end = text.len() - name.len() + len;
        let after = &name[len..];
        rest = skip_space(after);
        if rest.len() == after.len() {
            break;
        }
    }
    end
}

pub(crate) fn matches(text: &[u8]) -> Vec<Match<'_>> {
    let mut found = Vec::new();
    let mut offset = 0;
    while let Some(mut m) = first(&text[offset..]) {
        m.start += offset;
        m.end += offset;
        offset = m.end;
        found.push(m);
    }
    found
}
