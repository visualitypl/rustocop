//! RuboCop's matching of `Include` and `Exclude` paths: `PathUtil.match_path?`
//! for a String pattern (lib/rubocop/path_util.rb), and the Ruby it rests on,
//! `File.fnmatch?` with `FNM_PATHNAME | FNM_EXTGLOB` (`fnmatch`,
//! `fnmatch_helper`, `bracket` and `ruby_brace_expand` in dir.c) and
//! `File.expand_path` (file.c), as Ruby 3.4 does them on Unix.
//!
//! The ports keep the C code's shape: they walk the UTF-8 bytes, read a NUL
//! past the end of a string, and step over whole characters, so `?`, `*`
//! and `[...]` take a character, never a part of one. Matching is
//! case-sensitive, as `FNM_SYSCASE` is unset on Unix.

use std::path::Path;

/// `File.fnmatch?(pattern, path, File::FNM_PATHNAME | File::FNM_EXTGLOB)`,
/// with `File::FNM_DOTMATCH` too when `dotmatch` is set.
pub fn fnmatch(pattern: &str, path: &str, dotmatch: bool) -> bool {
    brace_expand(pattern.as_bytes(), &mut |pattern| {
        fnmatch_pathname(pattern, path.as_bytes(), !dotmatch)
    })
}

/// `PathUtil.match_path?(pattern, path)` for a String pattern, with `cwd`
/// standing in for the working directory that `File.expand_path` reads.
pub fn match_path(pattern: &str, path: &str, cwd: &Path) -> bool {
    if pattern == path {
        return true;
    }
    let expanded;
    let mut pattern = pattern;
    if is_glob(pattern) {
        // RuboCop makes a pattern that starts with ".." absolute, and keeps
        // the absolute one for the hidden-file check below.
        if pattern.starts_with("..") {
            expanded = expand_path(pattern, cwd);
            pattern = &expanded;
        }
        if fnmatch(pattern, path, false) {
            return true;
        }
    }
    hidden_file_in_not_hidden_dir(pattern, path)
}

/// `PathUtil.glob?`: whether `pattern` holds any of `*{[?`.
pub fn is_glob(pattern: &str) -> bool {
    pattern.contains(['*', '{', '[', '?'])
}

