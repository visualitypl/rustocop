//! Merges the corrections of one pass into the source, as RuboCop does.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    sync::Mutex,
};

use anyhow::{Result, ensure};

use crate::{
    offense::{Correction, Offense},
    source::{
        Fact, SourceFile,
        registry_order::{INCOMPATIBLE, REGISTRY_ORDER},
    },
};

/// One call on RuboCop's corrector. The text put around a range stays out of
/// a replacement of the range, and of anything inside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Edit {
    /// `replace`, or `remove` when the text is empty.
    Replace(Range<usize>, String),
    /// `insert_before`.
    Before(Range<usize>, String),
    /// `insert_after`.
    After(Range<usize>, String),
}

/// An empty range is an insertion there, any other a replacement.
impl From<(Range<usize>, String)> for Edit {
    fn from((range, text): (Range<usize>, String)) -> Self {
        if range.is_empty() {
            Edit::Before(range, text)
        } else {
            Edit::Replace(range, text)
        }
    }
}

/// The edits of the corrections that are made of several, by the cop and the
/// range of the correction.
#[derive(Debug, Default)]
pub(crate) struct SeparateEdits {
    of: HashMap<(&'static str, usize, usize), Vec<Vec<Edit>>>,
    /// The ones that no cop has given to an offense yet.
    new: Vec<(Range<usize>, Vec<Edit>)>,
}

static KEPT: Fact<Mutex<SeparateEdits>> = Fact::new();

impl SeparateEdits {
    /// Keep the edits that a correction of `range` in `file` is made of.
    pub(crate) fn keep(file: &SourceFile, range: &Range<usize>, edits: Vec<Edit>) {
        let mut kept = KEPT.get(file, Default::default).lock().unwrap();
        kept.new.push((range.clone(), edits));
    }

    /// The edits kept since the last call belong to the offenses that `cop`
    /// has just added.
    pub(crate) fn assign(file: &SourceFile, cop: &'static str) {
        let Some(kept) = KEPT.peek(file) else {
            return;
        };
        let SeparateEdits { of, new } = &mut *kept.lock().unwrap();
        for (range, edits) in new.drain(..) {
            let same_range = of.entry((cop, range.start, range.end)).or_default();
            if !same_range.contains(&edits) {
                same_range.push(edits);
            }
        }
    }

    /// The edits kept for `file`.
    pub(crate) fn take(file: &SourceFile) -> Self {
        let kept = KEPT.peek(file).map(|kept| kept.lock().unwrap());
        kept.map_or_else(Self::default, |mut kept| std::mem::take(&mut *kept))
    }

    /// The actions of a correction of `cop`, when it is made of several edits.
    fn actions(
        &self,
        source: &[u8],
        cop: &'static str,
        correction: &Correction,
    ) -> Option<Vec<Action<'_>>> {
        let Correction { range, replacement } = correction;
        let edits = self.of.get(&(cop, range.start, range.end))?;
        edits
            .iter()
            .filter_map(|edits| actions(edits))
            .find(|actions| {
                merged_text(source, actions).is_some_and(|(_, text)| text == replacement.as_bytes())
            })
    }
}

/// The corrected bytes and number of corrections actually applied.
#[derive(Debug)]
pub struct AppliedCorrections {
    /// Source after the selected edits, preserving all untouched bytes.
    pub bytes: Vec<u8>,
    /// Number of corrections made.
    pub count: usize,
}

/// [`apply_separate`] for corrections that are one edit each.
#[cfg(test)]
pub(crate) fn apply(source: &[u8], offenses: &[Offense]) -> Result<AppliedCorrections> {
    apply_separate(source, offenses, &[])
}

