//! Merges the corrections of one pass into the source, as RuboCop does.

use std::ops::Range;

use anyhow::{Result, ensure};

use crate::{
    offense::{Correction, Offense},
    source::registry_order::{INCOMPATIBLE, REGISTRY_ORDER},
};

/// The corrected bytes and number of replacements actually applied.
#[derive(Debug)]
pub struct AppliedCorrections {
    /// Source after the selected edits, preserving all untouched bytes.
    pub bytes: Vec<u8>,
    /// Number of edits made.
    pub count: usize,
}

/// Apply corrections already filtered for safety and directives by the caller.
/// Ranges refer to the original bytes, not to intermediate results.
///
/// The cops' corrections merge in the order of RuboCop's registry
/// (`Team#collate_corrections`). A cop makes all of its corrections or none:
/// none when it is incompatible with a cop that corrected before it, or when
/// one of its edits clashes with an edit already made. They are left to the
/// next pass. Of a cop's own edits that overlap, the first by (start, end,
/// replacement, message) wins.
///
/// Adjacent replacements are allowed; insertions on either boundary of a
/// replacement clash, as do insertions at the same offset. Invalid ranges
/// reject the entire batch without modifying the source. Raw bytes are used
/// deliberately: Ruby source need not be UTF-8.
pub fn apply(source: &[u8], offenses: &[Offense]) -> Result<AppliedCorrections> {
    let mut candidates = Vec::new();
    for offense in offenses {
        let Some(correction) = &offense.correction else {
            continue;
        };
        let range = &correction.range;
        ensure!(
            range.start <= range.end && range.end <= source.len(),
            "invalid correction range {}..{} from {} (source has {} bytes)",
            range.start,
            range.end,
            offense.cop,
            source.len()
        );
        if source[range.clone()] != *correction.replacement.as_bytes() {
            candidates.push((registry_rank(offense.cop), offense, correction));
        }
    }
    candidates.sort_by_key(|(rank, offense, correction)| {
        (
            *rank,
            offense.cop,
            correction.range.start,
            correction.range.end,
            correction.replacement.as_str(),
            offense.message.as_str(),
        )
    });

    // The edits made, by offset. None overlap.
    let mut made: Vec<Edit<'_>> = Vec::new();
    let mut corrected: Vec<&str> = Vec::new();
    for group in candidates.chunk_by(|(_, a, _), (_, b, _)| a.cop == b.cop) {
        let cop = group[0].1.cop;
        if corrected.iter().any(|other| incompatible(cop, other)) {
            continue;
        }
        // As in RuboCop, a cop whose edits clash counts as one that corrected.
        corrected.push(cop);
        let mut edits: Vec<Edit<'_>> = Vec::new();
        for (_, _, Correction { range, replacement }) in group {
            if edits.last().is_none_or(|(last, _)| !overlap(last, range)) {
                edits.push((range.clone(), replacement));
            }
        }
        if let Some(merged) = merge(&made, edits) {
            made = merged;
        }
    }
    let mut bytes = Vec::new();
    let mut offset = 0;
    for (range, replacement) in &made {
        bytes.extend_from_slice(&source[offset..range.start]);
        bytes.extend_from_slice(replacement.as_bytes());
        offset = range.end;
    }
    bytes.extend_from_slice(&source[offset..]);
    Ok(AppliedCorrections {
        bytes,
        count: made.len(),
    })
}

type Edit<'a> = (Range<usize>, &'a str);

/// The edits of `made` and `edits`, both by offset, or `None` when two clash
/// (`Parser::Source::TreeRewriter#merge`): deletions that overlap become one,
/// and a replacement swallows a deletion inside it.
fn merge<'a>(made: &[Edit<'a>], edits: Vec<Edit<'a>>) -> Option<Vec<Edit<'a>>> {
    let mut all: Vec<Edit<'a>> = made.iter().cloned().chain(edits).collect();
    all.sort_by_key(|(range, _)| (range.start, range.end));
    let mut merged: Vec<Edit<'a>> = Vec::with_capacity(all.len());
    for (range, text) in all {
        let Some((last, last_text)) = merged.last_mut().filter(|(last, _)| overlap(last, &range))
        else {
            merged.push((range, text));
            continue;
        };
        let deletes = |range: &Range<usize>, text: &str| !range.is_empty() && text.is_empty();
        let contains = |a: &Range<usize>, b: &Range<usize>| a.start <= b.start && b.end <= a.end;
        if *last == range && *last_text == text || deletes(&range, text) && contains(last, &range) {
            continue;
        }
        if deletes(last, last_text) && contains(&range, last) {
            (*last, *last_text) = (range, text);
        } else if deletes(last, last_text) && deletes(&range, text) {
            last.end = range.end;
        } else {
            return None;
        }
    }
    Some(merged)
}

