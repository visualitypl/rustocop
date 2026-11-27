//! `Layout/HashAlignment`: the keys of a multi-line hash are aligned
//! (`key`), its separators (`separator`) or its keys, separators and values
//! (`table`), each style set for hash rockets and for colons, and either a
//! style or a list of styles to accept. `enforced_last_argument_hash_style`
//! skips the hash that ends a call's arguments.
use crate::{
    cops::{
        Companions, Cop, NodeContext,
        settings::{Kind, Setting, Values},
    },
    offense::{Correction, Offense},
    source::SourceFile,
};
use ruby_prism::Node;

/// An alignment class of RuboCop's `HashAlignmentStyles`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Format {
    Key,
    Table,
    Separator,
    KeywordSplat,
}
impl Format {
    fn parse(name: &str) -> Self {
        match name {
            "table" => Self::Table,
            "separator" => Self::Separator,
            _ => Self::Key,
        }
    }
    fn message(self) -> &'static str {
        match self {
            Self::Key => "Align the keys of a hash literal if they span more than one line.",
            Self::Separator => {
                "Align the separators of a hash literal if they span more than one line."
            }
            Self::Table => {
                "Align the keys and values of a hash literal if they span more than one line."
            }
            Self::KeywordSplat => {
                "Align keyword splats with the rest of the hash if it spans more than one line."
            }
        }
    }
}

/// `EnforcedLastArgumentHashStyle`.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum LastArgument {
    #[default]
    AlwaysInspect,
    AlwaysIgnore,
    IgnoreImplicit,
    IgnoreExplicit,
}

const STYLES: &[&str] = &["key", "separator", "table"];