/// Apply corrections already filtered for safety and directives by the caller.
/// Ranges refer to the original bytes, not to intermediate results. `separate`
/// has the edits of the corrections made of several.
///
/// The cops' corrections merge in the order of RuboCop's registry
/// (`Team#collate_corrections`). A cop makes all of its corrections or none:
/// none when it is incompatible with a cop that corrected before it, or when
/// one of its edits clashes with an edit already made. They are left to the
/// next pass. Of a cop's own corrections that clash, the first in `offenses`
/// is made, so they must be in the order in which the cop reported them.
///
/// Invalid ranges reject the entire batch without modifying the source. Raw
/// bytes are used deliberately: Ruby source need not be UTF-8.
pub(crate) fn apply_separate(
    source: &[u8],
    offenses: &[Offense],
    separate: &[&SeparateEdits],
) -> Result<AppliedCorrections> {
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
        // Edits that leave the source as it was between them still merge with
        // those of other corrections.
        if source[range.clone()] != *correction.replacement.as_bytes()
            || (separate.iter()).any(|s| s.actions(source, offense.cop, correction).is_some())
        {
            candidates.push((registry_rank(offense.cop), offense.cop, correction));
        }
    }
    candidates.sort_by_key(|&(rank, cop, _)| (rank, cop));

    // The edits made, by offset.
    let mut made: Vec<Action<'_>> = Vec::new();
    let mut count = 0;
    let mut corrected: Vec<&str> = Vec::new();
    for group in candidates.chunk_by(|a, b| a.1 == b.1) {
        let cop = group[0].1;
        if corrected.iter().any(|other| incompatible(cop, other)) {
            continue;
        }
        // As in RuboCop, a cop whose edits clash counts as one that corrected.
        corrected.push(cop);
        let mut own: Vec<Action<'_>> = Vec::new();
        let mut corrections = 0;
        // Offenses may share a correction.
        let mut seen = HashSet::new();
        for (_, _, correction) in group {
            let Correction { range, replacement } = correction;
            if !seen.insert((range.start, range.end, replacement)) {
                continue;
            }
            let actions = (separate.iter())
                .find_map(|separate| separate.actions(source, cop, correction))
                .unwrap_or_else(|| vec![Action::of(correction)]);
            if add(&mut own, actions) {
                corrections += 1;
            }
        }
        if let Some(merged) = merge(made.clone(), own) {
            made = merged;
            count += corrections;
        }
    }
    let mut bytes = Vec::new();
    let mut offset = 0;
    for (range, replacement) in replacements(&made) {
        bytes.extend_from_slice(&source[offset..range.start]);
        bytes.extend_from_slice(replacement.as_bytes());
        offset = range.end;
    }
    bytes.extend_from_slice(&source[offset..]);
    Ok(AppliedCorrections { bytes, count })
}

/// Merges `actions` into `own`, which are both by offset, or leaves `own` as it
/// is when they clash.
fn add<'a>(own: &mut Vec<Action<'a>>, actions: Vec<Action<'a>>) -> bool {
    let (Some(first), Some(last)) = (actions.first(), actions.last()) else {
        return true;
    };
    let from = own.partition_point(|a| a.range.end < first.range.start);
    let to = own.partition_point(|a| a.range.start <= last.range.end);
    match merge(own[from..to].to_vec(), actions) {
        Some(merged) => {
            own.splice(from..to, merged);
            true
        }
        None => false,
    }
}

/// The range that `edits` reach over and its new text, or `None` when two of
/// them clash. Insertions at one offset keep the given order.
pub(crate) fn combined(source: &[u8], edits: &[Edit]) -> Option<(Range<usize>, Vec<u8>)> {
    merged_text(source, &actions(edits)?)
}

/// The indices of the `offenses`, in the order they were found, whose
/// correction clashes with one of its cop before it (`Parser::ClobberingError`
/// in RuboCop), for the cops that `corrects` has.
pub(crate) fn clashing(
    source: &[u8],
    offenses: &[Offense],
    separate: &SeparateEdits,
    corrects: impl Fn(&str) -> bool,
) -> Vec<usize> {
    // The edits that each cop made, by offset; `None` for one that does not
    // correct.
    let mut made: HashMap<&str, Option<Vec<Action<'_>>>> = HashMap::new();
    let mut clashing = Vec::new();
    for (index, offense) in offenses.iter().enumerate() {
        let Some(correction) = &offense.correction else {
            continue;
        };
        let made = made
            .entry(offense.cop)
            .or_insert_with(|| corrects(offense.cop).then(Vec::new));
        let Some(made) = made else {
            continue;
        };
        let actions = (separate.actions(source, offense.cop, correction))
            .unwrap_or_else(|| vec![Action::of(correction)]);
        if !add(made, actions) {
            clashing.push(index);
        }
    }
    clashing
}

/// The first of a cop's corrections that clashes with the ones before it: it
/// stops the cop in RuboCop (`Parser::ClobberingError`).
pub(crate) fn first_clash<'a>(
    corrections: impl Iterator<Item = Option<&'a Correction>>,
) -> Option<usize> {
    let mut made = Vec::new();
    for (index, correction) in corrections.enumerate() {
        let Some(correction) = correction else {
            continue;
        };
        match merge(made, vec![Action::of(correction)]) {
            Some(merged) => made = merged,
            None => return Some(index),
        }
    }
    None
}

