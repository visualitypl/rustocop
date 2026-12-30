//! Fixed RuboCop magic-comment grammar shared by the header cops.
//! Byte matching keeps legacy source bytes intact. Editor keys are case-sensitive
//! for validity, while simple keys and the formatting range search are not.
use crate::source::SourceFile;
use regex::bytes::Regex;
use std::{ops::Range, sync::LazyLock};

const KEYS: &str = r"(?:en)?coding|frozen[_-]string[_-]literal|rbs_inline|warn[_-]indent|shareable[_-]constant[_-]value|typed";
/// [`KEYS`] under Ruby's `/i`, which takes `ſ` for `s`, and `ﬅ` and `ﬆ` for `st`.
fn folded_keys() -> String {
    format!("(?iu:{})", KEYS.replace("st", "(?:st|ﬅ|ﬆ)"))
}
static DIRECTIVES: LazyLock<Regex> = LazyLock::new(|| Regex::new(&folded_keys()).unwrap());
static SIMPLE: LazyLock<Regex> = LazyLock::new(|| {
    let keys = folded_keys();
    Regex::new(&format!(
        r"(?i-u:^#\s*({keys}):\s*((?u:[\p{{Alphabetic}}\p{{N}}_-]+))\s*$)"
    ))
    .unwrap()
});
static ENCODING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i-u:^#\s*(?:(?u:frozen_(?:st|ﬅ|ﬆ)ring_literal):\s*(?u:true|false))?\s*((?:en)?coding): ((?u:[\p{Alphabetic}\p{N}_-]+)))").unwrap()
});
static ENCODING_KEY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i-u:^#\s*(?:en)?coding)").unwrap());
static EDITOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?-u:^({KEYS})\s*:\s*((?u:[\p{{Alphabetic}}\p{{N}}_-]+))$)"
    ))
    .unwrap()
});
static VIM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?-u:#\s*vim:\s*(.+))").unwrap());
static VIM_ENCODING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?-u:^fileencoding\s*=\s*((?u:[\p{Alphabetic}\p{N}_-]+))$)").unwrap()
});