/// `File.expand_path(path)` against `cwd`, worked out on the text alone:
/// `.` and `..` are resolved, repeated and trailing separators dropped, and
/// symlinks left alone. Like Ruby, it keeps the leading `//` or `///` of an
/// absolute path. A leading `~` is not expanded.
pub fn expand_path(path: &str, cwd: &Path) -> String {
    let s = path.as_bytes();
    let leading = s.iter().take_while(|&&c| c == b'/').count();
    // The base: the leading separators of an absolute path, or `cwd`
    // without its trailing ones; either way without its last separator.
    let mut out = if leading > 0 {
        vec![b'/'; leading]
    } else {
        let cwd = cwd.to_string_lossy();
        let cwd = cwd.as_bytes();
        let root = cwd.iter().take_while(|&&c| c == b'/').count();
        let mut end = cwd.len();
        while end > root && cwd[end - 1] == b'/' {
            end -= 1;
        }
        cwd[..end].to_vec()
    };
    if out.last() == Some(&b'/') {
        out.pop();
    }
    let mut i = leading;
    // The start of the current path element.
    let mut b = i;
    while at(s, i) != 0 {
        match s[i] {
            b'.' => {
                let element_start = b == i;
                i += 1;
                if element_start {
                    match at(s, i) {
                        0 => b = i,
                        b'.' if matches!(at(s, i + 1), 0 | b'/') => {
                            if let Some(separator) = last_separator(&out) {
                                out.truncate(separator);
                            }
                            i += 1;
                            b = i;
                        }
                        b'/' => {
                            i += 1;
                            b = i;
                        }
                        _ => {}
                    }
                }
            }
            b'/' => {
                if i > b {
                    out.push(b'/');
                    out.extend_from_slice(&s[b..i]);
                }
                i += 1;
                b = i;
            }
            _ => i += char_len(s, i),
        }
    }
    if i > b {
        out.push(b'/');
        out.extend_from_slice(&s[b..i]);
    }
    if out.iter().all(|&c| c == b'/') {
        out.push(b'/');
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The byte at `i`, or NUL past the end, as C reads a string.
fn at(s: &[u8], i: usize) -> u8 {
    s.get(i).copied().unwrap_or(0)
}

/// The length of the UTF-8 character that starts at `i` (`rb_enc_mbclen`).
fn char_len(s: &[u8], i: usize) -> usize {
    match at(s, i) {
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xff => 4,
        _ => 1,
    }
}

/// The code point of the character that starts at `i` (`rb_enc_codepoint`).
fn codepoint(s: &[u8], i: usize) -> u32 {
    let end = (i + char_len(s, i)).min(s.len());
    std::str::from_utf8(&s[i..end])
        .ok()
        .and_then(|c| c.chars().next())
        .map_or(u32::from(at(s, i)), u32::from)
}

/// `UNESCAPE` in dir.c: the position after a backslash at `i`.
fn unescape(p: &[u8], i: usize) -> usize {
    if at(p, i) == b'\\' { i + 1 } else { i }
}

/// `ISEND` in dir.c with `FNM_PATHNAME`: the end of a path component.
fn is_end(s: &[u8], i: usize) -> bool {
    matches!(at(s, i), 0 | b'/')
}

/// `rb_enc_path_last_separator` (`strrdirsep`): the start of the last run
/// of separators that something other than a separator follows.
fn last_separator(s: &[u8]) -> Option<usize> {
    let mut last = None;
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'/' {
            let run = i;
            while i < s.len() && s[i] == b'/' {
                i += 1;
            }
            if i >= s.len() {
                break;
            }
            last = Some(run);
        } else {
            i += char_len(s, i);
        }
    }
    last
}

/// `ruby_brace_expand`: calls `f` with each expansion of the first
/// outermost `{...}` in turn, recursing for the braces left, until `f`
/// returns true. A `{` without its `}` expands to nothing, so the pattern
/// matches nothing; a `}` without a `{` is an ordinary character.
pub(crate) fn brace_expand(s: &[u8], f: &mut dyn FnMut(&[u8]) -> bool) -> bool {
    let (mut lbrace, mut rbrace) = (None, None);
    let mut nest = 0;
    let mut i = 0;
    while at(s, i) != 0 {
        if s[i] == b'{' {
            if nest == 0 {
                lbrace = Some(i);
            }
            nest += 1;
        }
        if s[i] == b'}' && lbrace.is_some() {
            nest -= 1;
            if nest == 0 {
                rbrace = Some(i);
                break;
            }
        }
        if s[i] == b'\\' {
            i += 1;
            if at(s, i) == 0 {
                break;
            }
        }
        i += char_len(s, i);
    }
    match (lbrace, rbrace) {
        (Some(lbrace), Some(rbrace)) => {
            let mut i = lbrace;
            while i < rbrace {
                i += 1;
                let start = i;
                let mut nest = 0;
                while i < rbrace && !(s[i] == b',' && nest == 0) {
                    if s[i] == b'{' {
                        nest += 1;
                    }
                    if s[i] == b'}' {
                        nest -= 1;
                    }
                    if s[i] == b'\\' {
                        i += 1;
                        if i == rbrace {
                            break;
                        }
                    }
                    i += char_len(s, i);
                }
                let expanded = [&s[..lbrace], &s[start..i], &s[rbrace + 1..]].concat();
                if brace_expand(&expanded, f) {
                    return true;
                }
            }
            false
        }
        (None, None) => f(s),
        _ => false,
    }
}

/// `fnmatch` in dir.c with `FNM_PATHNAME`: matches component by component,
/// and lets each `**/` take any number of whole directories, though none
/// whose name starts with a period when `period` is set (no
/// `FNM_DOTMATCH`).
fn fnmatch_pathname(p: &[u8], s: &[u8], period: bool) -> bool {
    let (mut pi, mut si) = (0, 0);
    // Where the pattern goes on after the last `**/`, and the path
    // component it is tried against.
    let mut recursion: Option<(usize, usize)> = None;
    loop {
        if p[pi..].starts_with(b"**/") {
            while p[pi..].starts_with(b"**/") {
                pi += 3;
            }
            recursion = Some((pi, si));
        }
        if let Some((pe, mut se)) = fnmatch_helper(p, pi, s, si, period) {
            while !is_end(s, se) {
                se += char_len(s, se);
            }
            if at(p, pe) != 0 && at(s, se) != 0 {
                pi = pe + 1;
                si = se + 1;
                continue;
            }
            if at(p, pe) == 0 && at(s, se) == 0 {
                return true;
            }
        }
        // Let the last `**/` take one more directory.
        if let Some((ptmp, stmp)) = recursion.as_mut()
            && !(period && at(s, *stmp) == b'.')
        {
            while !is_end(s, *stmp) {
                *stmp += char_len(s, *stmp);
            }
            if at(s, *stmp) != 0 {
                *stmp += 1;
                pi = *ptmp;
                si = *stmp;
                continue;
            }
        }
        return false;
    }
}

/// `fnmatch_helper` in dir.c with `FNM_PATHNAME`: matches the pattern
/// component at `pi` against the path component at `si`. On a match,
/// returns where it stopped in each, the pattern at the end of its
/// component and the path within or at the end of its own.
fn fnmatch_helper(
    p: &[u8],
    mut pi: usize,
    s: &[u8],
    mut si: usize,
    period: bool,
) -> Option<(usize, usize)> {
    // A leading period only matches a period in the pattern.
    if period && at(s, si) == b'.' && at(p, unescape(p, pi)) != b'.' {
        return None;
    }
    // Where the pattern goes on after the last `*`, and where in the path
    // that try starts.
    let mut backtrack: Option<(usize, usize)> = None;
    loop {
        match at(p, pi) {
            b'*' => {
                while at(p, pi) == b'*' {
                    pi += 1;
                }
                if is_end(p, unescape(p, pi)) {
                    return Some((unescape(p, pi), si));
                }
                if is_end(s, si) {
                    return None;
                }
                backtrack = Some((pi, si));
                continue;
            }
            b'?' => {
                if is_end(s, si) {
                    return None;
                }
                pi += 1;
                si += char_len(s, si);
                continue;
            }
            b'[' => {
                if is_end(s, si) {
                    return None;
                }
                if let Some(next) = bracket(p, pi + 1, s, si) {
                    pi = next;
                    si += char_len(s, si);
                    continue;
                }
            }
            _ => {
                pi = unescape(p, pi);
                if is_end(s, si) {
                    return is_end(p, pi).then_some((pi, si));
                }
                let len = char_len(p, pi);
                if !is_end(p, pi) && len <= s.len() - si && p[pi..pi + len] == s[si..si + len] {
                    pi += len;
                    si += len;
                    continue;
                }
            }
        }
        // Failed: let the last `*` take one more character.
        let (ptmp, stmp) = backtrack.as_mut()?;
        *stmp += char_len(s, *stmp);
        pi = *ptmp;
        si = *stmp;
    }
}

/// `bracket` in dir.c: matches the character at `si` against the class
/// whose body starts at `pi`, just after the `[`, and returns the position
/// after its `]`. A class without a `]` matches nothing, and so does `[]`,
/// as the first `]` always closes it.
fn bracket(p: &[u8], mut pi: usize, s: &[u8], si: usize) -> Option<usize> {
    if pi >= p.len() {
        return None;
    }
    let not = matches!(p[pi], b'!' | b'^');
    if not {
        pi += 1;
    }
    let same = |t: usize, len: usize| len <= s.len() - si && p[t..t + len] == s[si..si + len];
    let mut ok = false;
    while at(p, pi) != b']' {
        let t1 = unescape(p, pi);
        if at(p, t1) == 0 {
            return None;
        }
        let len1 = char_len(p, t1);
        pi = t1 + len1;
        if pi >= p.len() {
            return None;
        }
        if p[pi] == b'-' && at(p, pi + 1) != b']' {
            let t2 = unescape(p, pi + 1);
            if at(p, t2) == 0 {
                return None;
            }
            let len2 = char_len(p, t2);
            pi = t2 + len2;
            if !ok
                && (same(t1, len1)
                    || same(t2, len2)
                    || (codepoint(p, t1)..=codepoint(p, t2)).contains(&codepoint(s, si)))
            {
                ok = true;
            }
        } else if !ok && same(t1, len1) {
            ok = true;
        }
    }
    (ok != not).then_some(pi + 1)
}

/// `PathUtil.hidden_file_in_not_hidden_dir?`.
fn hidden_file_in_not_hidden_dir(pattern: &str, path: &str) -> bool {
    is_hidden_file(path) && fnmatch(pattern, path, true) && !is_hidden_dir(path)
}

/// `PathUtil.hidden_file?`.
fn is_hidden_file(path: &str) -> bool {
    maybe_hidden_file(path) && basename(path).starts_with('.')
}

/// `PathUtil.maybe_hidden_file?`: whether a period follows the last `/`.
fn maybe_hidden_file(path: &str) -> bool {
    if !path.contains("/.") {
        return false;
    }
    let Some(separator) = path.rfind('/') else {
        return false;
    };
    path[separator + 1..].find('.') == Some(0)
}

/// `PathUtil.hidden_dir?`: whether a directory name in `File.dirname(path)`
/// starts with a period; `File.dirname` of a bare name is `.`.
fn is_hidden_dir(path: &str) -> bool {
    dirname(path).split('/').any(|dir| dir.starts_with('.'))
}

/// `File.basename(path)` on Unix.
fn basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return if path.is_empty() { "" } else { "/" };
    }
    trimmed.rsplit_once('/').map_or(trimmed, |(_, name)| name)
}