fn merged_text(source: &[u8], actions: &[Action<'_>]) -> Option<(Range<usize>, Vec<u8>)> {
    let replacements = replacements(actions);
    let start = replacements.first()?.0.start;
    let mut text = Vec::new();
    let mut cursor = start;
    for (range, replacement) in replacements {
        text.extend_from_slice(source.get(cursor..range.start)?);
        text.extend_from_slice(replacement.as_bytes());
        cursor = range.end;
    }
    (cursor <= source.len()).then_some((start..cursor, text))
}

/// The actions of one correction.
fn actions(edits: &[Edit]) -> Option<Vec<Action<'_>>> {
    let mut parts: Vec<Action<'_>> = Vec::with_capacity(edits.len());
    for edit in edits {
        let mut action = Action::new(match edit {
            Edit::Replace(range, _) | Edit::Before(range, _) | Edit::After(range, _) => {
                range.clone()
            }
        });
        match edit {
            Edit::Replace(range, text) if range.is_empty() && text.is_empty() => continue,
            Edit::Replace(_, text) => action.text = Some(text),
            Edit::Before(_, text) | Edit::After(_, text) if text.is_empty() => continue,
            Edit::Before(_, text) => action.before.push(text),
            Edit::After(_, text) => action.after.push(text),
        }
        parts.push(action);
    }
    parts.sort_by_key(|action| (action.range.start, action.range.end));
    // An insertion at an offset is one action: its texts keep their order.
    parts.dedup_by(|next, last| {
        let same = next.range.is_empty()
            && next.range == last.range
            && next.after.is_empty()
            && last.after.is_empty()
            && next.text.is_none()
            && last.text.is_none();
        if same {
            last.before.append(&mut next.before);
        }
        same
    });
    let apart = parts
        .windows(2)
        .all(|pair| pair[0].range.end <= pair[1].range.start && pair[0].range != pair[1].range);
    if apart {
        return Some(parts);
    }
    let mut root = Action::new(0..usize::MAX);
    for action in parts {
        root = root.combine(action)?;
    }
    Some(root.children)
}

/// `made` with the actions of `more`, both by offset, or `None` when two
/// clash (`TreeRewriter#merge`).
fn merge<'a>(made: Vec<Action<'a>>, more: Vec<Action<'a>>) -> Option<Vec<Action<'a>>> {
    if made.is_empty() {
        return Some(more);
    }
    // Only actions that touch each other need RuboCop's hierarchy.
    let mut merged = Vec::with_capacity(made.len() + more.len());
    let (mut made, mut more) = (made.into_iter().peekable(), more.into_iter().peekable());
    loop {
        let start = |action: Option<&Action<'_>>| action.map_or(usize::MAX, |a| a.range.start);
        let mut end = start(made.peek()).min(start(more.peek()));
        if end == usize::MAX {
            return Some(merged);
        }
        let mut root = Action::new(0..usize::MAX);
        let mut added = Vec::new();
        loop {
            if let Some(action) = made.next_if(|a| a.range.start <= end) {
                end = end.max(action.range.end);
                root.children.push(action);
            } else if let Some(action) = more.next_if(|a| a.range.start <= end) {
                end = end.max(action.range.end);
                added.push(action);
            } else {
                break;
            }
        }
        if root.children.is_empty() {
            merged.append(&mut added);
            continue;
        }
        for action in added {
            root = root.combine(action)?;
        }
        merged.append(&mut root.children);
    }
}

/// The replacements of `actions`, by offset (`ordered_replacements`).
fn replacements<'a>(actions: &[Action<'a>]) -> Vec<(Range<usize>, &'a str)> {
    fn add<'a>(action: &Action<'a>, out: &mut Vec<(Range<usize>, &'a str)>) {
        let Range { start, end } = action.range;
        out.extend(action.before.iter().map(|text| (start..start, *text)));
        out.extend(action.text.map(|text| (start..end, text)));
        for child in &action.children {
            add(child, out);
        }
        out.extend(action.after.iter().map(|text| (end..end, *text)));
    }
    let mut out = Vec::with_capacity(actions.len());
    for action in actions {
        add(action, &mut out);
    }
    out
}