#[derive(Clone, Default)]
pub struct HashAlignment {
    /// `EnforcedHashRocketStyle` and `EnforcedColonStyle`, without repeats;
    /// empty is `key`.
    rocket: Vec<Format>,
    colon: Vec<Format>,
    last_argument: LastArgument,
    /// Layout/ArgumentAlignment indents arguments to a fixed column.
    argument_alignment_fixed: bool,
}
impl Cop for HashAlignment {
    fn name(&self) -> &'static str {
        "Layout/HashAlignment"
    }
    fn settings(&self) -> &'static [Setting] {
        const ROCKET: Setting = Setting {
            name: "enforced_hash_rocket_style",
            kind: Kind::Choices(STYLES),
        };
        const COLON: Setting = Setting {
            name: "enforced_colon_style",
            kind: Kind::Choices(STYLES),
        };
        const LAST_ARGUMENT: Setting = Setting {
            name: "enforced_last_argument_hash_style",
            kind: Kind::Choice(&[
                "always_inspect",
                "always_ignore",
                "ignore_implicit",
                "ignore_explicit",
            ]),
        };
        &[ROCKET, COLON, LAST_ARGUMENT]
    }
    fn configure(&self, values: &Values) -> Option<Box<dyn Cop>> {
        let formats = |name, own: &Vec<Format>| match values.choices(name) {
            Some(names) => {
                let mut formats: Vec<Format> = Vec::new();
                for format in names.iter().map(|n| Format::parse(n)) {
                    if !formats.contains(&format) {
                        formats.push(format);
                    }
                }
                formats
            }
            None => own.clone(),
        };
        Some(Box::new(HashAlignment {
            rocket: formats("enforced_hash_rocket_style", &self.rocket),
            colon: formats("enforced_colon_style", &self.colon),
            last_argument: match values.choice("enforced_last_argument_hash_style") {
                Some("always_ignore") => LastArgument::AlwaysIgnore,
                Some("ignore_implicit") => LastArgument::IgnoreImplicit,
                Some("ignore_explicit") => LastArgument::IgnoreExplicit,
                Some(_) => LastArgument::AlwaysInspect,
                None => self.last_argument,
            },
            ..self.clone()
        }))
    }
    fn with_companions(&self, companions: &Companions) -> Option<Box<dyn Cop>> {
        Some(Box::new(HashAlignment {
            argument_alignment_fixed: companions.argument_alignment_fixed,
            ..self.clone()
        }))
    }
    fn safe_fixes(&self) -> bool {
        true
    }
    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        let elements: Vec<_> = if let Some(hash) = node.as_hash_node() {
            hash.elements().iter().collect()
        } else if let Some(hash) = node.as_keyword_hash_node() {
            hash.elements().iter().collect()
        } else {
            return;
        };
        if file.line_of(node.location().start_offset()) == file.last_line_of(node.location()) {
            return;
        }
        let elements: Vec<_> = elements.iter().map(|e| Element::new(file, e)).collect();
        let Some(first_index) = elements.iter().position(|e| e.pair.is_some()) else {
            return;
        };
        if self.argument_alignment_fixed
            && first_pair_on_selector_line(node, cx, file, &elements[first_index])
        {
            return;
        }
        if self.ignored_argument(node, cx) {
            return;
        }
        let hash = Hash::new(&elements, first_index);
        let checkable = |format: &Format| hash.checkable(*format);
        if !(self.rockets().iter().any(checkable) && self.colons().iter().any(checkable)) {
            return;
        }
        // Upstream `check_pairs`: the first pair's own deltas, then every
        // element's (the first pair again), by alignment class.
        let mut offenses_by: Vec<(Format, Vec<usize>)> = Vec::new();
        let mut column_deltas: Vec<((Format, usize), Deltas)> = Vec::new();
        let mut unalignable: Vec<Format> = Vec::new();
        let mut check_delta = |format: Format, index: usize, deltas: Deltas| {
            let slot = match offenses_by.iter().position(|(f, _)| *f == format) {
                Some(slot) => slot,
                None => {
                    offenses_by.push((format, Vec::new()));
                    offenses_by.len() - 1
                }
            };
            if deltas.is_zero() {
                return;
            }
            if deltas.key < -(elements[index].column as i64) {
                unalignable.push(format);
                return;
            }
            match column_deltas
                .iter_mut()
                .find(|(k, _)| *k == (format, index))
            {
                Some((_, old)) => *old = deltas,
                None => column_deltas.push(((format, index), deltas)),
            }
            offenses_by[slot].1.push(index);
        };
        let first = &elements[first_index];
        for &format in self.alignment_for(first) {
            check_delta(format, first_index, hash.deltas_for_first_pair(format));
        }
        for (index, element) in elements.iter().enumerate() {
            for &format in self.alignment_for(element) {
                check_delta(format, index, hash.deltas(file, format, element));
            }
        }
        // Upstream `add_offenses`: keyword splats, then the class with the
        // fewest offenses among those that can align every key.
        let splats = offenses_by
            .iter()
            .position(|(f, _)| *f == Format::KeywordSplat)
            .map(|i| offenses_by.remove(i));
        let mut chosen: Option<&(Format, Vec<usize>)> = None;
        for candidates in [true, false] {
            for entry in &offenses_by {
                if candidates && unalignable.contains(&entry.0) {
                    continue;
                }
                if chosen.is_none_or(|c| entry.1.len() < c.1.len()) {
                    chosen = Some(entry);
                }
            }
            if chosen.is_some() {
                break;
            }
        }
        let mut reported: Vec<usize> = Vec::new();
        for (format, indexes) in splats.iter().chain(chosen) {
            for &index in indexes {
                if reported.contains(&index) {
                    continue;
                }
                reported.push(index);
                let element = &elements[index];
                // The correction's deltas are those of the element's first
                // alignment class, whichever class reports it.
                let deltas = column_deltas
                    .iter()
                    .find(|(k, _)| *k == (self.alignment_for(element)[0], index))
                    .map(|(_, d)| d);
                let (line, col) = file.line_col(element.range.start);
                out.push(Offense {
                    correction: cx
                        .corrections_requested()
                        .then(|| {
                            correction(
                                file,
                                element,
                                deltas?,
                                cx.ancestors().next_back().unwrap_or(node),
                            )
                        })
                        .flatten(),
                    cop: self.name(),
                    severity: self.severity(),
                    message: format.message().into(),
                    line,
                    col,
                    end_line: element.last_line,
                });
            }
        }
    }
}
impl HashAlignment {
    fn rockets(&self) -> &[Format] {
        if self.rocket.is_empty() {
            &[Format::Key]
        } else {
            &self.rocket
        }
    }
    fn colons(&self) -> &[Format] {
        if self.colon.is_empty() {
            &[Format::Key]
        } else {
            &self.colon
        }
    }
    fn alignment_for(&self, element: &Element) -> &[Format] {
        match &element.pair {
            None => &[Format::KeywordSplat],
            Some(pair) if pair.rocket => self.rockets(),
            Some(_) => self.colons(),
        }
    }
    /// Upstream `on_send` (and `on_csend`, `on_super`, `on_yield`) ignoring
    /// the hash that is a call's last argument (a block pass is one too).
    fn ignored_argument(&self, node: &Node<'_>, cx: &NodeContext<'_, '_>) -> bool {
        let ignore = match self.last_argument {
            LastArgument::AlwaysInspect => return false,
            LastArgument::AlwaysIgnore => true,
            LastArgument::IgnoreExplicit => node.as_hash_node().is_some(),
            LastArgument::IgnoreImplicit => node.as_keyword_hash_node().is_some(),
        };
        if !ignore {
            return false;
        }
        let mut ancestors = cx.ancestors();
        let Some(arguments) = ancestors.next().and_then(|a| a.as_arguments_node()) else {
            return false;
        };
        if !arguments
            .arguments()
            .iter()
            .last()
            .is_some_and(|a| same(&a, node))
        {
            return false;
        }
        let block_pass =
            |block: Option<Node<'_>>| block.is_some_and(|b| b.as_block_argument_node().is_some());
        match ancestors.next() {
            Some(parent @ Node::CallNode { .. }) => {
                !block_pass(parent.as_call_node().and_then(|c| c.block()))
            }
            Some(parent @ Node::SuperNode { .. }) => {
                !block_pass(parent.as_super_node().and_then(|c| c.block()))
            }
            Some(Node::YieldNode { .. }) => true,
            _ => false,
        }
    }
}
/// Upstream's deltas: how far the key, the separator and the value are from
/// where the alignment wants them (absent ones are 0).
#[derive(Default, Clone, Copy)]
struct Deltas {
    key: i64,
    separator: i64,
    value: i64,
}
impl Deltas {
    fn is_zero(&self) -> bool {
        self.key == 0 && self.separator == 0 && self.value == 0
    }
}
/// A pair's parser-translation anchors: the key (a label excludes its colon),
/// the operator (`=>` or the label colon) and the value, if not omitted.
struct Pair {
    key: std::ops::Range<usize>,
    operator: std::ops::Range<usize>,
    rocket: bool,
    value: Option<usize>,
}
/// A `pair` or `kwsplat` (including an anonymous `**`) hash element, with
/// the columns the alignments measure (character columns, as upstream's).
struct Element {
    range: std::ops::Range<usize>,
    first_line: u32,
    last_line: u32,
    /// Column of the element (its key) start, as upstream `loc.column`.
    column: usize,
    pair: Option<Pair>,
    /// The key's lines and its last column; a keyword splat is its own key.
    key_first_line: u32,
    key_last_line: u32,
    key_end_column: usize,
    /// The key's length in characters.
    key_length: usize,
    operator_column: usize,
    operator_end_column: usize,
    value_line: Option<u32>,
    value_column: usize,
}
impl Element {
    fn new(file: &SourceFile, node: &Node<'_>) -> Self {
        let loc = node.location();
        let range = loc.start_offset()..loc.end_offset();
        let pair = node.as_assoc_node().map(|assoc| {
            let key = assoc.key().location();
            let key = key.start_offset()..key.end_offset();
            let (operator, rocket) = match assoc.operator_loc() {
                Some(op) => (op.start_offset()..op.end_offset(), true),
                None => (key.end - 1..key.end, false),
            };
            let value = assoc.value();
            Pair {
                key: if rocket { key } else { key.start..key.end - 1 },
                operator,
                rocket,
                value: value
                    .as_implicit_node()
                    .is_none()
                    .then(|| value.location().start_offset()),
            }
        });
        let col = |offset| super::alignment::effective_column(file, offset);
        let last_line =
            |r: &std::ops::Range<usize>| file.line_of(r.end.saturating_sub(1).max(r.start));
        let key = pair.as_ref().map_or(range.clone(), |p| p.key.clone());
        Self {
            first_line: file.line_of(range.start),
            last_line: last_line(&range),
            column: col(range.start),
            key_first_line: file.line_of(key.start),
            key_last_line: last_line(&key),
            key_end_column: col(key.end),
            key_length: String::from_utf8_lossy(&file.bytes[key.clone()])
                .chars()
                .count(),
            operator_column: pair.as_ref().map_or(0, |p| col(p.operator.start)),
            operator_end_column: pair.as_ref().map_or(0, |p| col(p.operator.end)),
            value_line: pair.as_ref().and_then(|p| p.value).map(|v| file.line_of(v)),
            value_column: pair.as_ref().and_then(|p| p.value).map_or(0, col),
            range,
            pair,
        }
    }
    /// Upstream `HashElementNode#same_line?`.
    fn same_line(&self, other: &Element) -> bool {
        self.last_line == other.first_line || self.first_line == other.last_line
    }
    fn rocket(&self) -> bool {
        self.pair.as_ref().is_some_and(|p| p.rocket)
    }
    fn omission(&self) -> bool {
        self.pair.as_ref().is_some_and(|p| p.value.is_none())
    }
    fn multiline_key(&self) -> bool {
        self.key_first_line != self.key_last_line
    }
    /// `key_delta`: left or right key edges, 0 on a shared line (and for a
    /// keyword splat when aligning right).
    fn key_delta(&self, other: &Element, right: bool) -> i64 {
        if self.same_line(other) {
            0
        } else if right {
            if self.pair.is_none() || other.pair.is_none() {
                0
            } else {
                self.key_end_column as i64 - other.key_end_column as i64
            }
        } else {
            self.column as i64 - other.column as i64
        }
    }
}
/// The facts about a hash that the alignments share.
struct Hash<'a> {
    first: &'a Element,
    /// `target_operator_column` and `max_delimiter_width` of the table.
    operator_column: i64,
    delimiter_width: i64,
    pairs_on_same_line: bool,
    mixed_delimiters: bool,
    alignable_values: bool,
}
impl<'a> Hash<'a> {
    fn new(elements: &'a [Element], first_index: usize) -> Self {
        let first = &elements[first_index];
        let pairs: Vec<&Element> = elements.iter().filter(|e| e.pair.is_some()).collect();
        let mut candidates: Vec<i64> = pairs
            .iter()
            .filter(|p| p.multiline_key())
            .map(|p| p.key_end_column as i64 + 1)
            .collect();
        let key_width = pairs
            .iter()
            .filter(|p| !p.multiline_key())
            .map(|p| p.key_length)
            .max()
            .unwrap_or(0);
        if key_width > 0 {
            candidates.push((first.column + key_width + 1) as i64);
        }
        Hash {
            first,
            operator_column: candidates.into_iter().max().unwrap_or(0),
            delimiter_width: if pairs.iter().any(|p| p.rocket()) {
                4
            } else {
                2
            },
            pairs_on_same_line: pairs.windows(2).any(|w| w[0].same_line(w[1])),
            mixed_delimiters: pairs.iter().any(|p| p.rocket()) && pairs.iter().any(|p| !p.rocket()),
            alignable_values: !first.omission()
                && pairs.iter().all(|p| {
                    p.omission() || p.value_line.is_none_or(|line| line == p.key_last_line)
                }),
        }
    }
    /// `checkable_layout?`.
    fn checkable(&self, format: Format) -> bool {
        match format {
            Format::Table | Format::Separator => {
                !self.pairs_on_same_line && !self.mixed_delimiters && self.alignable_values
            }
            Format::Key | Format::KeywordSplat => true,
        }
    }
    /// `deltas_for_first_pair`.
    fn deltas_for_first_pair(&self, format: Format) -> Deltas {
        let first = self.first;
        match format {
            Format::Key => key_spacing(first),
            Format::Table => {
                let separator = if first.rocket() {
                    self.operator_column - first.operator_column as i64
                } else {
                    0
                };
                Deltas {
                    key: 0,
                    separator,
                    value: self.table_value_delta(first) - separator,
                }
            }
            Format::Separator | Format::KeywordSplat => Deltas::default(),
        }
    }
    /// `deltas(first_pair, current_pair)`.
    fn deltas(&self, file: &SourceFile, format: Format, current: &Element) -> Deltas {
        let first = self.first;
        let begins_line = super::alignment::starts_line(file, current.range.start);
        match format {
            Format::Key if begins_line => Deltas {
                key: first.key_delta(current, false),
                ..key_spacing(current)
            },
            Format::KeywordSplat if begins_line => Deltas {
                key: first.key_delta(current, false),
                ..Deltas::default()
            },
            Format::Key | Format::KeywordSplat => Deltas::default(),
            Format::Separator if first.multiline_key() || current.multiline_key() => {
                Deltas::default()
            }
            Format::Table | Format::Separator => {
                let table = format == Format::Table;
                let key = first.key_delta(current, !table);
                let shift = if current.multiline_key() { 0 } else { key };
                let separator = if current.rocket() {
                    let rocket = if table {
                        self.operator_column - current.operator_column as i64
                    } else if first.same_line(current) || first.rocket() != current.rocket() {
                        0
                    } else {
                        first.operator_column as i64 - current.operator_column as i64
                    };
                    rocket - shift
                } else {
                    0
                };
                let value = if table {
                    self.table_value_delta(current)
                } else if std::ptr::eq(first, current) || current.omission() {
                    0
                } else {
                    first.operator_end_column as i64 + 1 - current.value_column as i64
                };
                Deltas {
                    key,
                    separator,
                    value: value - shift - separator,
                }
            }
        }
    }
    /// `TableAlignment#value_delta`.
    fn table_value_delta(&self, current: &Element) -> i64 {
        if current.omission() {
            0
        } else {
            self.operator_column + self.delimiter_width - 1 - current.value_column as i64
        }
    }
}
/// `KeyAlignment#separator_delta` and `#value_delta` for a pair: one space
/// before a rocket and one space before a value on the key's line.
fn key_spacing(element: &Element) -> Deltas {
    let Some(pair) = &element.pair else {
        return Deltas::default();
    };
    let separator = if pair.rocket {
        element.key_end_column as i64 + 1 - element.operator_column as i64
    } else {
        0
    };
    let value = match element.value_line {
        Some(line) if line == element.key_first_line => {
            element.operator_end_column as i64 + 1 - element.value_column as i64
        }
        _ => 0,
    };
    Deltas {
        key: 0,
        separator,
        value,
    }
}
/// Upstream `correct_node`: independent insertions before, or removals of
/// the characters just before, the key, the separator and the value (or the
/// whole element). Only horizontal whitespace on one line is ever removed;
/// anything else, literal interiors and the closed source observers hold.
fn correction(
    file: &SourceFile,
    element: &Element,
    deltas: &Deltas,
    root: &Node<'_>,
) -> Option<Correction> {
    let mut edits = Vec::new();
    match &element.pair {
        Some(pair) if pair.value.is_some() => {
            edits.push((pair.key.start, deltas.key));
            edits.push((pair.operator.start, deltas.separator));
            edits.push((pair.value?, deltas.value));
        }
        _ => edits.push((element.range.start, deltas.key)),
    }
    edits.retain(|(_, delta)| *delta != 0);
    edits.sort_unstable();
    let mut ranges = Vec::new();
    for &(offset, delta) in &edits {
        let range = if delta > 0 {
            offset..offset
        } else {
            let start = offset.checked_sub(delta.unsigned_abs() as usize)?;
            if !file.bytes[start..offset]
                .iter()
                .all(|b| matches!(b, b' ' | b'\t' | b'\x0b' | b'\x0c'))
            {
                return None;
            }
            start..offset
        };
        if ranges
            .last()
            .is_some_and(|last: &std::ops::Range<usize>| last.end > range.start)
            || file.literal_interior_at(root, offset)
        {
            return None;
        }
        ranges.push(range);
    }
    let (start, end) = (ranges.first()?.start, ranges.last()?.end);
    let mut replacement = Vec::new();
    let mut cursor = start;
    for (range, (_, delta)) in ranges.iter().zip(&edits) {
        replacement.extend_from_slice(&file.bytes[cursor..range.start]);
        if *delta > 0 {
            replacement.extend(std::iter::repeat_n(b' ', *delta as usize));
        }
        cursor = range.end;
    }
    replacement.extend_from_slice(&file.bytes[cursor..end]);
    Some(Correction {
        range: start..end,
        replacement: String::from_utf8(replacement).ok()?,
    })
}
/// `autocorrect_incompatible_with_other_cops?` under ArgumentAlignment's
/// fixed indentation: a call's hash whose first pair is on the line of the
/// argument before it (a double-splatted hash's first expression), or else of
/// the selector, is left to that cop. The parser's parent of a hash argument
/// or receiver is the call.
fn first_pair_on_selector_line(
    node: &Node<'_>,
    cx: &NodeContext<'_, '_>,
    file: &SourceFile,
    first: &Element,
) -> bool {
    let mut ancestors = cx.ancestors();
    let (call, argument) = match ancestors.next() {
        Some(arguments) if arguments.as_arguments_node().is_some() => {
            (ancestors.next().and_then(|c| c.as_call_node()), true)
        }
        Some(parent) => (
            parent
                .as_call_node()
                .filter(|c| c.receiver().is_some_and(|r| same(&r, node))),
            false,
        ),
        None => (None, false),
    };
    let Some(call) = call else {
        return false;
    };
    let elements = match node {
        Node::HashNode { .. } => node.as_hash_node().map(|h| h.elements()),
        _ => node.as_keyword_hash_node().map(|h| h.elements()),
    };
    let splatted = elements
        .and_then(|e| e.iter().next())
        .and_then(|e| e.as_assoc_splat_node())
        .and_then(|s| s.value());
    let left_sibling = splatted.or_else(|| {
        argument
            .then(|| {
                let arguments = call.arguments()?;
                let mut previous = None;
                for a in arguments.arguments().iter() {
                    if same(&a, node) {
                        return previous;
                    }
                    previous = Some(a);
                }
                None
            })
            .flatten()
    });
    let selector = left_sibling.map_or_else(
        || {
            call.message_loc().map_or_else(
                || {
                    let loc = call.location();
                    loc.start_offset()..loc.end_offset()
                },
                |l| l.start_offset()..l.end_offset(),
            )
        },
        |n| n.location().start_offset()..n.location().end_offset(),
    );
    // HashAlignment's own `same_line?`: the first or the last line.
    let pair_line = file.line_of(first.range.start);
    file.line_of(selector.start) == pair_line
        || file.line_of(selector.end.saturating_sub(1).max(selector.start)) == pair_line
}
fn same(a: &Node<'_>, b: &Node<'_>) -> bool {
    let (a, b) = (a.location(), b.location());
    (a.start_offset(), a.end_offset()) == (b.start_offset(), b.end_offset())
}
#[cfg(test)]
mod tests {
    //! Ported from RuboCop hash_alignment_spec.rb at 97f30c4
    //! (MIT, Copyright (c) 2012–26 Bozhidar Batsov).
    use super::*;
    use crate::{
        cops::testing::{assert_correction, correction_offenses},
        pipeline::lint_str,
    };
    const KEYS: &str = "Align the keys of a hash literal if they span more than one line.";
    const SPLAT: &str =
        "Align keyword splats with the rest of the hash if it spans more than one line.";
    fn offenses(source: &str) -> Vec<Offense> {
        lint_str(source)
            .into_iter()
            .filter(|o| o.cop == HashAlignment::default().name())
            .collect()
    }
    fn check(before: &str, after: &str, expected: &[(u32, u32, u32, &str)]) {
        let found: Vec<_> = offenses(before)
            .into_iter()
            .map(|o| (o.line, o.col, o.end_line, o.message))
            .collect();
        let expected: Vec<_> = expected
            .iter()
            .map(|(l, c, e, m)| (*l, *c, *e, m.to_string()))
            .collect();
        assert_eq!(found, expected, "{before}");
        assert_correction(&HashAlignment::default(), before, after);
        assert!(offenses(after).is_empty(), "{after}");
    }
    #[test]
    fn always_inspect_last_argument_hashes_of_calls_super_yield_and_safe_calls() {
        for (open, close) in [
            ("func(", ")"),
            ("func({", "})"),
            ("super(", ")"),
            ("super({", "})"),
            ("yield(", ")"),
            ("yield({", "})"),
            ("foo&.bar(", ")"),
            ("foo&.bar({", "})"),
        ] {
            // Top-level `yield` is invalid Ruby 3.4; the method body is not.
            let pad = " ".repeat(open.len());
            check(
                &format!("def m\n{open}a: 0,\n  b: 1{close}\nend\n"),
                &format!("def m\n{open}a: 0,\n{pad}b: 1{close}\nend\n"),
                &[(3, 3, 3, KEYS)],
            );
        }
        for (open, close) in [("func(", ")"), ("func({", "})")] {
            let pad = " ".repeat(open.len());
            check(
                &format!("{open}a:,\n  b:{close}\n"),
                &format!("{open}a:,\n{pad}b:{close}\n"),
                &[(2, 3, 2, KEYS)],
            );
        }
    }
    #[test]
    fn default_configuration_keys_separators_and_values() {
        check(
            "hash1 = {\n  a: 0,\n   bb: 1\n}\nhash2 = {\n  'ccc' => 2,\n 'dddd'  =>  2\n}\n",
            "hash1 = {\n  a: 0,\n  bb: 1\n}\nhash2 = {\n  'ccc' => 2,\n  'dddd' => 2\n}\n",
            &[(3, 4, 3, KEYS), (7, 2, 7, KEYS)],
        );
        check(
            "hash = { a: 1, b: 2,\n        c: 3 }\n",
            "hash = { a: 1, b: 2,\n         c: 3 }\n",
            &[(2, 9, 2, KEYS)],
        );
        check(
            "hash1 = {\n  a:   0,\n  bb:1,\n}\nhash2 = {\n  'ccc'=> 2,\n  'dddd' =>  3\n}\n",
            "hash1 = {\n  a: 0,\n  bb: 1,\n}\nhash2 = {\n  'ccc' => 2,\n  'dddd' => 3\n}\n",
            &[
                (2, 3, 2, KEYS),
                (3, 3, 3, KEYS),
                (6, 3, 6, KEYS),
                (7, 3, 7, KEYS),
            ],
        );
        check(
            "hash = {\n    'a' => 0,\n  'bbb' => 1\n}\n",
            "hash = {\n    'a' => 0,\n    'bbb' => 1\n}\n",
            &[(3, 3, 3, KEYS)],
        );
        check(
            "hash = {\n  'a'   => 0,\n  'bbb' => 1\n}\n",
            "hash = {\n  'a' => 0,\n  'bbb' => 1\n}\n",
            &[(2, 3, 2, KEYS)],
        );
        check(
            "hash = {\n  'a' =>  (\n    ),\n  'bbb' => 1\n}\n",
            "hash = {\n  'a' => (\n    ),\n  'bbb' => 1\n}\n",
            &[(2, 3, 3, KEYS)],
        );
        check(
            "func(a: 0,\n  b: 1)\n",
            "func(a: 0,\n     b: 1)\n",
            &[(2, 3, 2, KEYS)],
        );
        check(
            "func(a: 0,\n   bbb: 1)\n",
            "func(a: 0,\n     bbb: 1)\n",
            &[(2, 4, 2, KEYS)],
        );
    }
    #[test]
    fn mixed_styles_and_keyword_splats() {
        check(
            "hash1 = { a: 0,\n     bb: 1,\n           ccc: 2 }\nhash2 = { :a   => 0,\n  :bb  => 1,\n            :ccc  =>2 }\nhash3 = { 'a'   =>   0,\n               'bb'  => 1,\n    'ccc'  =>2 }\n",
            "hash1 = { a: 0,\n          bb: 1,\n          ccc: 2 }\nhash2 = { :a => 0,\n          :bb => 1,\n          :ccc => 2 }\nhash3 = { 'a' => 0,\n          'bb' => 1,\n          'ccc' => 2 }\n",
            &[
                (2, 6, 2, KEYS),
                (3, 12, 3, KEYS),
                (4, 11, 4, KEYS),
                (5, 3, 5, KEYS),
                (6, 13, 6, KEYS),
                (7, 11, 7, KEYS),
                (8, 16, 8, KEYS),
                (9, 5, 9, KEYS),
            ],
        );
        check(
            "Hash(foo: 'bar',\n       **extra_params\n)\n",
            "Hash(foo: 'bar',\n     **extra_params\n)\n",
            &[(2, 8, 2, SPLAT)],
        );
        check(
            "{foo: 'bar',\n       **extra_params\n}\n",
            "{foo: 'bar',\n **extra_params\n}\n",
            &[(2, 8, 2, SPLAT)],
        );
        check(
            "def f(**)\n  g(a: 1,\n      **)\nend\n",
            "def f(**)\n  g(a: 1,\n    **)\nend\n",
            &[(3, 7, 3, SPLAT)],
        );
    }
    #[test]
    fn accepted_pinned_shapes() {
        for source in [
            "hash1 = {\n  aa: 0,\n  b: 1,\n}\nhash2 = {\n  :a => 0,\n  :bb => 1\n}\nhash3 = {\n  'a' => 0,\n  'bb' => 1\n}\n",
            "hash = {\n  'a' =>\n    0,\n  'bbb' => 1\n}\n",
            "func(a: 0,\n     b: 1)\n",
            "h = {}\n",
            "func(a: 0, bb: 1)\n",
            "func(a: 1, bb: 2,\n     ccc: 3, dddd: 4)\n",
            "render :json => {:a => messages,\n                 :b => :json}, :status => 404\ndef example\n  a(\n    b: :c,\n    d: e(\n      f: g\n    ), h: :i)\nend\n",
            "func(a:, bb:)\n",
            "func(a:, bb:,\n     ccc:, dddd:)\n",
            "render :json => {a:,\n                 b:}, :status => 404\ndef example\n  a(\n    b:,\n    c: d(\n      e:\n    ), f:)\nend\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
    #[test]
    fn yield_and_super_without_arguments_and_lookalikes_are_ignored() {
        for source in [
            "def m\n  yield\nend\n",
            "def m\n  super\nend\n",
            "case x\nin {a: 1,\n  b: 2}\nend\n",
            "{**a,\n  **b}\n",
            "h = {\n  'Ｒｕｂｙ' => 1,\n  'x' => 2\n}\n",
            "h = {\n  a:\t1,\n  b: 2\n}\n",
            "f(a, b: 1,\n     c: 2)\n",
            "x = {a: 1, b: {c: 1,\n               d: 2}}\n",
        ] {
            assert!(offenses(source).is_empty(), "{source}");
        }
    }
    #[test]
    fn index_arguments_kwsplat_first_elements_and_nested_hashes() {
        check(
            "x[a: 1,\n   b: 2]\n",
            "x[a: 1,\n  b: 2]\n",
            &[(2, 4, 2, KEYS)],
        );
        check(
            "{**a,\n  b: 1,\n c: 2}\n",
            "{**a,\n  b: 1,\n  c: 2}\n",
            &[(3, 2, 3, KEYS)],
        );
        check(
            "f(\n  **a,\n    b: 1)\n",
            "f(\n    **a,\n    b: 1)\n",
            &[(2, 3, 2, SPLAT)],
        );
        check(
            "x = {a: {c: 1,\n   d: 2},\n  b: 3}\n",
            "x = {a: {c: 1,\n         d: 2},\n     b: 3}\n",
            &[(2, 4, 2, KEYS), (3, 3, 3, KEYS)],
        );
    }
    #[test]
    fn continued_separators_and_multiline_keys_use_upstream_columns() {
        check(
            "h = {\n  'a' \\\n        => 1,\n  'b' => 2\n}\n",
            "h = {\n  'a' \\\n      => 1,\n  'b' => 2\n}\n",
            &[(2, 3, 3, KEYS)],
        );
        check(
            "h = {\n  \"a\n\"  => 1,\n  'b' => 2\n}\n",
            "h = {\n  \"a\n\" => 1,\n  'b' => 2\n}\n",
            &[(2, 3, 3, KEYS)],
        );
    }
    #[test]
    fn wide_hashes_report_and_correct_each_pair_once() {
        let source = format!("h = {{\n  a0: 0,\n{}}}\n", "   b: 1,\n".repeat(5000));
        let found = correction_offenses(&HashAlignment::default(), &source);
        assert_eq!(found.len(), 5000);
        assert!(found.iter().all(|o| o.correction.is_some()));
        let source = "h = {\n  a:  0,\n  b: 1\n}\n";
        let found = correction_offenses(&HashAlignment::default(), source);
        assert_eq!(found.len(), 1);
    }

    fn styled(cop: &HashAlignment, source: &str) -> Vec<(u32, u32, String)> {
        crate::pipeline::lint_str_with(&[cop], source)
            .into_iter()
            .map(|o| (o.line, o.col, o.message))
            .collect()
    }
    fn cop(rocket: &[Format], colon: &[Format], last_argument: LastArgument) -> HashAlignment {
        HashAlignment {
            rocket: rocket.to_vec(),
            colon: colon.to_vec(),
            last_argument,
            argument_alignment_fixed: false,
        }
    }

    #[test]
    fn table_and_separator_styles() {
        use Format::{Key, Separator, Table};
        const TABLE: &str =
            "Align the keys and values of a hash literal if they span more than one line.";
        const SEPARATOR: &str =
            "Align the separators of a hash literal if they span more than one line.";
        let table = cop(&[Table], &[Table], LastArgument::AlwaysInspect);
        assert_eq!(styled(&table, "h = {\n  a:   1,\n  bbb: 2\n}\n"), []);
        assert_eq!(
            styled(&table, "h = {\n  a: 1,\n  bbb: 2\n}\n"),
            [(2, 3, TABLE.into())]
        );
        assert_eq!(
            styled(&table, "h = {\n  'a'   => 1,\n  'bbb' => 2\n}\n"),
            []
        );
        assert_correction(
            &table,
            "h = {\n  a: 1,\n  bbb: 2\n}\n",
            "h = {\n  a:   1,\n  bbb: 2\n}\n",
        );
        let separator = cop(&[Separator], &[Separator], LastArgument::AlwaysInspect);
        assert_eq!(styled(&separator, "h = {\n    a: 1,\n  bbb: 2\n}\n"), []);
        assert_eq!(
            styled(&separator, "h = {\n  a: 1,\n  bbb: 2\n}\n"),
            [(3, 3, SEPARATOR.into())]
        );
        // Mixed delimiters cannot be laid out as a table or by separators.
        assert_eq!(styled(&table, "h = {\n  a: 1,\n  'b' => 2\n}\n"), []);
        // With several styles, the one with the fewest offenses reports.
        let either = cop(&[Key], &[Key, Table], LastArgument::AlwaysInspect);
        assert_eq!(styled(&either, "h = {\n  a:   1,\n  bbb: 2\n}\n"), []);
        assert_eq!(styled(&either, "h = {\n  a: 1,\n  bbb: 2\n}\n"), []);
    }

    #[test]
    fn last_argument_hashes_can_be_ignored() {
        let implicit = "def f\n  yield(a: 0,\n    b: 1)\nend\n";
        let explicit = "def f\n  yield({a: 0,\n    b: 1})\nend\n";
        let call = "foo(a: 0,\n  b: 1)\n";
        for (style, ignored) in [
            (LastArgument::AlwaysInspect, [false, false, false]),
            (LastArgument::AlwaysIgnore, [true, true, true]),
            (LastArgument::IgnoreImplicit, [true, false, true]),
            (LastArgument::IgnoreExplicit, [false, true, false]),
        ] {
            let cop = cop(&[], &[], style);
            for (source, ignored) in [implicit, explicit, call].into_iter().zip(ignored) {
                assert_eq!(styled(&cop, source).is_empty(), ignored, "{source}");
            }
        }
        // A block pass is the last argument.
        let ignore = cop(&[], &[], LastArgument::AlwaysIgnore);
        assert_eq!(styled(&ignore, "foo(a: 0,\n  b: 1, &blk)\n").len(), 1);
        assert_correction(
            &cop(&[], &[], LastArgument::IgnoreImplicit),
            explicit,
            "def f\n  yield({a: 0,\n         b: 1})\nend\n",
        );
    }
}