/// `File.dirname(path)` on Unix (`rb_file_dirname_n` for one level).
fn dirname(path: &str) -> &str {
    let root = path.bytes().take_while(|&c| c == b'/').count();
    // Repeated leading separators count as one.
    let name = root.saturating_sub(1);
    let end = last_separator(&path.as_bytes()[root..]).map_or(root, |i| root + i);
    if end == name { "." } else { &path[name..end] }
}

#[cfg(test)]
mod tests {
    //! The expected values are what Ruby 3.4.1 returns for each row (3.2.3
    //! and 4.0.9 agree), with the working directory `/tmp/proj/sub` where
    //! one matters. The `path_util_spec.rb` rows are ported from RuboCop's
    //! `spec/rubocop/path_util_spec.rb` (MIT License, Copyright (c) 2012-26
    //! Bozhidar Batsov).

    use super::{basename, dirname, expand_path, fnmatch, is_glob, match_path};
    use std::path::Path;

    const CWD: &str = "/tmp/proj/sub";

    /// `(pattern, path, without FNM_DOTMATCH, with FNM_DOTMATCH)` for
    /// `File.fnmatch?` with `FNM_PATHNAME | FNM_EXTGLOB`.
    const FNMATCH: &[(&str, &str, bool, bool)] = &[
        // vendor/** vs vendor/**/*
        ("vendor/**", "vendor/a.rb", true, true),
        ("vendor/**", "vendor/a/b.rb", false, false),
        ("vendor/**", "vendor/.hidden", false, true),
        ("vendor/**", "vendor/", true, true),
        ("vendor/**", "vendor", false, false),
        ("vendor/**/*", "vendor/a.rb", true, true),
        ("vendor/**/*", "vendor/a/b.rb", true, true),
        ("vendor/**/*", "vendor/a/b/c/d.rb", true, true),
        ("vendor/**/*", "vendor/.a/b.rb", false, true),
        ("vendor/**/*", "vendor/a/.b.rb", false, true),
        ("vendor/**/*", "vendor", false, false),
        ("vendor/**/", "vendor/a/", true, true),
        ("vendor/**/*", "x/vendor/a.rb", false, false),
        // tmp/*
        ("tmp/*", "tmp/a/b.rb", false, false),
        ("tmp/*", "tmp/a.rb", true, true),
        ("tmp/*", "tmp/.a", false, true),
        ("tmp/*", "tmp/", true, true),
        ("tmp/*", "tmp", false, false),
        // **/*.rb and hidden files
        ("**/*.rb", "a.rb", true, true),
        ("**/*.rb", "a/b/c.rb", true, true),
        ("**/*.rb", ".a.rb", false, true),
        ("**/*.rb", "a/.b.rb", false, true),
        ("**/*.rb", ".a/b.rb", false, true),
        ("**/*.rb", "a/.b/c.rb", false, true),
        ("a/**/*.rb", "a/.b/c.rb", false, true),
        ("a/**/*.rb", "a/b/.c/d.rb", false, true),
        ("**/.*", "a/.b", true, true),
        ("**/.*/*", "a/.b/c", true, true),
        ("**/*", "a/b/c", true, true),
        ("**/", "a/", true, true),
        ("**", "a/b", false, false),
        ("**", "a", true, true),
        ("**/**/*.rb", "a/b.rb", true, true),
        ("a/**/b/**/c.rb", "a/x/b/y/z/c.rb", true, true),
        ("a/**/b/**/c.rb", "a/b/c.rb", true, true),
        ("**/b", "a/b/b", true, true),
        ("**/*.rb", "a/b.rb/c", false, false),
        ("**/.git/**", "a/.git/x", true, true),
        ("**/.git/**", ".git/x", true, true),
        ("**/*", "..", false, true),
        ("**/*", "a/..", false, true),
        ("*/**/*", "a/b", true, true),
        ("***/a", "x/a", true, true),
        ("**a/b", "xa/b", true, true),
        // absolute
        ("/abs/**/*", "/abs/a/b.rb", true, true),
        ("/abs/**/*", "/abs/a.rb", true, true),
        ("/abs/**/*", "abs/a.rb", false, false),
        ("/abs/**/*", "/abs/.git/config", false, true),
        ("/abs/*", "/abs/a/b", false, false),
        ("/**/*.rb", "/abs/a.rb", true, true),
        ("**/*.rb", "/abs/a.rb", true, true),
        ("*/a.rb", "/a.rb", true, true),
        ("/*", "/a", true, true),
        ("/abs/**/*", "/abs", false, false),
        // braces
        ("{a,b}.rb", "a.rb", true, true),
        ("{a,b}.rb", "c.rb", false, false),
        ("{a,{b,c}}.rb", "c.rb", true, true),
        ("{a,{b,c}d}.rb", "cd.rb", true, true),
        ("{a,{b,c}d}.rb", "c.rb", false, false),
        ("a{,b}.rb", "a.rb", true, true),
        ("a{b,}.rb", "a.rb", true, true),
        ("a{}.rb", "a.rb", true, true),
        ("a{}.rb", "a{}.rb", false, false),
        ("{a,b", "{a,b", false, false),
        ("{a,b", "a", false, false),
        ("a}b", "a}b", true, true),
        ("a\\{b,c}", "a{b,c}", true, true),
        ("a\\{b,c}", "ab", false, false),
        ("a{b\\,c,d}", "ab,c", true, true),
        ("a{b\\,c,d}", "ad", true, true),
        ("{a,b}{c,d}", "bd", true, true),
        ("{**/,}x.rb", "a/b/x.rb", true, true),
        ("{**/,}x.rb", "x.rb", true, true),
        ("{a/b,c}/d", "a/b/d", true, true),
        ("{a,b}}", "a}", true, true),
        ("{{a,b}", "a", false, false),
        ("{{a,b}", "{a", false, false),
        ("{a,b}/**/*.{rb,rake}", "b/x/y.rake", true, true),
        ("a{b{c,d}e,f}g", "adeg", false, false),
        ("a{b{c,d}e,f}g", "abdeg", true, true),
        ("a{b{c,d}e,f}g", "afg", true, true),
        ("{,}", "", true, true),
        ("{.a,b}", ".a", true, true),
        ("{*,.x}", ".x", true, true),
        ("{a,b}\\}", "a}", true, true),
        ("{a\\},b}", "a}", true, true),
        ("{a\\},b}", "b", true, true),
        // brackets
        ("[a-c].rb", "b.rb", true, true),
        ("[a-c].rb", "d.rb", false, false),
        ("[!a-c].rb", "d.rb", true, true),
        ("[!a-c].rb", "b.rb", false, false),
        ("[^a-c].rb", "d.rb", true, true),
        ("[^a-c].rb", "a.rb", false, false),
        ("[]a].rb", "].rb", false, false),
        ("[]a].rb", "a.rb", false, false),
        ("[]].rb", "].rb", false, false),
        ("[!]].rb", "a.rb", false, false),
        ("[a-].rb", "-.rb", true, true),
        ("[\\]].rb", "].rb", true, true),
        ("[\\-a].rb", "-.rb", true, true),
        ("[a\\-c].rb", "b.rb", false, false),
        ("[a\\-c].rb", "-.rb", true, true),
        ("[a-\\c].rb", "b.rb", true, true),
        ("a[/]b", "a/b", false, false),
        ("a[b/]c", "abc", true, true),
        ("a[!b]c", "a/c", false, false),
        ("[.]a", ".a", false, true),
        ("[!x]a", ".a", false, true),
        ("a[", "a[", false, false),
        ("a[b", "ab", false, false),
        ("a[b", "a[b", false, false),
        ("[z-a]", "m", false, false),
        ("[a-z]", "é", false, false),
        ("[à-ü]", "é", true, true),
        ("[é]", "é", true, true),
        ("[!é]", "e", true, true),
        ("[!é]", "é", false, false),
        ("[]", "]", false, false),
        ("[!]", "!", true, true),
        ("[a-c-e]", "d", false, false),
        ("[a-c-e]", "-", true, true),
        ("[a-c-e]", "b", true, true),
        ("[ab", "a", false, false),
        ("x[a-]", "x-", true, true),
        ("x[!-]", "x-", false, false),
        ("*[a]", ".a", false, true),
        ("[a/]x/y", "ax/y", true, true),
        ("[z-a]", "z", true, true),
        ("[z-a]", "a", true, true),
        ("[a-a]", "a", true, true),
        ("*?", "ab", true, true),
        ("a*?", "a", false, false),
        ("*?b", "aab", true, true),
        ("a*b*", "ab/c", false, false),
        // ?
        ("a?c", "a/c", false, false),
        ("a?c", "abc", true, true),
        ("?a", ".a", false, true),
        ("a/?b", "a/.b", false, true),
        ("??", "é!", true, true),
        ("?", "é", true, true),
        ("a?", "a", false, false),
        ("?", "", false, false),
        ("?/b", "a/b", true, true),
        // escapes
        ("a\\*b", "a*b", true, true),
        ("a\\*b", "axb", false, false),
        ("\\.a", ".a", true, true),
        ("*\\.rb", "x.rb", true, true),
        ("a\\", "a\\", false, false),
        ("a\\", "a", true, true),
        ("a\\/b", "a/b", true, true),
        ("\\a", "a", true, true),
        ("a\\?", "a?", true, true),
        ("a\\?", "ab", false, false),
        ("\\[a]", "[a]", true, true),
        ("\\[a]", "a", false, false),
        // multibyte
        ("ż*.rb", "żółw.rb", true, true),
        ("*ł*", "żółw", true, true),
        ("ż?łw", "żółw", true, true),
        ("ż??w", "żółw", true, true),
        ("日本/*.rb", "日本/語.rb", true, true),
        ("**/語.rb", "日本/語.rb", true, true),
        ("*", "日本", true, true),
        ("[日本]", "本", true, true),
        // trailing slash
        ("a/", "a/", true, true),
        ("a/", "a", false, false),
        ("a", "a/", false, false),
        ("a/*", "a/b/", false, false),
        ("a/*/", "a/b/", true, true),
        ("*", "a/", false, false),
        ("**/", "a/b/", true, true),
        ("a/**", "a/b/", false, false),
        ("**/*", "a/b/", true, true),
        // case, stars, slashes
        ("*.RB", "a.rb", false, false),
        ("*", ".a", false, true),
        ("*a", ".a", false, true),
        (".*", ".a", true, true),
        (".*", "..", true, true),
        (".*", ".", true, true),
        ("*", "", true, true),
        ("", "", true, true),
        ("a*b*c", "aXbYc", true, true),
        ("a*b*c", "aXbYc/d", false, false),
        ("a*", "a/b", false, false),
        ("a//b", "a/b", false, false),
        ("a/b", "a//b", false, false),
        ("**/b", "a//b", true, true),
        ("a/**/b", "a/b", true, true),
        ("a/**/b", "a//b", true, true),
        ("*/*", "a/b", true, true),
        ("*", "/", false, false),
        ("/", "/", true, true),
        ("a/*/c", "a//c", true, true),
        ("./a", "a", false, false),
        ("./*", "./a", true, true),
        ("*/a", "./a", false, true),
        ("**/a", "./a", false, true),
        ("**/a", "../a", false, true),
    ];