/// `Parser::Source::TreeRewriter::Action`: what happens to a range, and
/// inside it. The children are by offset and none overlap.
#[derive(Debug, Clone)]
struct Action<'a> {
    range: Range<usize>,
    before: Vec<&'a str>,
    text: Option<&'a str>,
    after: Vec<&'a str>,
    children: Vec<Action<'a>>,
}

impl<'a> Action<'a> {
    fn new(range: Range<usize>) -> Self {
        Action {
            range,
            before: Vec::new(),
            text: None,
            after: Vec::new(),
            children: Vec::new(),
        }
    }

    fn of(correction: &'a Correction) -> Self {
        let mut action = Action::new(correction.range.clone());
        if action.range.is_empty() {
            action.before.push(&correction.replacement);
        } else {
            action.text = Some(&correction.replacement);
        }
        action
    }

    /// `insertion?`: whether this adds text, and does not only delete.
    fn inserts(&self) -> bool {
        !self.before.is_empty()
            || !self.after.is_empty()
            || self.text.is_some_and(|text| !text.is_empty())
    }

    /// `do_combine`; `None` is a `ClobberingError`.
    fn combine(mut self, action: Action<'a>) -> Option<Self> {
        if action.range != self.range {
            return self.place(action);
        }
        if let (Some(old), Some(new)) = (self.text, action.text)
            && old != new
        {
            return None;
        }
        self.before.splice(0..0, action.before);
        self.text = action.text.or(self.text);
        self.after.extend(action.after);
        self.swallow()?.place_all(action.children)
    }

    fn place_all(self, actions: Vec<Action<'a>>) -> Option<Self> {
        actions.into_iter().try_fold(self, Action::place)
    }

    /// A replacement takes the place of the deletions inside it.
    fn swallow(mut self) -> Option<Self> {
        if self.text.is_some() {
            if self.children.iter().any(Action::inserts) {
                return None;
            }
            self.children.clear();
        }
        Some(self)
    }