/// Whether two ranges overlap, or one is an insertion at the other's edge.
fn overlap(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
        || (a.start == b.end || b.start == a.end) && (a.is_empty() || b.is_empty())
}

/// Whether either cop names the other in RuboCop's
/// `autocorrect_incompatible_with`.
fn incompatible(a: &str, b: &str) -> bool {
    INCOMPATIBLE.binary_search(&(a.min(b), a.max(b))).is_ok()
}

/// The cop's place in RuboCop's registry.
fn registry_rank(cop: &str) -> usize {
    static RANKS: std::sync::LazyLock<std::collections::HashMap<&str, usize>> =
        std::sync::LazyLock::new(|| {
            (REGISTRY_ORDER.iter().enumerate())
                .map(|(rank, name)| (*name, rank))
                .collect()
        });
    RANKS.get(cop).copied().unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::offense::{Correction, Offense, Severity};

    fn offense(cop: &'static str, range: std::ops::Range<usize>, text: &str) -> Offense {
        Offense {
            cop,
            severity: Severity::Convention,
            message: "test correction".into(),
            line: 1,
            end_line: 1,
            col: 1,
            correction: Some(Correction {
                range,
                replacement: text.into(),
            }),
        }
    }

    #[test]
    fn applies_length_changing_edits_against_original_byte_offsets() {
        let offenses = [
            offense("Style/B", 4..5, "longer"),
            offense("Style/A", 0..2, ""),
            offense("Style/C", 6..6, "!"),
        ];
        let applied = apply(b"abcdef", &offenses).unwrap();
        assert_eq!(applied.bytes, b"cdlongerf!");
        assert_eq!(applied.count, 3);
    }

    /// The corrected `source` and the number of edits, whatever the order of
    /// `edits`.
    fn corrected(source: &str, edits: &[(&'static str, Range<usize>, &str)]) -> (String, usize) {
        let mut offenses: Vec<_> = edits
            .iter()
            .map(|(cop, range, text)| offense(cop, range.clone(), text))
            .collect();
        let applied = apply(source.as_bytes(), &offenses).unwrap();
        offenses.reverse();
        let reversed = apply(source.as_bytes(), &offenses).unwrap();
        assert_eq!(applied.bytes, reversed.bytes);
        assert_eq!(applied.count, reversed.count);
        (String::from_utf8(applied.bytes).unwrap(), applied.count)
    }

    #[test]
    fn cops_correct_in_the_order_of_rubocops_registry() {
        // The later name and the later range, but first in the registry.
        assert_eq!(
            corrected(
                "abcdef",
                &[
                    ("Style/MapCompactWithConditionalBlock", 1..3, "x"),
                    ("Style/StaticClass", 2..4, "y"),
                ]
            ),
            ("abyef".into(), 1)
        );
        assert_eq!(
            corrected(
                "abcdef",
                &[
                    ("Lint/Debugger", 1..3, "x"),
                    ("Layout/ExtraSpacing", 1..4, "y"),
                ]
            ),
            ("ayef".into(), 1)
        );
    }

    #[test]
    fn a_cop_with_one_clashing_edit_makes_none() {
        assert_eq!(
            corrected(
                "abcdef",
                &[
                    ("Layout/ExtraSpacing", 0..1, "x"),
                    ("Lint/Debugger", 0..2, "y"),
                    ("Lint/Debugger", 4..5, "y"),
                    ("Style/NumericLiterals", 2..3, "z"),
                ]
            ),
            ("xbzdef".into(), 2)
        );
        // Of a cop's own edits, only the ones that overlap an earlier one are
        // left out.
        assert_eq!(
            corrected(
                "abcdef",
                &[
                    ("Lint/Debugger", 0..2, "x"),
                    ("Lint/Debugger", 1..3, "y"),
                    ("Lint/Debugger", 4..5, "z"),
                ]
            ),
            ("xcdzf".into(), 2)
        );
    }

    #[test]
    fn an_incompatible_cop_waits_only_for_one_that_corrected() {
        const COLON: &str = "Style/ColonMethodCall";
        const REDUNDANT_SELF: &str = "Style/RedundantSelf";
        assert_eq!(
            corrected("abcdef", &[(COLON, 0..1, "x"), (REDUNDANT_SELF, 4..5, "y")]),
            ("xbcdef".into(), 1)
        );
        // An offense without a correction holds nothing back.
        let mut uncorrected = offense(COLON, 0..1, "x");
        uncorrected.correction = None;
        let applied = apply(
            b"abcdef",
            &[uncorrected, offense(REDUNDANT_SELF, 4..5, "y")],
        )
        .unwrap();
        assert_eq!(applied.bytes, b"abcdyf");
        // Corrections that clashed do.
        assert_eq!(
            corrected(
                "abcdef",
                &[
                    ("Layout/ExtraSpacing", 0..2, "w"),
                    (COLON, 0..1, "x"),
                    (REDUNDANT_SELF, 4..5, "y"),
                ]
            ),
            ("wcdef".into(), 1)
        );
    }

    #[test]
    fn overlapping_deletions_merge() {
        assert_eq!(
            corrected(
                "abcdefg",
                &[
                    ("Layout/ExtraSpacing", 1..4, ""),
                    ("Style/Semicolon", 3..6, ""),
                    ("Lint/Debugger", 2..3, ""),
                ]
            ),
            ("ag".into(), 1)
        );
    }

    #[test]
    fn a_replacement_swallows_a_deletion_inside_it() {
        for (replacing, deleting) in [
            ("Layout/ExtraSpacing", "Style/Semicolon"),
            ("Style/Semicolon", "Layout/ExtraSpacing"),
        ] {
            assert_eq!(
                corrected("abcdef", &[(replacing, 1..5, "x"), (deleting, 2..3, "")]),
                ("axf".into(), 1)
            );
        }
        // But one that only overlaps the deletion clashes, as does an
        // insertion inside a deletion.
        for (range, text) in [(2..5, "x"), (2..2, "x")] {
            assert_eq!(
                corrected(
                    "abcdef",
                    &[
                        ("Layout/ExtraSpacing", 1..4, ""),
                        ("Style/Semicolon", range, text),
                    ]
                ),
                ("aef".into(), 1)
            );
        }
    }

    #[test]
    fn insertions_at_same_offset_or_replacement_boundary_conflict() {
        let offenses = [
            offense("Style/A", 0..0, "a"),
            offense("Style/B", 0..0, "b"),
            offense("Style/C", 0..1, "c"),
            offense("Style/D", 1..1, "d"),
        ];
        let applied = apply(b"x", &offenses).unwrap();
        assert_eq!(applied.bytes, b"axd");
        assert_eq!(applied.count, 2);
    }

    #[test]
    fn preserves_raw_bytes_crlf_and_unicode() {
        let offenses = [offense("Style/A", 3..5, "ö")];
        let applied = apply(b"\xff\r\n\xc3\xa9\r\n", &offenses).unwrap();
        assert_eq!(applied.bytes, b"\xff\r\n\xc3\xb6\r\n");
    }

    #[test]
    fn ignores_nonfixable_and_noop_offenses() {
        let mut no_fix = offense("Style/A", 0..1, "x");
        no_fix.correction = None;
        let applied = apply(b"x", &[no_fix, offense("Style/B", 0..1, "x")]).unwrap();
        assert_eq!(applied.bytes, b"x");
        assert_eq!(applied.count, 0);
    }

    #[test]
    fn rejects_invalid_ranges_without_panicking() {
        for range in [std::ops::Range { start: 2, end: 1 }, 0..4, 4..4] {
            assert!(apply(b"abc", &[offense("Style/A", range, "x")]).is_err());
        }
    }
}