    /// `(path, File.expand_path(path))` in `/tmp/proj/sub`.
    const EXPAND_PATH: &[(&str, &str)] = &[
        ("..", "/tmp/proj"),
        ("../", "/tmp/proj"),
        ("../a", "/tmp/proj/a"),
        ("../../a/b", "/tmp/a/b"),
        ("../../../../..", "/"),
        ("../..*/x", "/tmp/proj/..*/x"),
        ("..foo/bar", "/tmp/proj/sub/..foo/bar"),
        ("../a/./b/../c", "/tmp/proj/a/c"),
        ("../{a,b}/*.rb", "/tmp/proj/{a,b}/*.rb"),
        ("../{a,../b}/*.rb", "/tmp/proj/{a,../b}/*.rb"),
        ("/", "/"),
        ("//", "//"),
        ("///", "///"),
        ("///a/b/..", "///a"),
        ("//a/..", "/"),
        ("//a", "//a"),
        ("/a/../..", "/"),
        ("/./a", "/a"),
        ("a//b/", "/tmp/proj/sub/a/b"),
        (".", "/tmp/proj/sub"),
        ("./", "/tmp/proj/sub"),
        ("...", "/tmp/proj/sub/..."),
        (".../a", "/tmp/proj/sub/.../a"),
        ("a/.", "/tmp/proj/sub/a"),
        ("a/..", "/tmp/proj/sub"),
        ("../.hidden/*", "/tmp/proj/.hidden/*"),
        ("../日本/*.rb", "/tmp/proj/日本/*.rb"),
        ("/a/b/../../../c", "/c"),
        ("../~/a", "/tmp/proj/~/a"),
        ("../a/", "/tmp/proj/a"),
        ("../../..", "/"),
        ("a/b/../../..", "/tmp/proj"),
        ("/..", "/"),
        ("/a//b//", "/a/b"),
        ("../a/.../b", "/tmp/proj/a/.../b"),
        ("../.a/..b", "/tmp/proj/.a/..b"),
    ];