pub(crate) struct MagicComment<'a> {
    pub encoding: Option<&'a [u8]>,
    pub valid: bool,
    kind: Kind<'a>,
}
enum Kind<'a> {
    /// The text, and its key and value when that is all it has.
    Simple(&'a [u8], Option<(&'a [u8], &'a [u8])>),
    Emacs(Vec<&'a [u8]>),
    Vim(Vec<&'a [u8]>),
}

impl<'a> MagicComment<'a> {
    /// [`parse`](Self::parse) for a whole line, which may be indented.
    pub fn parse_line(line: &'a [u8]) -> Self {
        let start = line
            .iter()
            .position(|b| !super::is_ruby_whitespace(*b))
            .unwrap_or(line.len());
        Self::parse(&line[start..])
    }

    pub fn parse(text: &'a [u8]) -> Self {
        let mut comment = Self {
            encoding: None,
            valid: false,
            kind: Kind::Simple(text, None),
        };
        // Upstream's Emacs form is unanchored, including when the caller
        // supplies a whole source line. Simple forms still require a leading #.
        if let Some(start) = memchr::memmem::find(text, b"-*-")
            && let Some(end) = memchr::memmem::rfind(&text[start + 3..], b"-*-")
            && end > 0
        {
            let tokens: Vec<_> = text[start + 3..start + 3 + end]
                .split(|&b| b == b';')
                .map(trim)
                .collect();
            for token in &tokens {
                if let Some(parts) = EDITOR.captures(token) {
                    let key = parts.get(1).unwrap().as_bytes();
                    // Emacs supports only encoding and Ruby's three other keys.
                    if matches!(key, b"typed" | b"rbs_inline") {
                        continue;
                    }
                    comment.valid = true;
                    if matches!(key, b"encoding" | b"coding") && comment.encoding.is_none() {
                        comment.encoding = Some(parts.get(2).unwrap().as_bytes());
                    }
                }
            }
            comment.kind = Kind::Emacs(tokens);
        } else if !text.starts_with(b"#") || !text.contains(&b':') {
            return comment;
        } else if let Some(parts) = VIM.captures(text) {
            let body = parts.get(1).unwrap().as_bytes();
            // Vim's separator is the exact string ", ", not a comma alone.
            let tokens = split_vim(body);
            if tokens.len() > 1 {
                comment.encoding = tokens.iter().find_map(|token| {
                    VIM_ENCODING
                        .captures(token)
                        .map(|p| p.get(1).unwrap().as_bytes())
                });
            }
            comment.valid = comment.encoding.is_some();
            comment.kind = Kind::Vim(tokens);
        } else {
            if let Some(parts) = ENCODING.captures(text) {
                comment.encoding = Some(parts.get(2).unwrap().as_bytes());
            }
            let setting = SIMPLE.captures(text).map(|parts| {
                let part = |i| parts.get(i).unwrap().as_bytes();
                (part(1), part(2))
            });
            comment.valid = comment.encoding.is_some()
                || setting.is_some_and(|(key, value)| {
                    !key.eq_ignore_ascii_case(b"encoding")
                        && !key.eq_ignore_ascii_case(b"coding")
                        && (!is_key(key, "rbs_inline") || matches!(value, b"enabled" | b"disabled"))
                });
            comment.kind = Kind::Simple(text, setting);
        }
        comment
    }

    /// First setting token, with editor keys case-sensitive as in RuboCop.
    pub(super) fn setting(&self, key: &str) -> Option<&'a [u8]> {
        match &self.kind {
            Kind::Simple(_, setting) => {
                setting.and_then(|(found, value)| is_key(found, key).then_some(value))
            }
            Kind::Emacs(tokens) => tokens.iter().find_map(|token| {
                EDITOR.captures(token).and_then(|parts| {
                    is_key(&parts[1], key).then(|| parts.get(2).unwrap().as_bytes())
                })
            }),
            Kind::Vim(_) => None,
        }
    }

    pub(super) fn is_emacs(&self) -> bool {
        matches!(self.kind, Kind::Emacs(_))
    }

    /// Invalid but specified values deliberately stop the header search too.
    pub fn frozen_strings(&self) -> Option<bool> {
        self.setting("frozen_string_literal")
            .map(|value| value.eq_ignore_ascii_case(b"true"))
    }

    /// Only valid shareable values change the current state.
    pub fn shareable_constants(&self) -> Option<bool> {
        let value = self.setting("shareable_constant_value")?;
        let equals = |expected: &[u8]| {
            if self.is_emacs() {
                value.eq_ignore_ascii_case(expected)
            } else {
                value == expected
            }
        };
        if equals(b"none") {
            Some(false)
        } else if [
            b"literal".as_slice(),
            b"experimental_everything",
            b"experimental_copy",
        ]
        .into_iter()
        .any(equals)
        {
            Some(true)
        } else {
            None
        }
    }

    pub fn without_encoding(&self) -> Option<String> {
        let bytes = match &self.kind {
            Kind::Simple(text, _) if ENCODING_KEY.is_match(text) => Vec::new(),
            Kind::Simple(text, _) => text.to_vec(),
            Kind::Emacs(tokens) => {
                editor_without(tokens, &[b"coding", b"encoding"], "# -*- ", ";", " -*-")
            }
            Kind::Vim(tokens) => editor_without(tokens, &[b"fileencoding"], "# vim: ", ", ", ""),
        };
        String::from_utf8(bytes).ok()
    }
}

/// Whether a match of [`KEYS`] is `key` in another case, or with `-` for `_`.
fn is_key(found: &[u8], key: &str) -> bool {
    let found = String::from_utf8_lossy(found).to_uppercase();
    found.replace('-', "_") == key.to_uppercase()
}

fn editor_without(
    tokens: &[&[u8]],
    keys: &[&[u8]],
    prefix: &str,
    separator: &str,
    suffix: &str,
) -> Vec<u8> {
    let remaining: Vec<_> = tokens
        .iter()
        .filter(|t| !keys.iter().any(|key| t.starts_with(key)))
        .copied()
        .collect();
    if remaining.is_empty() {
        return Vec::new();
    }
    let mut bytes = prefix.as_bytes().to_vec();
    for (i, token) in remaining.iter().enumerate() {
        if i > 0 {
            bytes.extend_from_slice(separator.as_bytes());
        }
        bytes.extend_from_slice(token);
    }
    bytes.extend_from_slice(suffix.as_bytes());
    bytes
}
fn split_vim(mut text: &[u8]) -> Vec<&[u8]> {
    let mut tokens = Vec::new();
    while let Some(i) = memchr::memmem::find(text, b", ") {
        tokens.push(&text[..i]);
        text = &text[i + 2..];
    }
    tokens.push(text);
    // String#split drops trailing empty fields before String#strip runs.
    // A whitespace-only field is not empty until after that split step.
    while tokens.last().is_some_and(|token| token.is_empty()) {
        tokens.pop();
    }
    tokens.into_iter().map(trim).collect()
}
fn trim(text: &[u8]) -> &[u8] {
    let start = text
        .iter()
        .position(|b| !super::is_ruby_whitespace(*b) && *b != 0)
        .unwrap_or(text.len());
    trim_end(&text[start..])
}

pub(super) fn trim_end(text: &[u8]) -> &[u8] {
    let end = text
        .iter()
        .rposition(|b| !super::is_ruby_whitespace(*b) && *b != 0)
        .map_or(0, |i| i + 1);
    &text[..end]
}

pub(super) fn directives(text: &[u8]) -> impl Iterator<Item = Range<usize>> + '_ {
    DIRECTIVES.find_iter(text).map(|m| m.range())
}

static VALUE_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("(?-u:{}: *)", folded_keys())).unwrap());

/// `MagicCommentFormat::CommentRange#values`: the text after each
/// `directive:` and its spaces up to a `;` or the end of the line (Ruby's
/// `"\s"` in that pattern's string is a plain space).
pub(super) fn values(text: &[u8]) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(prefix) = VALUE_PREFIX.find_at(text, at) {
        let start = prefix.end();
        let end = text[start..]
            .iter()
            .position(|b| matches!(b, b';' | b'\n'))
            .map_or(text.len(), |i| start + i);
        found.push(start..end);
        at = end.max(start + usize::from(start == prefix.start()));
        if at > text.len() {
            break;
        }
    }
    found
}

/// Start of the first line with code, `leading_comment_lines`' end.
/// One forward scan of bytes and sorted Prism comments; never lex literal text.
pub(super) fn leading_end(file: &SourceFile) -> usize {
    let mut offset = if file.bytes.starts_with(b"\xef\xbb\xbf") {
        3
    } else {
        0
    };
    let mut comments = file.comments().iter().peekable();
    while offset < file.bytes.len() {
        if let Some(comment) = comments.peek()
            && comment.start == offset
        {
            offset = comment.end;
            comments.next();
            continue;
        }
        match file.bytes[offset] {
            b if super::is_ruby_whitespace(b) => offset += 1,
            b'\\' if file.bytes.get(offset + 1) == Some(&b'\n') => offset += 2,
            b'\\' if file.bytes.get(offset + 1..offset + 3) == Some(b"\r\n") => offset += 3,
            _ => return file.line_start(file.line_of(offset)),
        }
    }
    offset
}