    /// `place_in_hierarchy`, with its `analyse_hierarchy`.
    fn place(mut self, mut action: Action<'a>) -> Option<Self> {
        let Range { start, end } = action.range;
        let children = &mut self.children;
        let left = children.partition_point(|child| child.range.end <= start);
        let from = left.saturating_sub(1);
        let right = from + children[from..].partition_point(|child| child.range.start < end);
        let parent = if right < left {
            // Both are empty, at one offset.
            Some(right)
        } else if right == left {
            children.insert(left, action);
            return self.swallow();
        } else {
            (right == left + 1
                && children[left].range.start <= start
                && children[left].range.end >= end)
                .then_some(left)
        };
        if let Some(parent) = parent {
            let child = std::mem::replace(&mut children[parent], Action::new(0..0));
            children[parent] = child.combine(action)?;
            return self.swallow();
        }
        let mut inner: Vec<Action<'a>> = children.drain(left..right).collect();
        let mut crossed = Vec::new();
        if inner[0].range.start < start {
            crossed.push(inner.remove(0));
        }
        if inner.last().is_some_and(|last| last.range.end > end) {
            crossed.extend(inner.pop());
        }
        if crossed.is_empty() {
            let inside = std::mem::take(&mut action.children);
            action.children = inner;
            let action = action.swallow()?.place_all(inside)?;
            children.insert(left, action);
            return self.swallow();
        }
        // Deletions that cross become one.
        if action.inserts() || crossed.iter().any(Action::inserts) {
            return None;
        }
        children.splice(left..left, inner);
        for child in crossed {
            action.range.start = action.range.start.min(child.range.start);
            action.range.end = action.range.end.max(child.range.end);
        }
        self.swallow()?.combine(action)
    }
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
    /// the cops in `edits`.
    fn corrected(source: &str, edits: &[(&'static str, Range<usize>, &str)]) -> (String, usize) {
        let mut offenses: Vec<_> = edits
            .iter()
            .map(|(cop, range, text)| offense(cop, range.clone(), text))
            .collect();
        let applied = apply(source.as_bytes(), &offenses).unwrap();
        offenses.sort_by_key(|offense| std::cmp::Reverse(offense.cop));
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
    fn of_a_cops_corrections_that_clash_the_first_reported_is_made() {
        const COP: &str = "Lint/Debugger";
        let shared = offense(COP, 1..3, "y");
        for (offenses, bytes, count, clash) in [
            (
                vec![offense(COP, 0..4, "x"), offense(COP, 0..2, "y")],
                &b"xef"[..],
                1,
                vec![1],
            ),
            (
                vec![offense(COP, 0..2, "x"), offense(COP, 0..4, "y")],
                b"xcdef",
                1,
                vec![1],
            ),
            (
                vec![offense(COP, 3..5, "x"), offense(COP, 0..4, "y")],
                b"abcxf",
                1,
                vec![1],
            ),
            // Two that share a correction clash together, or count as one.
            (
                vec![offense(COP, 0..2, "x"), shared.clone(), shared.clone()],
                b"xcdef",
                1,
                vec![1, 2],
            ),
            (vec![shared.clone(), shared], b"aydef", 1, vec![]),
            // An insertion goes before the earlier ones at its offset.
            (
                vec![offense(COP, 1..1, "x"), offense(COP, 1..1, "y")],
                b"ayxbcdef",
                2,
                vec![],
            ),
        ] {
            let applied = apply(b"abcdef", &offenses).unwrap();
            assert_eq!(applied.bytes, bytes);
            assert_eq!(applied.count, count);
            let separate = SeparateEdits::default();
            assert_eq!(clashing(b"abcdef", &offenses, &separate, |_| true), clash);
        }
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
    fn edits_that_change_nothing_together_still_merge() {
        // `ab` moves to the end, behind what another cop inserts there.
        let moved = vec![
            Edit::Replace(0..2, String::new()),
            Edit::After(4..4, "ab".into()),
        ];
        let separate = SeparateEdits {
            of: HashMap::from([(("Style/Semicolon", 0, 4), vec![moved])]),
            new: Vec::new(),
        };
        let offenses = [
            offense("Layout/ExtraSpacing", 4..4, "x"),
            offense("Style/Semicolon", 0..4, "abab"),
        ];
        let applied = apply_separate(b"abab", &offenses, &[&separate]).unwrap();
        assert_eq!(applied.bytes, b"abxab");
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
            ("ag".into(), 3)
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
                ("axf".into(), 2)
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

    /// Values from RuboCop's corrector.
    #[test]
    fn insertions_go_outside_the_ones_made_before() {
        let offenses = [
            offense("Style/A", 0..0, "a"),
            offense("Style/B", 0..0, "b"),
            offense("Style/C", 0..1, "c"),
            offense("Style/D", 1..1, "d"),
        ];
        let applied = apply(b"x", &offenses).unwrap();
        assert_eq!(applied.bytes, b"bacd");
        assert_eq!(applied.count, 4);
    }

    /// Text put around a range stays when the range or a part of it is
    /// replaced, and clashes with a replacement of more.
    #[test]
    fn insertions_know_the_range_they_are_around() {
        let wrapped = vec![
            Edit::Before(2..4, "(".into()),
            Edit::After(2..4, ")".into()),
        ];
        for (range, corrected, count) in [
            (2..4, &b"ab(x)ef"[..], 2),
            (3..4, b"ab(cx)ef", 2),
            (4..5, b"ab(cd)xf", 2),
            (1..4, b"ab(cd)ef", 1),
        ] {
            let edits = SeparateEdits {
                of: HashMap::from([(("Lint/Debugger", 2, 4), vec![wrapped.clone()])]),
                ..Default::default()
            };
            let offenses = [
                offense("Lint/Debugger", 2..4, "(cd)"),
                offense("Style/Semicolon", range.clone(), "x"),
            ];
            let applied = apply_separate(b"abcdef", &offenses, &[&edits]).unwrap();
            assert_eq!(applied.bytes, corrected, "{range:?}");
            assert_eq!(applied.count, count, "{range:?}");
        }
    }

    /// Two cops may correct inside each other's corrections of several edits.
    #[test]
    fn corrections_of_several_edits_leave_the_text_between_them_free() {
        let edits = SeparateEdits {
            of: HashMap::from([(
                ("Lint/Debugger", 0, 6),
                vec![vec![
                    Edit::Replace(0..1, "x".into()),
                    Edit::Replace(5..6, "y".into()),
                ]],
            )]),
            ..Default::default()
        };
        let offenses = [
            offense("Lint/Debugger", 0..6, "xbcdey"),
            offense("Style/Semicolon", 2..3, "z"),
        ];
        let applied = apply_separate(b"abcdef", &offenses, &[&edits]).unwrap();
        assert_eq!(applied.bytes, b"xbzdey");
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