    /// `(path, File.expand_path(path))` in `/`.
    const EXPAND_PATH_IN_ROOT: &[(&str, &str)] = &[
        ("..", "/"),
        ("../a", "/a"),
        ("a", "/a"),
        ("./a", "/a"),
        ("../..", "/"),
        ("..a", "/..a"),
    ];

    /// `(pattern, path, PathUtil.match_path?(pattern, path))` in
    /// `/tmp/proj/sub`.
    const MATCH_PATH: &[(&str, &str, bool)] = &[
        // spec/rubocop/path_util_spec.rb
        ("dir/**", "dir/.hidden/file", false),
        ("dir/**", "dir/.hidden_file", true),
        ("file", "dir/files", false),
        ("dir", "dir/file", false),
        ("/tmp/proj/sub/dir/file", "/tmp/proj/sub/dir/file", true),
        (
            "/tmp/proj/sub/dir/file",
            "/tmp/proj/sub/dir/dir/file",
            false,
        ),
        ("dir/*", "dir/file", true),
        ("dir/**/*", "dir/sub/file", true),
        ("dir/**/*", "dir/file", true),
        ("**/*", "dir/sub/file", true),
        ("**/file", "file", true),
        ("sub/*", "dir/sub/file", false),
        ("**/*", "dir/.hidden/file", false),
        ("**/*", "dir/.hidden_file", true),
        ("**/.*/*", "dir/.hidden/file", true),
        ("**/.*", "dir/.hidden_file", true),
        ("c{at,ub}s", "cats", true),
        ("c{at,ub}s", "cubs", true),
        ("c{at,ub}s", "gorillas", false),
        ("**/*.{rb,txt}", "dir/foo.txt", true),
        // patterns starting with "..", hidden files and dirs, escapes
        ("../lib/**/*.rb", "/tmp/proj/lib/a.rb", true),
        ("../lib/**/*.rb", "../lib/a.rb", false),
        ("../.hidden/*", "/tmp/proj/.hidden/x", true),
        ("../{lib,app}/*.rb", "/tmp/proj/app/x.rb", true),
        ("../sub/[ab].rb", "/tmp/proj/sub/a.rb", true),
        ("..", "..", true),
        ("../*", "/tmp/proj/x", true),
        ("..*", "..x", false),
        ("..*", "/tmp/proj/sub/..x", true),
        ("../**/*", "/tmp/proj/sub/.x", true),
        ("../**/*", "/tmp/proj/.x/y", false),
        ("**/*", "a/.b", true),
        ("**/*", ".b", false),
        ("**/*", "/abs/.b", true),
        ("**/*", "/abs/.x/b", false),
        ("**/*", "./.b", false),
        ("dir/\\.hidden", "dir/.hidden", true),
        ("dir/*", "dir/.hidden_file", true),
        ("vendor/**/*", "vendor/a/.b", true),
        ("vendor/**/*", "vendor/.a/b", false),
        (".git/**", ".git/a", true),
        ("**/.git/**", "a/.git/x", true),
        ("dir/file", "./dir/file", false),
        ("{dir,x}/.h*", "dir/.hidden_file", true),
        ("**/*", "dir/.hidden/", false),
        ("dir/*", "dir/.a/", false),
        ("*", ".a", false),
        ("**/*", "a//.b", true),
        ("a/[.]b", "a/.b", true),
        ("a/?b", "a/.b", true),
        ("a/{.,x}b", "a/.b", true),
        ("a/{b", "a/{b", true),
        ("a/[b", "a/[b", true),
        ("tmp/**/*", "tmp/a/b.rb", true),
        ("/abs/**/*", "/abs/.git/x", false),
        ("/abs/**/*", "/abs/x/.y", true),
        ("vendor/**", "vendor/a/b.rb", false),
        ("../../**/*", "/tmp/x/.y", true),
        ("../{a,../b}/*.rb", "/tmp/proj/../b/x.rb", true),
        ("../{a,../b}/*.rb", "/tmp/b/x.rb", false),
        ("**/*", "dir/.h/.x", false),
        ("**/*", "/.x", true),
        ("**/.x", "/.x", true),
        ("dir/.hidden", "dir/.hidden", true),
        ("./**/*", "./a/.b", false),
    ];

    #[test]
    fn fnmatch_agrees_with_ruby() {
        let wrong: Vec<_> = FNMATCH
            .iter()
            .flat_map(|&(pattern, path, plain, dotmatch)| {
                [(false, plain), (true, dotmatch)]
                    .into_iter()
                    .filter(move |&(flag, want)| fnmatch(pattern, path, flag) != want)
                    .map(move |(flag, want)| {
                        format!("fnmatch({pattern:?}, {path:?}, dotmatch: {flag}) should be {want}")
                    })
            })
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn expand_path_agrees_with_ruby() {
        let cases = [(CWD, EXPAND_PATH), ("/", EXPAND_PATH_IN_ROOT)];
        let wrong: Vec<_> = cases
            .iter()
            .flat_map(|&(cwd, rows)| rows.iter().map(move |&(path, want)| (cwd, path, want)))
            .filter(|&(cwd, path, want)| expand_path(path, Path::new(cwd)) != want)
            .map(|(cwd, path, want)| {
                let got = expand_path(path, Path::new(cwd));
                format!("expand_path({path:?}) in {cwd} is {got:?}, should be {want:?}")
            })
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn expand_path_ignores_trailing_separators_of_cwd() {
        assert_eq!(
            expand_path("../a", Path::new("/tmp/proj/sub//")),
            "/tmp/proj/a"
        );
        assert_eq!(expand_path("a", Path::new("//")), "//a");
    }

    #[test]
    fn match_path_agrees_with_rubocop() {
        let wrong: Vec<_> = MATCH_PATH
            .iter()
            .filter(|&&(pattern, path, want)| match_path(pattern, path, Path::new(CWD)) != want)
            .map(|(pattern, path, want)| {
                format!("match_path({pattern:?}, {path:?}) should be {want}")
            })
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn is_glob_looks_for_glob_characters() {
        for pattern in ["*.rb", "a/{b,c}", "[ab]", "a?", "**"] {
            assert!(is_glob(pattern), "{pattern}");
        }
        for pattern in ["a/b.rb", "", "a}b", "a]b", "a\\b", "!a"] {
            assert!(!is_glob(pattern), "{pattern}");
        }
    }

    #[test]
    fn basename_and_dirname_follow_ruby() {
        let rows = [
            ("a/b", "b", "a"),
            ("a/.b", ".b", "a"),
            ("a", "a", "."),
            ("", "", "."),
            ("/", "/", "/"),
            ("//", "/", "/"),
            ("///", "/", "/"),
            ("/a", "a", "/"),
            ("//a", "a", "/"),
            ("///a/b", "b", "/a"),
            ("a/b/", "b", "a"),
            ("a//b//", "b", "a"),
            ("/.x", ".x", "/"),
            ("./.b", ".b", "."),
            ("a/./.b", ".b", "a/."),
            ("日本/語", "語", "日本"),
            (".", ".", "."),
            ("..", "..", "."),
            ("a/", "a", "."),
        ];
        for (path, base, dir) in rows {
            assert_eq!((basename(path), dirname(path)), (base, dir), "{path:?}");
        }
    }
}
