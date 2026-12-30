//! Shared AST helpers for cops: structural node equality and the literal,
//! variable and constant predicates RuboCop's cops are written against.
//!
//! RuboCop compares nodes with `==`, which is structural: same node type,
//! same children, regardless of formatting. [`Fingerprint`] is the analogue
//! for Prism nodes: a token stream of node kinds, leaf values and the
//! node-owned source text between children (operators, names, keywords), with
//! whitespace, parentheses, semicolons and line continuations dropped.
//!
//! Spellings that the parser gem (and so RuboCop) maps to the same node are
//! normalized: `and`/`&&`, `or`/`||`, `not x`/`!x`, `a.b`/`a::b`,
//! `:a => 1`/`a: 1`, `do…end`/`{…}`, array and hash delimiters (`%w[a]`,
//! `['a']`), keyword hashes vs braced hashes (`foo(a: 1)`/`foo({a: 1})`),
//! and implicit keyword values (`foo(a:)`/`foo(a: a)`).
//!
//! [`fingerprint`] errs towards "different" for the other spellings of one
//! node (`x.!` and `!x`). To compare as RuboCop does, use `same_ast`,
//! `fingerprint_for_detection` or, for nodes RuboCop keeps in a `Hash` or a
//! `Set`, `fingerprint_for_duplicate`: those are of the parser gem's tree,
//! where `b if a` is `if a then b end` and `->{}` is `lambda {}`.

use std::{
    hash::{Hash, Hasher},
    marker::PhantomData,
    mem::discriminant,
};

use ruby_prism::{CallNode, Location, Node};

pub(crate) mod require_literal;

use crate::{
    cops::walk::{NodeVisitor, walk},
    source::SourceFile,
};

use super::lint::literal_assignment_in_condition::{ScopeLiteral, literal_with_profile};

/// The receiver of a `def` as RuboCop's AST has it: without its syntactic
/// parentheses, but with any further grouping.
pub fn def_receiver<'pr>(def: &ruby_prism::DefNode<'pr>) -> Option<Node<'pr>> {
    let receiver = def.receiver()?;
    let Some(body) = receiver.as_parentheses_node().and_then(|p| p.body()) else {
        return Some(receiver);
    };
    let Some(statements) = body.as_statements_node() else {
        return Some(body);
    };
    match statements.body().len() {
        1 => statements.body().first(),
        _ => Some(receiver),
    }
}

/// End-exclusive end of the node's expression as RuboCop's AST sees it.
/// Prism includes a literal block in a call and subsequent clauses in a
/// `rescue`; neither belongs to the send/resbody highlight. Cops reporting
/// the entire block expression instead use the call's full location.
pub fn source_end(node: &Node<'_>) -> usize {
    if let Some(call) = node.as_call_node() {
        let mut end = call
            .message_loc()
            .map_or(call.location().start_offset(), |loc| loc.end_offset());
        if let Some(closing) = call.closing_loc() {
            end = end.max(closing.end_offset());
        }
        // For `object[index] = value`, the closing `]` precedes the final
        // argument (the value). For unary calls, the receiver follows the
        // selector. Both still belong to the send highlight.
        let arguments = call.arguments();
        let arguments = arguments.iter().flat_map(|a| a.arguments().iter());
        let block = (call.block()).filter(|block| block.as_block_argument_node().is_some());
        for part in arguments.chain(block).chain(call.receiver()) {
            end = end.max(part.location().end_offset());
        }
        return end;
    }
    if let Some(rescue) = node.as_rescue_node() {
        let mut end = rescue.keyword_loc().end_offset();
        for exception in rescue.exceptions().iter().chain(rescue.reference()) {
            end = end.max(exception.location().end_offset());
        }
        if let Some(then) = rescue.then_keyword_loc() {
            end = end.max(then.end_offset());
        }
        if let Some(body) = rescue.statements() {
            end = end.max(body.location().end_offset());
        }
        return end;
    }
    // The parent's `end` closes an `elsif`.
    if let Some(branch) = node.as_if_node()
        && (branch.if_keyword_loc()).is_some_and(|keyword| keyword.as_slice() == b"elsif")
    {
        return match branch.subsequent() {
            Some(other) => match other.as_else_node() {
                Some(other) => (other.statements())
                    .map_or(other.else_keyword_loc(), |body| body.location())
                    .end_offset(),
                None => source_end(&other),
            },
            None => (branch.statements())
                .map_or(branch.predicate().location(), |body| body.location())
                .end_offset(),
        };
    }
    node.location().end_offset()
}

/// A structural fingerprint of a node: equal fingerprints mean structurally
/// equal nodes. Only meaningful for nodes from the same parse (except those
/// from [`fingerprint_ignoring_grouping`]). The lifetime is only nominal
/// (and covariant), so fingerprints of two parses can be compared.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Fingerprint<'pr>(Vec<Token>, PhantomData<&'pr ()>);

impl Fingerprint<'_> {
    /// Fingerprints own all their tokens, so source-local caches can retain them
    /// without borrowing the parse tree.
    pub(crate) fn into_owned(self) -> Fingerprint<'static> {
        Fingerprint(self.0, PhantomData)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Token {
    /// A branch node opens; its children's tokens follow.
    Open(Kind),
    /// A branch node closes, carrying its own (normalized) source text.
    Close(Vec<u8>),
    /// A leaf node and its value.
    Leaf(Kind, Vec<u8>),
    /// An imaginary literal, as `Complex#==` compares it.
    Complex(ComplexValue),
}

/// The number of an imaginary literal. `Complex#==` compares its parts by
/// value across the number kinds, exactly unless one of them is a float.
#[derive(Debug, Clone)]
struct ComplexValue {
    /// The sign, numerator and denominator of an integer or a rational.
    exact: Option<(bool, Vec<u32>, Vec<u32>)>,
    rounded: f64,
}

impl ComplexValue {
    fn new(node: &Node<'_>, negated: bool) -> Self {
        let digits = |n: ruby_prism::Integer<'_>| {
            let (negative, digits) = n.to_u32_digits();
            let mut digits = digits.to_vec();
            while digits.last() == Some(&0) {
                digits.pop();
            }
            ((negative != negated) && !digits.is_empty(), digits)
        };
        if let Some(n) = node.as_float_node() {
            let value = n.value();
            return Self {
                exact: None,
                rounded: if negated { -value } else { value },
            };
        }
        let (numerator, denominator) = match node.as_rational_node() {
            Some(n) => (n.numerator(), digits(n.denominator()).1),
            None => (node.as_integer_node().unwrap().value(), vec![1]),
        };
        let (negative, numerator) = digits(numerator);
        // The literal's own text rounds right even when both the exact
        // numerator and the denominator overflow a float.
        let rounded = if denominator == [1] {
            rounded_integer(negative, &numerator)
        } else {
            let text = String::from_utf8_lossy(node.location().as_slice()).replace('_', "");
            let text = text.trim_start_matches('-').trim_end_matches('r');
            let value = text.parse::<f64>().expect("decimal rational literal");
            if negative { -value } else { value }
        };
        Self {
            exact: Some((negative, numerator, denominator)),
            rounded,
        }
    }
}

impl PartialEq for ComplexValue {
    fn eq(&self, other: &Self) -> bool {
        match (&self.exact, &other.exact) {
            (Some(a), Some(b)) => a == b,
            _ => self.rounded == other.rounded,
        }
    }
}

impl Eq for ComplexValue {}

impl Hash for ComplexValue {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Without the sign of a zero.
        (self.rounded + 0.0).to_bits().hash(state);
    }
}

fn rounded_integer(negative: bool, digits: &[u32]) -> f64 {
    let Some(last) = digits.last() else {
        return 0.0;
    };
    let bits = (digits.len() - 1) * 32 + (32 - last.leading_zeros()) as usize;
    let shift = bits.saturating_sub(53);
    let bit = |i: usize| digits[i / 32] & (1 << (i % 32)) != 0;
    let mut mantissa = (shift..bits)
        .rev()
        .fold(0_u64, |n, i| (n << 1) | u64::from(bit(i)));
    if shift > 0 && bit(shift - 1) && (mantissa % 2 == 1 || (0..shift - 1).any(bit)) {
        mantissa += 1;
    }
    let value = mantissa as f64 * 2_f64.powi(shift.min(i32::MAX as usize) as i32);
    if negative { -value } else { value }
}

/// A node kind, with kinds the parser gem does not tell apart merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    /// The node's variant: the value of its `Discriminant`, which (unlike
    /// the `Discriminant` itself) carries no invariant lifetime.
    Node(u64),
    /// `HashNode` and `KeywordHashNode`: both `hash` in RuboCop's AST.
    Hash,
    /// Binary values, never source text for transcoding/composition.
    Integer,
    Float,
    Rational,
    NumberedParameters,
    String,
    Symbol,
    Array,
    ArrayPattern,
    SourceLine,
    InterpolatedString,
    InterpolatedSymbol,
    ConstantRead,
    ConstantPath,
    // The kinds below are only of fingerprints with a [`Profile`].
    /// A command, with interpolation or not.
    XString,
    /// `lvar`: a read of a local variable, `it` included.
    Local,
    /// The block of `->` or of a bare `lambda`.
    Lambda,
    /// `if`, `unless` and `?:`, in the order of RuboCop's `if`: the condition,
    /// then the branch for true.
    Conditional,
    Case,
    CaseMatch,
    /// `begin`: parentheses, `#{}` and the statements of a body of several.
    Begin,
    /// `kwbegin`.
    KeywordBegin,
    Ensure,
    /// `rescue` and `resbody`, of the clause and of the modifier.
    Rescue,
    RescueBody,
}

/// A `Hasher` that keeps the bytes hashed instead of mixing them: hashing a
/// `Discriminant` writes its integer value, which this recovers exactly.
#[derive(Default)]
struct DiscriminantValue(u64);

impl Hasher for DiscriminantValue {
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(byte);
        }
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

fn kind(node: &Node<'_>) -> Kind {
    match node {
        Node::HashNode { .. } | Node::KeywordHashNode { .. } => Kind::Hash,
        Node::ImplicitNode { .. } => kind(&node.as_implicit_node().unwrap().value()),
        Node::IntegerNode { .. } => Kind::Integer,
        Node::FloatNode { .. } => Kind::Float,
        Node::RationalNode { .. } => Kind::Rational,
        Node::NumberedParametersNode { .. } => Kind::NumberedParameters,
        Node::StringNode { .. } => Kind::String,
        Node::SymbolNode { .. } => Kind::Symbol,
        Node::ArrayNode { .. } => Kind::Array,
        Node::ArrayPatternNode { .. } => Kind::ArrayPattern,
        Node::InterpolatedStringNode { .. } => Kind::InterpolatedString,
        Node::InterpolatedSymbolNode { .. } => Kind::InterpolatedSymbol,
        Node::SourceLineNode { .. } => Kind::SourceLine,
        Node::ConstantReadNode { .. } => Kind::ConstantRead,
        Node::ConstantPathNode { .. } => Kind::ConstantPath,
        _ => {
            let mut value = DiscriminantValue::default();
            discriminant(node).hash(&mut value);
            Kind::Node(value.finish())
        }
    }
}

/// Compute the structural fingerprint of `node`.
pub fn fingerprint<'pr>(node: &Node<'pr>) -> Fingerprint<'pr> {
    build(node, None, None)
}

fn build<'pr>(
    node: &Node<'pr>,
    regrouping: Option<&'pr [u8]>,
    profile: Option<Profile<'_>>,
) -> Fingerprint<'pr> {
    let mut builder = FingerprintBuilder {
        tokens: Vec::new(),
        frames: Vec::new(),
        regrouping,
        profile,
    };
    walk(&mut builder, node);
    Fingerprint(builder.tokens, PhantomData)
}

/// What a fingerprint compares as RuboCop compares the nodes of its AST: the
/// tree that the parser gem's builder makes, not the one of Prism.
#[derive(Clone, Copy)]
pub(crate) struct Profile<'a> {
    pub(crate) file: &'a SourceFile,
    equality: Equality,
    /// The spans of the bare calls to read as local variables, where the
    /// source buffer composes their names (UTF8-MAC).
    locals: Option<&'a std::collections::HashSet<(usize, usize)>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Equality {
    /// `==`.
    Value,
    /// `eql?`, as in a `Hash`, a `Set` or `uniq`: `1i` is not `1.0i`.
    Hash,
    /// The text of `AST#to_s`.
    Text,
}

impl<'a> Profile<'a> {
    /// `==` in `file`.
    pub(crate) fn value(file: &'a SourceFile) -> Self {
        Profile {
            file,
            equality: Equality::Value,
            locals: None,
        }
    }

    /// `text` as the source buffer has it.
    fn project(&self, text: Vec<u8>) -> Vec<u8> {
        match self.file.match_pattern_source(&text) {
            std::borrow::Cow::Owned(projected) => projected,
            std::borrow::Cow::Borrowed(_) => text,
        }
    }
}

pub(crate) fn fingerprint_with_profile<'pr>(
    node: &Node<'pr>,
    profile: Profile<'_>,
) -> Fingerprint<'pr> {
    build(node, None, Some(profile))
}

/// A fingerprint for RuboCop's `==` of two nodes.
pub(crate) fn fingerprint_for_detection<'pr>(
    node: &Node<'pr>,
    file: &SourceFile,
) -> Fingerprint<'pr> {
    fingerprint_with_profile(node, Profile::value(file))
}

/// Whether RuboCop's `==` holds for `a` and `b`.
pub(crate) fn same_ast(a: &Node<'_>, b: &Node<'_>, file: &SourceFile) -> bool {
    // Calls of two methods, the common case: nothing to walk.
    if let (Some(a), Some(b)) = (a.as_call_node(), b.as_call_node())
        && a.name().as_slice() != b.name().as_slice()
        && file.is_utf8()
    {
        return false;
    }
    // `a && b && c`: a longer chain costs a walk of the rest for each operator.
    if a.as_and_node().is_some() != b.as_and_node().is_some()
        || a.as_or_node().is_some() != b.as_or_node().is_some()
    {
        return false;
    }
    fingerprint_for_detection(a, file) == fingerprint_for_detection(b, file)
}

/// [`same_ast`] of two optional nodes, as `nil == nil` holds.
pub(crate) fn same_optional_ast(
    a: Option<&Node<'_>>,
    b: Option<&Node<'_>>,
    file: &SourceFile,
) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => same_ast(a, b, file),
        _ => false,
    }
}

/// [`fingerprint_for_detection`], with the bare calls at `locals` read as
/// local variables.
pub(crate) fn fingerprint_with_locals<'pr>(
    node: &Node<'pr>,
    file: &SourceFile,
    locals: Option<&std::collections::HashSet<(usize, usize)>>,
) -> Fingerprint<'pr> {
    let equality = Equality::Value;
    fingerprint_with_profile(
        node,
        Profile {
            file,
            equality,
            locals,
        },
    )
}

/// A fingerprint for nodes that RuboCop keeps in a `Hash` or a `Set`.
pub(crate) fn fingerprint_for_duplicate<'pr>(
    node: &Node<'pr>,
    file: &SourceFile,
) -> Fingerprint<'pr> {
    fingerprint_for_gemspec_key(node, file, None)
}

/// [`fingerprint_for_duplicate`], with the bare calls at `locals` read as
/// local variables.
pub(crate) fn fingerprint_for_gemspec_key<'pr>(
    node: &Node<'pr>,
    file: &SourceFile,
    locals: Option<&std::collections::HashSet<(usize, usize)>>,
) -> Fingerprint<'pr> {
    let equality = Equality::Hash;
    fingerprint_with_profile(
        node,
        Profile {
            file,
            equality,
            locals,
        },
    )
}

/// DuplicateRequire keys arguments by AST#to_s, not by equality.
pub(crate) fn fingerprint_for_require<'pr>(
    node: &Node<'pr>,
    file: &SourceFile,
    locals: Option<&std::collections::HashSet<(usize, usize)>>,
) -> Fingerprint<'pr> {
    let equality = Equality::Text;
    fingerprint_with_profile(
        node,
        Profile {
            file,
            equality,
            locals,
        },
    )
}

/// A fingerprint that is blind to grouping, for checking that removing
/// parentheses leaves a parse unchanged (RuboCop's `ReparsedEquivalence`
/// as `Style/RedundantParentheses` uses it):
///
/// - grouping parentheses with a body are transparent: `(x)` fingerprints
///   as `x`, and a parenthesized statement sequence inside another sequence
///   as its statements spliced in (`a; (b; c)` as `a; b; c`);
/// - chains of the same `&&`/`||` operator are flattened, so `a && (b && c)`
///   and `a && b && c` compare equal (the operators cannot be redefined);
/// - `__LINE__` compares by its line number, read from `source` (the bytes
///   `node` was parsed from), so it can match across two parses.
///
/// Unlike [`fingerprint`], meant for comparing whole trees of two parses.
pub fn fingerprint_ignoring_grouping<'pr>(node: &Node<'pr>, source: &'pr [u8]) -> Fingerprint<'pr> {
    build(node, Some(source), None)
}

/// [`fingerprint`] with every string concatenation folded to a canonical
/// form, as `Layout/RedundantLineBreak`'s `normalize_reparsed_ast`
/// (`fold_string_concatenation`): adjacent literal parts (`"a" "b"`) and
/// `+` sends whose receiver and arguments are all `str`/`dstr` are
/// flattened into one string whose adjacent plain parts are merged; a
/// single plain part becomes a plain string. Only for comparing two parses
/// whose `__LINE__`s were rewritten (`SourceLineNode` keys are positions).
pub(crate) fn fingerprint_folding_strings<'pr>(
    node: &Node<'pr>,
    _source: &'pr [u8],
) -> Fingerprint<'pr> {
    let Fingerprint(tokens, _) = fingerprint(node);
    let mut folded = Vec::with_capacity(tokens.len());
    let mut stack: Vec<(Token, Vec<FoldTree>)> = Vec::new();
    let mut roots = Vec::new();
    for token in tokens {
        match token {
            Token::Open(_) => stack.push((token, Vec::new())),
            Token::Close(_) => {
                let (open, children) = stack.pop().expect("balanced fingerprint");
                let tree = fold_tree(open, children, token);
                match stack.last_mut() {
                    Some((_, siblings)) => siblings.push(tree),
                    None => roots.push(tree),
                }
            }
            leaf => {
                let tree = FoldTree::Leaf(leaf);
                match stack.last_mut() {
                    Some((_, siblings)) => siblings.push(tree),
                    None => roots.push(tree),
                }
            }
        }
    }
    for tree in roots {
        tree.flatten(&mut folded);
    }
    Fingerprint(folded, PhantomData)
}

/// A fingerprint token tree for [`fingerprint_folding_strings`].
enum FoldTree {
    Leaf(Token),
    Branch(Token, Vec<FoldTree>, Token),
}

impl FoldTree {
    fn flatten(self, out: &mut Vec<Token>) {
        match self {
            FoldTree::Leaf(token) => out.push(token),
            FoldTree::Branch(open, children, close) => {
                out.push(open);
                for child in children {
                    child.flatten(out);
                }
                out.push(close);
            }
        }
    }

    fn is_str(&self) -> bool {
        matches!(self, FoldTree::Leaf(Token::Leaf(Kind::String, _)))
    }

    fn is_dstr(&self) -> bool {
        matches!(
            self,
            FoldTree::Branch(Token::Open(Kind::InterpolatedString), _, _)
        )
    }
}

/// Folds a closed branch whose children are already folded.
fn fold_tree(open: Token, mut children: Vec<FoldTree>, close: Token) -> FoldTree {
    let parts = if matches!(open, Token::Open(Kind::InterpolatedString)) {
        std::mem::take(&mut children)
    } else if matches!(&close, Token::Close(text) if text.as_slice() == b"\0+\0" || text.as_slice() == b"\0.+\0")
        && children.len() == 2
        && (children[0].is_str() || children[0].is_dstr())
        && matches!(&children[1], FoldTree::Branch(_, arguments, _)
            if !arguments.is_empty() && arguments.iter().all(|a| a.is_str() || a.is_dstr()))
    {
        // `string_concatenation_parts` of a `+` send: receiver and arguments.
        let Some(FoldTree::Branch(_, arguments, _)) = children.pop() else {
            unreachable!()
        };
        children.extend(arguments);
        std::mem::take(&mut children)
    } else {
        return FoldTree::Branch(open, children, close);
    };
    // `merge_string_parts`: flatten dstr parts, merge adjacent strs.
    let mut merged: Vec<FoldTree> = Vec::new();
    for part in parts {
        let flattened = match part {
            FoldTree::Branch(Token::Open(Kind::InterpolatedString), inner, _) => inner,
            other => vec![other],
        };
        for piece in flattened {
            match (merged.last_mut(), piece) {
                (
                    Some(FoldTree::Leaf(Token::Leaf(Kind::String, left))),
                    FoldTree::Leaf(Token::Leaf(Kind::String, right)),
                ) => left.extend_from_slice(&right),
                (_, piece) => merged.push(piece),
            }
        }
    }
    if merged.len() == 1 && merged[0].is_str() {
        return merged.pop().unwrap();
    }
    FoldTree::Branch(
        Token::Open(Kind::InterpolatedString),
        merged,
        Token::Close(Vec::new()),
    )
}

/// Whether two nodes are structurally equal (RuboCop's node `==`).
pub fn same_node(a: &Node<'_>, b: &Node<'_>) -> bool {
    kind(a) == kind(b) && fingerprint(a) == fingerprint(b)
}

/// Whether two optional nodes are structurally equal (`nil == nil` holds).
pub fn same_optional_node(a: Option<&Node<'_>>, b: Option<&Node<'_>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => same_node(a, b),
        _ => false,
    }
}

/// An open branch node while fingerprinting.
struct Frame<'pr> {
    /// The node's kind.
    kind: Kind,
    /// The node's source bytes.
    source: &'pr [u8],
    /// The node's start offset.
    start: usize,
    /// Byte ranges cut out of the node's own text: its direct children seen
    /// so far, and own tokens that are layout or have a canonical spelling.
    children: Vec<(usize, usize, Cut)>,
    /// Whether the node's own text is ignored (string-like delimiters).
    ignore_own_text: bool,
    /// Detection-only canonical selector or regexp options, when requested.
    canonical_own_text: Option<Vec<u8>>,
    /// Whether this is a regexp, whose text keeps its escapes.
    regexp: bool,
    /// Of a `BeginNode` with a [`Profile`]: the closing tokens of the nodes
    /// that it stands for inside the outermost, the innermost last, and
    /// whether that is a `rescue`.
    inner: Vec<Vec<u8>>,
    in_rescue: bool,
    /// Direct emitted child boundaries for an unless. The complete walk emits
    /// predicate/body/else in Prism order; at close we rotate just the two body
    /// token spans into parser's predicate/true/false order. No subtree rescan.
    inverted_children: Option<Vec<usize>>,
    /// The span of a child that is only syntax: the parentheses of a def's
    /// receiver, and those of the one target of `((a, b)) = c`.
    wrapper: Option<(usize, usize)>,
    /// Count the modifier's direct children to wrap its second child in a
    /// synthetic resbody during the same walk, without shifting token spans.
    rescue_modifier_children: Option<usize>,
}

/// How a range is cut out of a node's own text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Cut {
    /// A child node: leaves a separator so positions stay significant.
    Child,
    /// Layout, e.g. empty block parameters `||` or a block's `do`/`end`.
    Layout,
    /// An alternative spelling, replaced by the canonical one (`and` → `&&`).
    Replace(&'static [u8]),
}

/// An open branch node's place on the builder's stack.
enum Slot<'pr> {
    /// A node that emits tokens.
    Open(Frame<'pr>),
    /// A node that emits nothing and has no children (empty block
    /// parameters).
    Silent,
    /// A node whose subtree is emitted already.
    Emitted,
    /// An implicit keyword value; its child belongs to the nearest open
    /// ancestor and its source location also includes the label's colon.
    Implicit,
    /// A node whose children belong to the nearest open ancestor (grouping
    /// parentheses and their statements, flattened `&&`/`||`). `paren`
    /// marks grouping parentheses.
    Transparent { paren: bool },
}

struct FingerprintBuilder<'a, 'pr> {
    tokens: Vec<Token>,
    /// The open branch nodes, innermost last.
    frames: Vec<Slot<'pr>>,
    /// For [`fingerprint_ignoring_grouping`]: the parsed source.
    regrouping: Option<&'pr [u8]>,
    /// To follow RuboCop's AST rather than Prism's.
    profile: Option<Profile<'a>>,
}

impl<'pr> FingerprintBuilder<'_, 'pr> {
    /// Emit a node of one value in RuboCop's AST, whatever its spelling: a
    /// number, `- 1` included, a string, a symbol, a command or `%w[]`.
    fn literal(&mut self, node: &Node<'pr>) -> bool {
        let Some(profile) = self.profile else {
            return false;
        };
        if let Some(tokens) = numeric_literal(node, profile) {
            self.record_child(node);
            self.tokens.extend(tokens);
            return true;
        }
        if profile.equality == Equality::Text
            || matches!(self.frames.last(), Some(Slot::Open(frame)) if frame.regexp)
        {
            return false;
        }
        // The elements of `[]` are nodes of their own.
        if (node.as_array_node()).is_some_and(|a| {
            a.opening_loc()
                .is_none_or(|o| !o.as_slice().starts_with(b"%"))
        }) {
            return false;
        }
        let Some(literal) = literal_with_profile(node, profile) else {
            return false;
        };
        self.record_heredoc_body(node);
        self.record_child(node);
        self.emit(literal);
        true
    }

    fn emit(&mut self, literal: ScopeLiteral) {
        match literal {
            ScopeLiteral::Str(value) => self.tokens.push(Token::Leaf(Kind::String, value)),
            ScopeLiteral::Sym(value) => self.tokens.push(Token::Leaf(Kind::Symbol, value)),
            ScopeLiteral::Ruby(key) => self.tokens.extend(key.0),
            ScopeLiteral::Compound(kind, children) => {
                self.tokens.push(Token::Open(match kind {
                    "array" => Kind::Array,
                    "dstr" => Kind::InterpolatedString,
                    "dsym" => Kind::InterpolatedSymbol,
                    _ => Kind::XString,
                }));
                for child in children {
                    self.emit(child);
                }
                self.tokens.push(Token::Close(Vec::new()));
            }
        }
    }

    fn local_read(&mut self, node: &Node<'pr>) -> bool {
        let Some(profile) = self.profile else {
            return false;
        };
        let location = node.location();
        let name = if let Some(read) = node.as_local_variable_read_node() {
            read.name().as_slice()
        } else if node.as_it_local_variable_read_node().is_some() {
            &b"it"[..]
        } else if let Some(call) = node.as_call_node()
            && call.is_variable_call()
            && call.receiver().is_none()
            && call.arguments().is_none()
            && call.block().is_none()
            && (profile.locals).is_some_and(|locals| {
                locals.contains(&(location.start_offset(), location.end_offset()))
            })
        {
            call.name().as_slice()
        } else {
            return false;
        };
        self.record_child(node);
        let name = profile.file.match_pattern_source(name).into_owned();
        self.tokens.push(Token::Leaf(Kind::Local, name));
        true
    }

    /// Whether RuboCop's AST has no node for `node`, or its parent's.
    fn is_absent(&self, node: &Node<'pr>) -> bool {
        let parent = match self.frames.last() {
            Some(Slot::Open(frame)) => Some(frame),
            _ => None,
        };
        match node {
            // Several statements make a `begin`, which parentheses are too.
            Node::StatementsNode { .. } => {
                node.as_statements_node().unwrap().body().len() == 1
                    || parent.is_some_and(|frame| {
                        frame.kind == Kind::Begin
                            || (frame.kind == Kind::KeywordBegin && frame.inner.is_empty())
                    })
            }
            Node::ParenthesesNode { .. } | Node::MultiTargetNode { .. } => {
                parent.is_some_and(|frame| frame.wrapper == Some(span(node)))
            }
            Node::BlockNode { .. } => parent.is_some_and(|frame| frame.kind == Kind::Lambda),
            Node::ElseNode { .. } => parent.is_some_and(|frame| {
                matches!(frame.kind, Kind::Conditional | Kind::Case) || frame.in_rescue
            }),
            Node::EnsureNode { .. } => parent.is_some(),
            _ => false,
        }
    }

    fn record_child(&mut self, node: &Node<'pr>) {
        let start = self.tokens.len();
        let mut open_rescue_body = false;
        if self.profile.is_some()
            && let Some(parent) = self.nearest_open_frame()
        {
            if let Some(children) = &mut parent.inverted_children {
                children.push(start);
            }
            if let Some(children) = &mut parent.rescue_modifier_children {
                open_rescue_body = *children == 1;
                *children += 1;
            }
        }
        if open_rescue_body {
            self.tokens.push(Token::Open(Kind::RescueBody));
        }
        self.record_range(&node.location(), Cut::Child);
    }

    fn record_range(&mut self, location: &Location<'pr>, cut: Cut) {
        if let Some(parent) = self.nearest_open_frame() {
            parent
                .children
                .push((location.start_offset(), location.end_offset(), cut));
        }
    }

    /// Cut a heredoc's body and terminator out of every open node's own
    /// text. Prism's heredoc location covers only the opener, so an
    /// ancestor that ends after the body (`x = (<<~A … A\n)`) would
    /// otherwise own the body's bytes; the body is already fingerprinted by
    /// the heredoc's value or parts.
    fn record_heredoc_body(&mut self, node: &Node<'pr>) {
        let body = match node {
            Node::StringNode { .. } => {
                let string = node.as_string_node().unwrap();
                string
                    .opening_loc()
                    .filter(|opening| opening.as_slice().starts_with(b"<<"))
                    .zip(string.closing_loc())
                    .map(|(_, closing)| (string.content_loc().start_offset(), closing))
            }
            Node::XStringNode { .. } => {
                let string = node.as_x_string_node().unwrap();
                string
                    .opening_loc()
                    .as_slice()
                    .starts_with(b"<<")
                    .then(|| (string.content_loc().start_offset(), string.closing_loc()))
            }
            Node::InterpolatedStringNode { .. } => {
                let string = node.as_interpolated_string_node().unwrap();
                match (string.opening_loc(), string.closing_loc()) {
                    (Some(opening), Some(closing)) if opening.as_slice().starts_with(b"<<") => {
                        let start = string
                            .parts()
                            .iter()
                            .next()
                            .map_or(closing.start_offset(), |part| {
                                part.location().start_offset()
                            });
                        Some((start, closing))
                    }
                    _ => None,
                }
            }
            Node::InterpolatedXStringNode { .. } => {
                let string = node.as_interpolated_x_string_node().unwrap();
                let closing = string.closing_loc();
                string.opening_loc().as_slice().starts_with(b"<<").then(|| {
                    let start = string
                        .parts()
                        .iter()
                        .next()
                        .map_or(closing.start_offset(), |part| {
                            part.location().start_offset()
                        });
                    (start, closing)
                })
            }
            _ => None,
        };
        let Some((start, closing)) = body else {
            return;
        };
        let end = closing.end_offset();
        for slot in &mut self.frames {
            if let Slot::Open(frame) = slot {
                frame.children.push((start, end, Cut::Layout));
            }
        }
    }

    /// The innermost node that emits tokens.
    fn nearest_open_frame(&mut self) -> Option<&mut Frame<'pr>> {
        self.frames.iter_mut().rev().find_map(|slot| match slot {
            Slot::Open(frame) => Some(frame),
            Slot::Silent | Slot::Emitted | Slot::Implicit | Slot::Transparent { .. } => None,
        })
    }

    /// Whether `node` is transparent in [`fingerprint_ignoring_grouping`].
    fn is_transparent(&mut self, node: &Node<'pr>) -> bool {
        match node {
            Node::ParenthesesNode { .. } => node.as_parentheses_node().unwrap().body().is_some(),
            Node::StatementsNode { .. } => {
                matches!(self.frames.last(), Some(Slot::Transparent { paren: true }))
            }
            Node::AndNode { .. } | Node::OrNode { .. } => {
                let own = kind(node);
                self.nearest_open_frame()
                    .is_some_and(|frame| frame.kind == own)
            }
            _ => false,
        }
    }

    /// The own text of a node of RuboCop's AST: what tells it from others
    /// with the same children, without its spelling.
    fn canonical_own_text(&self, node: &Node<'pr>) -> Option<Vec<u8>> {
        let profile = self.profile?;
        let name = |name: ruby_prism::ConstantId<'_>, mark: u8| {
            let mut own = vec![mark];
            own.extend_from_slice(&profile.file.match_pattern_source(name.as_slice()));
            own
        };
        Some(match node {
            // A missing branch and an empty `else` are both nil.
            Node::IfNode { .. } => {
                let n = node.as_if_node().unwrap();
                let has_else = n.subsequent().is_some_and(|next| {
                    next.as_else_node().is_none_or(|e| e.statements().is_some())
                });
                vec![u8::from(n.statements().is_some()), u8::from(has_else)]
            }
            Node::UnlessNode { .. } => {
                let n = node.as_unless_node().unwrap();
                vec![
                    u8::from(n.else_clause().is_some_and(|e| e.statements().is_some())),
                    u8::from(n.statements().is_some()),
                ]
            }
            Node::CaseNode { .. } => {
                let n = node.as_case_node().unwrap();
                let mut shape = vec![
                    u8::from(n.predicate().is_some()),
                    u8::from(n.else_clause().is_some_and(|e| e.statements().is_some())),
                ];
                shape.extend_from_slice(&n.conditions().len().to_le_bytes());
                shape
            }
            // Unlike `case`/`when`, it keeps an empty `else`.
            Node::CaseMatchNode { .. } => {
                let n = node.as_case_match_node().unwrap();
                let mut shape = vec![
                    u8::from(n.predicate().is_some()),
                    u8::from(n.else_clause().is_some()),
                ];
                shape.extend_from_slice(&n.conditions().len().to_le_bytes());
                shape
            }
            Node::WhenNode { .. } => {
                let n = node.as_when_node().unwrap();
                let mut shape = vec![u8::from(n.statements().is_some())];
                shape.extend_from_slice(&n.conditions().len().to_le_bytes());
                shape
            }
            Node::InNode { .. } => {
                vec![u8::from(node.as_in_node().unwrap().statements().is_some())]
            }
            Node::RescueModifierNode { .. } => vec![1, 0],
            Node::RescueNode { .. } => {
                let n = node.as_rescue_node().unwrap();
                rescue_body_shape(
                    n.exceptions().len(),
                    n.reference().is_some(),
                    n.statements().is_some(),
                    n.subsequent().is_some(),
                )
            }
            // `begin … end while x` is a `while_post`.
            Node::WhileNode { .. } => {
                vec![u8::from(node.as_while_node().unwrap().is_begin_modifier())]
            }
            Node::UntilNode { .. } => {
                vec![u8::from(node.as_until_node().unwrap().is_begin_modifier())]
            }
            Node::DefNode { .. } => {
                let n = node.as_def_node().unwrap();
                let mut shape = vec![
                    u8::from(n.receiver().is_some()),
                    u8::from(n.parameters().is_some()),
                ];
                shape.extend(name(n.name(), u8::from(n.body().is_some())));
                shape
            }
            Node::ForNode { .. }
            | Node::StatementsNode { .. }
            | Node::ParenthesesNode { .. }
            | Node::EmbeddedStatementsNode { .. }
            | Node::ElseNode { .. }
            | Node::LambdaNode { .. }
            | Node::BlockParametersNode { .. }
            | Node::SuperNode { .. }
            | Node::YieldNode { .. }
            | Node::IndexTargetNode { .. }
            | Node::IndexOrWriteNode { .. }
            | Node::IndexAndWriteNode { .. }
            | Node::ArgumentsNode { .. } => Vec::new(),
            Node::IndexOperatorWriteNode { .. } => {
                let n = node.as_index_operator_write_node().unwrap();
                n.binary_operator().as_slice().to_vec()
            }
            Node::ClassNode { .. } => {
                let n = node.as_class_node().unwrap();
                vec![
                    u8::from(n.superclass().is_some()),
                    u8::from(n.body().is_some()),
                ]
            }
            Node::ModuleNode { .. } | Node::SingletonClassNode { .. } => Vec::new(),
            Node::CallNode { .. } if is_bare_lambda_block(node) => Vec::new(),
            Node::CallNode { .. } => {
                let n = node.as_call_node().unwrap();
                // A `match_with_lvasgn` is no `send`.
                let mark =
                    u8::from(n.is_safe_navigation()) + 2 * u8::from(is_match_with_lvasgn(&n));
                name(n.name(), mark)
            }
            Node::CallTargetNode { .. } => {
                let n = node.as_call_target_node().unwrap();
                name(n.name(), u8::from(n.is_safe_navigation()))
            }
            Node::CallOrWriteNode { .. } => {
                let n = node.as_call_or_write_node().unwrap();
                name(n.read_name(), u8::from(n.is_safe_navigation()))
            }
            Node::CallAndWriteNode { .. } => {
                let n = node.as_call_and_write_node().unwrap();
                name(n.read_name(), u8::from(n.is_safe_navigation()))
            }
            Node::CallOperatorWriteNode { .. } => {
                let n = node.as_call_operator_write_node().unwrap();
                let mut own = name(n.read_name(), u8::from(n.is_safe_navigation()));
                own.push(0);
                own.extend_from_slice(n.binary_operator().as_slice());
                own
            }
            Node::HashPatternNode { .. } => {
                let n = node.as_hash_pattern_node().unwrap();
                vec![u8::from(n.constant().is_some())]
            }
            Node::ArrayPatternNode { .. } => {
                let n = node.as_array_pattern_node().unwrap();
                vec![u8::from(n.constant().is_some())]
            }
            Node::FindPatternNode { .. } => {
                let n = node.as_find_pattern_node().unwrap();
                vec![u8::from(n.constant().is_some())]
            }
            Node::InterpolatedRegularExpressionNode { .. } => {
                let n = node.as_interpolated_regular_expression_node().unwrap();
                regexp_options(n.closing_loc().as_slice())
            }
            Node::InterpolatedMatchLastLineNode { .. } => {
                let n = node.as_interpolated_match_last_line_node().unwrap();
                regexp_options(n.closing_loc().as_slice())
            }
            _ => return None,
        })
    }

    /// Cut the open node's own tokens whose spelling RuboCop's AST does not
    /// keep: `and`/`&&`, `not`/`!`, `::`/`.` calls, `=>` in pairs, and
    /// `do`/`end` vs braces.
    fn record_own_spellings(&mut self, node: &Node<'pr>) {
        match node {
            Node::AndNode { .. } => {
                let operator = node.as_and_node().unwrap().operator_loc();
                self.record_range(&operator, Cut::Layout);
            }
            Node::OrNode { .. } => {
                let operator = node.as_or_node().unwrap().operator_loc();
                self.record_range(&operator, Cut::Layout);
            }
            Node::CallNode { .. } => {
                let call = node.as_call_node().unwrap();
                if let Some(operator) = call.call_operator_loc()
                    && operator.as_slice() == b"::"
                {
                    self.record_range(&operator, Cut::Replace(b"."));
                }
                if let Some(message) = call.message_loc()
                    && message.as_slice() == b"not"
                {
                    self.record_range(&message, Cut::Replace(b"!"));
                }
            }
            Node::AssocNode { .. } => {
                if let Some(operator) = node.as_assoc_node().unwrap().operator_loc() {
                    self.record_range(&operator, Cut::Layout);
                }
            }
            Node::BlockNode { .. } => {
                let block = node.as_block_node().unwrap();
                self.record_range(&block.opening_loc(), Cut::Layout);
                self.record_range(&block.closing_loc(), Cut::Layout);
            }
            Node::LambdaNode { .. } => {
                let lambda = node.as_lambda_node().unwrap();
                self.record_range(&lambda.opening_loc(), Cut::Layout);
                self.record_range(&lambda.closing_loc(), Cut::Layout);
            }
            _ => {}
        }
    }
}

fn rescue_body_shape(exceptions: usize, reference: bool, body: bool, subsequent: bool) -> Vec<u8> {
    let mut shape = vec![u8::from(reference), u8::from(body), u8::from(subsequent)];
    shape.extend_from_slice(&exceptions.to_le_bytes());
    shape
}

impl<'pr> FingerprintBuilder<'_, 'pr> {
    /// Emit a literal without interpolation as `AST#to_s` shows it.
    fn text_literal(&mut self, node: &Node<'pr>, file: &SourceFile) -> bool {
        if let Some(string) = node.as_x_string_node() {
            // Parser always wraps command text in xstr, including zero/one
            // parts. Static Prism commands still retain physical line parts.
            self.tokens.push(Token::Open(Kind::XString));
            let raw = string.content_loc();
            let raw = raw.as_slice();
            // A single-line nonempty token (e.g. an empty Unicode escape)
            // still supplies str(""); truly empty/multiline-empty content
            // supplies no children. Keep the xstr wrapper in either case.
            if !raw.is_empty() && (!raw.contains(&b'\n') || !string.unescaped().is_empty()) {
                for value in require_literal::parts(raw, string.unescaped(), false, file) {
                    self.tokens.push(Token::Leaf(Kind::String, value));
                }
            }
            self.tokens.push(Token::Close(Vec::new()));
            return true;
        }
        if let Some(string) = node.as_string_node() {
            let opening = string.opening_loc();
            let single = opening.as_ref().is_some_and(|o| {
                o.as_slice().starts_with(b"'")
                    || o.as_slice().starts_with(b"%q")
                    || o.as_slice().starts_with(b"<<'")
            });
            let mut parts = require_literal::parts(
                string.content_loc().as_slice(),
                string.unescaped(),
                single,
                file,
            );
            // Empty quoted strings are str(""); empty percent/heredoc
            // literals are zero-child dstrs. For multiline content the pinned
            // translator emits tokens by iterating decoded lines: an empty
            // value has no lines, even if Unicode escapes surround a removed
            // continuation. Do not synthesize an empty str token in that case.
            if string.unescaped().is_empty()
                && opening.as_ref().is_some_and(|o| {
                    !matches!(o.as_slice(), b"'" | b"\"")
                        || string.content_loc().as_slice().contains(&b'\n')
                })
            {
                parts.clear();
            }
            let dynamic = parts.len() != 1 && opening.is_some();
            if dynamic {
                self.tokens.push(Token::Open(Kind::InterpolatedString));
            }
            for value in parts {
                self.tokens.push(Token::Leaf(Kind::String, value));
            }
            if dynamic {
                self.tokens.push(Token::Close(Vec::new()));
            }
            return true;
        }
        if let Some(symbol) = node.as_symbol_node() {
            let opening = symbol.opening_loc();
            let single = opening.as_ref().is_some_and(|o| {
                matches!(o.as_slice(), b":'" | b"'") || o.as_slice().starts_with(b"%s")
            });
            let raw = symbol.value_loc();
            let raw = raw.as_ref().map_or(symbol.unescaped(), |r| r.as_slice());
            let mut parts = require_literal::parts(raw, symbol.unescaped(), single, file);
            // Assoc labels bypass visit_symbol_node in the pinned translator:
            // pair_keyword/pair_quoted keep one static symbol even for empty
            // or multiline text. Project source glyphs as usual, but do not
            // impose ordinary symbol literal part boundaries or dsym shape.
            if symbol
                .closing_loc()
                .is_some_and(|c| c.as_slice().ends_with(b":"))
            {
                self.tokens.push(Token::Leaf(kind(node), parts.concat()));
                return true;
            }
            // The pinned translator composes a quoted/percent symbol from
            // zero children when its source payload is empty, or when its
            // multiline decoded value has no lines. A nonempty single-line
            // empty Unicode escape instead supplies one str("") child and
            // composes to sym(""). Runtime symbol equality is not AST#to_s.
            if symbol.closing_loc().is_some()
                && (raw.is_empty() || (raw.contains(&b'\n') && symbol.unescaped().is_empty()))
            {
                parts.clear();
            }
            let dynamic = parts.len() != 1;
            if dynamic {
                self.tokens.push(Token::Open(Kind::InterpolatedSymbol));
            }
            for value in parts {
                self.tokens.push(Token::Leaf(
                    if dynamic { Kind::String } else { kind(node) },
                    value,
                ));
            }
            if dynamic {
                self.tokens.push(Token::Close(Vec::new()));
            }
            return true;
        }
        if node.as_source_file_node().is_some() {
            // The parser's value is the supplied input name, not its rebased
            // display path or a canonicalized disk/symlink target.
            let path = file.source_path();
            self.tokens.push(Token::Leaf(
                Kind::String,
                path.as_os_str().as_encoded_bytes().to_vec(),
            ));
            return true;
        }
        false
    }
}

/// The nodes of RuboCop's AST for a `BeginNode`, outermost first, each with
/// its own text: a `kwbegin`, an `ensure` and a `rescue`.
fn begin_nodes(node: &ruby_prism::BeginNode<'_>) -> Vec<(Kind, Vec<u8>)> {
    let mut nodes = Vec::new();
    let body = node.statements().is_some();
    if node.begin_keyword_loc().is_some() {
        nodes.push((Kind::KeywordBegin, Vec::new()));
    }
    if let Some(ensure) = node.ensure_clause() {
        let shape = vec![
            u8::from(body || node.rescue_clause().is_some()),
            u8::from(ensure.statements().is_some()),
        ];
        nodes.push((Kind::Ensure, shape));
    }
    if node.rescue_clause().is_some() {
        let has_else = (node.else_clause()).is_some_and(|e| e.statements().is_some());
        nodes.push((Kind::Rescue, vec![u8::from(body), u8::from(has_else)]));
    }
    nodes
}

impl<'pr> NodeVisitor<'pr> for FingerprintBuilder<'_, 'pr> {
    fn enter(&mut self, node: Node<'pr>) {
        if matches!(self.frames.last(), Some(Slot::Emitted)) {
            self.record_heredoc_body(&node);
            self.frames.push(Slot::Emitted);
            return;
        }
        if self.literal(&node) || self.local_read(&node) {
            self.frames.push(Slot::Emitted);
            return;
        }
        let location = node.location();
        // Empty block parameters (`-> () {}`, `{ || }`) are layout, as in
        // RuboCop's AST: keep the `||` out of the block's own text, emit
        // nothing.
        if is_empty_block_parameters(&node) {
            self.record_range(&location, Cut::Layout);
            self.frames.push(Slot::Silent);
            return;
        }
        self.record_heredoc_body(&node);
        // Prism wraps shorthand keyword values in an ImplicitNode; RuboCop
        // sees only the underlying local/constant read or method call. Let
        // that child supply both its tokens and its range in the pair.
        if let Some(implicit) = node.as_implicit_node()
            // `in {a:}` is a `match_var` without the pair of `in {a: a}`.
            && (self.profile.is_none()
                || implicit.value().as_local_variable_target_node().is_none())
        {
            self.frames.push(Slot::Implicit);
            return;
        }
        if self.profile.is_some() && self.is_absent(&node) {
            // The `ensure` clause is outside the `rescue` of the same node.
            if node.as_ensure_node().is_some()
                && let Some(Slot::Open(frame)) = self.frames.last_mut()
                && std::mem::take(&mut frame.in_rescue)
            {
                let own = frame.inner.pop().expect("a rescue in an ensure");
                self.tokens.push(Token::Close(own));
            }
            self.frames.push(Slot::Transparent { paren: false });
            return;
        }
        if self.regrouping.is_some() && self.is_transparent(&node) {
            let paren = node.as_parentheses_node().is_some();
            if !paren {
                // A flattened operator: its spelling is layout.
                self.record_own_spellings(&node);
            }
            self.frames.push(Slot::Transparent { paren });
            return;
        }
        self.record_child(&node);
        let profile = self.profile.is_some();
        let mut node_kind = match node {
            _ if !profile => kind(&node),
            Node::StatementsNode { .. }
            | Node::ParenthesesNode { .. }
            | Node::EmbeddedStatementsNode { .. } => Kind::Begin,
            Node::InterpolatedXStringNode { .. } => Kind::XString,
            Node::LambdaNode { .. } => Kind::Lambda,
            Node::CallNode { .. } if is_bare_lambda_block(&node) => Kind::Lambda,
            Node::IfNode { .. } | Node::UnlessNode { .. } => Kind::Conditional,
            Node::CaseNode { .. } => Kind::Case,
            Node::CaseMatchNode { .. } => Kind::CaseMatch,
            Node::RescueModifierNode { .. } => Kind::Rescue,
            Node::RescueNode { .. } => Kind::RescueBody,
            _ => kind(&node),
        };
        let mut canonical_own_text = self.canonical_own_text(&node);
        let (mut inner, mut in_rescue) = (Vec::new(), false);
        let mut nodes = match node.as_begin_node() {
            Some(begin) if profile => begin_nodes(&begin),
            _ => Vec::new(),
        }
        .into_iter();
        if let Some((kind, own)) = nodes.next() {
            node_kind = kind;
            canonical_own_text = Some(own);
            in_rescue = kind == Kind::Rescue;
        }
        self.tokens.push(Token::Open(node_kind));
        for (kind, own) in nodes {
            self.tokens.push(Token::Open(kind));
            inner.push(own);
            in_rescue = kind == Kind::Rescue;
        }
        let source = location.as_slice();
        let source = if matches!(self.frames.last(), Some(Slot::Implicit)) {
            source.strip_suffix(b":").unwrap_or(source)
        } else {
            source
        };
        self.frames.push(Slot::Open(Frame {
            kind: node_kind,
            source,
            start: location.start_offset(),
            children: Vec::new(),
            canonical_own_text,
            regexp: matches!(
                node,
                Node::InterpolatedRegularExpressionNode { .. }
                    | Node::InterpolatedMatchLastLineNode { .. }
            ),
            inner,
            in_rescue,
            inverted_children: (profile && node.as_unless_node().is_some()).then(Vec::new),
            wrapper: if profile { wrapper(&node) } else { None },
            rescue_modifier_children: (profile && node.as_rescue_modifier_node().is_some())
                .then_some(0),
            // Delimiters and separators only: `"…"` vs `%Q(…)`, `#{…}`,
            // `#@var`, `[a, b]` vs `%w[a b]`, `{ a: 1 }` vs `a: 1`.
            ignore_own_text: matches!(
                node,
                Node::InterpolatedStringNode { .. }
                    | Node::InterpolatedSymbolNode { .. }
                    | Node::InterpolatedXStringNode { .. }
                    | Node::EmbeddedStatementsNode { .. }
                    | Node::EmbeddedVariableNode { .. }
                    | Node::ArrayNode { .. }
                    | Node::HashNode { .. }
                    | Node::KeywordHashNode { .. }
            ),
        }));
        self.record_own_spellings(&node);
    }

    fn leave(&mut self) {
        let Some(Slot::Open(mut frame)) = self.frames.pop() else {
            return;
        };
        if let Some(children) = &frame.inverted_children
            && let [_, body, else_body] = children.as_slice()
        {
            self.tokens[*body..].rotate_left(else_body - body);
        }
        if let Some(children) = frame.rescue_modifier_children {
            debug_assert_eq!(children, 2);
            self.tokens
                .push(Token::Close(rescue_body_shape(0, false, true, false)));
        }
        let inner = std::mem::take(&mut frame.inner);
        self.tokens
            .extend(inner.into_iter().rev().map(Token::Close));
        let own = if let Some(text) = frame.canonical_own_text {
            text
        } else if frame.ignore_own_text {
            Vec::new()
        } else {
            let own = own_text(&frame);
            match self.profile {
                Some(profile) => profile.project(own),
                None => own,
            }
        };
        self.tokens.push(Token::Close(own));
    }

    fn leaf(&mut self, node: Node<'pr>) {
        if matches!(self.frames.last(), Some(Slot::Emitted)) {
            self.record_heredoc_body(&node);
            return;
        }
        // `|a,|` is `|a|`, and `a, = b` has one target. Only a pattern tells
        // `in a,` from `in [a]`.
        if self.profile.is_some()
            && node.as_implicit_rest_node().is_some()
            && !matches!(self.frames.last(), Some(Slot::Open(frame)) if frame.kind == Kind::ArrayPattern)
        {
            self.record_range(&node.location(), Cut::Layout);
            return;
        }
        if self.literal(&node) || self.local_read(&node) {
            return;
        }
        self.record_heredoc_body(&node);
        self.record_child(&node);
        if let Some(profile) = self.profile {
            if let Some(string) = node.as_string_node()
                && matches!(self.frames.last(), Some(Slot::Open(frame)) if frame.regexp)
            {
                let value = require_literal::regexp_source(string.unescaped(), profile.file);
                self.tokens.push(Token::Leaf(Kind::String, value));
                return;
            }
            if profile.equality == Equality::Text && self.text_literal(&node, profile.file) {
                return;
            }
            if node.as_source_encoding_node().is_some() {
                // Exactly the ordinary fingerprint of the unqualified constant
                // path Encoding::UTF_8. Qualified ::Encoding stays distinct.
                self.tokens.extend([
                    Token::Open(Kind::ConstantPath),
                    Token::Leaf(Kind::ConstantRead, b"Encoding".to_vec()),
                    Token::Close(b"\0::UTF_8".to_vec()),
                ]);
                return;
            }
        }
        let value = match (self.profile, self.regrouping, &node) {
            (_, Some(source), Node::SourceLineNode { .. }) => {
                let offset = node.location().start_offset();
                let line = memchr::memchr_iter(b'\n', &source[..offset]).count() + 1;
                line.to_le_bytes().to_vec()
            }
            (Some(profile), _, Node::RegularExpressionNode { .. }) => {
                let regexp = node.as_regular_expression_node().unwrap();
                regexp_value(regexp.unescaped(), &regexp.closing_loc(), profile.file)
            }
            (Some(profile), _, Node::MatchLastLineNode { .. }) => {
                let regexp = node.as_match_last_line_node().unwrap();
                regexp_value(regexp.unescaped(), &regexp.closing_loc(), profile.file)
            }
            // The arity is no text.
            (_, _, Node::NumberedParametersNode { .. }) | (None, ..) => leaf_value(&node),
            (Some(profile), ..) => profile.project(leaf_value(&node)),
        };
        let value = if matches!(self.frames.last(), Some(Slot::Implicit)) {
            value.strip_suffix(b":").unwrap_or(&value).to_vec()
        } else {
            value
        };
        self.tokens.push(Token::Leaf(kind(&node), value));
    }
}

fn regexp_value(text: &[u8], closing: &Location<'_>, file: &SourceFile) -> Vec<u8> {
    let mut value = require_literal::regexp_source(text, file);
    value.push(0);
    value.extend(regexp_options(closing.as_slice()));
    value
}

/// The tokens of a number. The builder reads `- 1` as `-1`, and `__LINE__` as
/// its number.
fn numeric_literal(node: &Node<'_>, profile: Profile<'_>) -> Option<Vec<Token>> {
    if node.as_source_line_node().is_some() {
        let line = profile.file.line_of(node.location().start_offset());
        let mut value = vec![0];
        value.extend(line.to_le_bytes());
        return Some(vec![Token::Leaf(Kind::Integer, value)]);
    }
    let negated = negated_numeric_literal(node);
    let number = negated.as_ref().unwrap_or(node);
    let negated = negated.is_some();
    let Some(imaginary) = number.as_imaginary_node() else {
        let (kind, value) = numeric_value(number, negated, profile.equality)?;
        return Some(vec![Token::Leaf(kind, value)]);
    };
    let number = imaginary.numeric();
    if profile.equality == Equality::Value {
        return Some(vec![Token::Complex(ComplexValue::new(&number, negated))]);
    }
    let (kind, value) = numeric_value(&number, negated, profile.equality)?;
    Some(vec![
        Token::Open(self::kind(&imaginary.as_node())),
        Token::Leaf(kind, value),
        Token::Close(Vec::new()),
    ])
}

fn numeric_value(node: &Node<'_>, negated: bool, equality: Equality) -> Option<(Kind, Vec<u8>)> {
    let integer = |n: ruby_prism::Integer<'_>| {
        let mut value = integer_value(n);
        if value[1..].iter().all(|&byte| byte == 0) {
            return vec![0];
        }
        value[0] ^= u8::from(negated);
        value
    };
    Some(match node {
        Node::IntegerNode { .. } => (
            Kind::Integer,
            integer(node.as_integer_node().unwrap().value()),
        ),
        Node::FloatNode { .. } => {
            let value = node.as_float_node().unwrap().value();
            let value = if negated { -value } else { value };
            let value = match value {
                0.0 if equality != Equality::Text => vec![0],
                _ => value.to_bits().to_le_bytes().to_vec(),
            };
            (Kind::Float, value)
        }
        // Prism has reduced the ratio.
        Node::RationalNode { .. } => {
            let rational = node.as_rational_node().unwrap();
            let numerator = integer(rational.numerator());
            let mut ratio = numerator.len().to_le_bytes().to_vec();
            ratio.extend(numerator);
            ratio.extend(integer_value(rational.denominator()));
            (Kind::Rational, ratio)
        }
        _ => return None,
    })
}

/// Prism represents an arrow directly, but parser represents both forms as
/// a block on a receiverless, argumentless `lambda` send. Other calls differ.
fn is_bare_lambda_block(node: &Node<'_>) -> bool {
    node.as_call_node().is_some_and(|call| {
        call.name().as_slice() == b"lambda"
            && call.receiver().is_none()
            && call.arguments().is_none()
            && call
                .block()
                .is_some_and(|block| block.as_block_node().is_some())
    })
}

fn span(node: &Node<'_>) -> (usize, usize) {
    let location = node.location();
    (location.start_offset(), location.end_offset())
}

/// See [`Frame::wrapper`].
fn wrapper(node: &Node<'_>) -> Option<(usize, usize)> {
    if let Some(def) = node.as_def_node() {
        return Some(span(&def.receiver()?));
    }
    let write = node.as_multi_write_node()?;
    (write.lefts().len() == 1 && write.rest().is_none() && write.rights().is_empty())
        .then(|| write.lefts().iter().next())
        .flatten()
        .map(|target| span(&target))
}

/// `||` or `()` block parameters: no parameters and no block-locals.
fn is_empty_block_parameters(node: &Node<'_>) -> bool {
    node.as_block_parameters_node().is_some_and(|parameters| {
        parameters.parameters().is_none() && parameters.locals().iter().next().is_none()
    })
}

/// The node's source minus its children's, normalized; gaps are separated by
/// a NUL so their positions stay significant.
fn own_text(frame: &Frame<'_>) -> Vec<u8> {
    let end = frame.start + frame.source.len();
    let mut children = frame.children.clone();
    children.sort_unstable();
    let mut text = Vec::new();
    let mut cursor = frame.start;
    for (child_start, child_end, cut) in children {
        let gap_end = child_start.clamp(cursor, end);
        push_normalized(
            &mut text,
            &frame.source[cursor - frame.start..gap_end - frame.start],
        );
        match cut {
            Cut::Child => text.push(0),
            Cut::Layout => {}
            Cut::Replace(spelling) => text.extend_from_slice(spelling),
        }
        cursor = child_end.clamp(cursor, end);
    }
    push_normalized(&mut text, &frame.source[cursor - frame.start..]);
    text
}

/// Append `gap` without layout-only bytes: whitespace, grouping parentheses,
/// statement separators, line continuations and comments. (Literal text never
/// reaches a gap: it lives in leaf nodes, and the `#` of interpolation belongs
/// to nodes whose own text is ignored.)
fn push_normalized(out: &mut Vec<u8>, gap: &[u8]) {
    let mut bytes = gap.iter().peekable();
    while let Some(&byte) = bytes.next() {
        match byte {
            b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b'\x0b' | b'(' | b')' | b';' => {}
            b'\\' if matches!(bytes.peek(), Some(b'\n' | b'\r')) => {}
            b'#' => while bytes.next_if(|&&next| next != b'\n').is_some() {},
            _ => out.push(byte),
        }
    }
}

/// The value of a leaf node: decoded for literals whose spelling varies
/// (`'a'` and `"a"`, `:a` and `a:`), the source text otherwise.
fn leaf_value(node: &Node<'_>) -> Vec<u8> {
    match node {
        Node::StringNode { .. } => node.as_string_node().unwrap().unescaped().to_vec(),
        Node::SymbolNode { .. } => node.as_symbol_node().unwrap().unescaped().to_vec(),
        Node::XStringNode { .. } => node.as_x_string_node().unwrap().unescaped().to_vec(),
        Node::IntegerNode { .. } => integer_value(node.as_integer_node().unwrap().value()),
        Node::FloatNode { .. } => node
            .as_float_node()
            .unwrap()
            .value()
            .to_bits()
            .to_le_bytes()
            .to_vec(),
        Node::RegularExpressionNode { .. } => {
            let regexp = node.as_regular_expression_node().unwrap();
            let mut out = regexp.unescaped().to_vec();
            out.push(0);
            // The closing delimiter followed by the options, e.g. `/ix`.
            out.extend_from_slice(regexp.closing_loc().as_slice().get(1..).unwrap_or(&[]));
            out
        }
        // Implicit block parameters (`_1`, `it`): only the arity matters.
        Node::NumberedParametersNode { .. } => {
            vec![node.as_numbered_parameters_node().unwrap().maximum()]
        }
        Node::ItParametersNode { .. } => Vec::new(),
        // `** a` and `**a`.
        Node::RestParameterNode { .. }
        | Node::KeywordRestParameterNode { .. }
        | Node::NoKeywordsParameterNode { .. }
        | Node::BlockParameterNode { .. } => {
            let mut text = Vec::new();
            push_normalized(&mut text, node.location().as_slice());
            text
        }
        // `__LINE__` differs per line; never treat two of them as equal.
        Node::SourceLineNode { .. } => node.location().start_offset().to_le_bytes().to_vec(),
        _ => node.location().as_slice().to_vec(),
    }
}

/// RuboCop stores regexp options in a sorted, deduplicated regopt node.
fn regexp_options(closing: &[u8]) -> Vec<u8> {
    let mut options = closing.get(1..).unwrap_or_default().to_vec();
    options.sort_unstable();
    options.dedup();
    options
}

fn integer_value(integer: ruby_prism::Integer<'_>) -> Vec<u8> {
    let (negative, digits) = integer.to_u32_digits();
    let mut out = vec![u8::from(negative)];
    for digit in digits {
        out.extend_from_slice(&digit.to_le_bytes());
    }
    out
}

/// Render arbitrary-precision little-endian base-2^32 limbs without truncation.
pub(crate) fn unsigned_integer_decimal(digits: &[u32]) -> String {
    let mut decimal = vec![0_u64];
    for digit in digits.iter().rev() {
        let mut carry = u64::from(*digit);
        for part in &mut decimal {
            let next = (*part << 32) + carry;
            *part = next % 1_000_000_000;
            carry = next / 1_000_000_000;
        }
        while carry != 0 {
            decimal.push(carry % 1_000_000_000);
            carry /= 1_000_000_000;
        }
    }
    let mut number = decimal.pop().unwrap().to_string();
    for part in decimal.iter().rev() {
        use std::fmt::Write;
        let _ = write!(number, "{part:09}");
    }
    number
}

/// The Prism-to-parser adapter folds one prefix minus applied directly to a
/// numeric literal, not an arbitrary chain of calls or explicit `number.-@`.
/// This is for detection only: the actual Ruby operation still dispatches.
pub(crate) fn negated_numeric_literal<'pr>(node: &Node<'pr>) -> Option<Node<'pr>> {
    let call = node.as_call_node()?;
    if call.name().as_slice() != b"-@"
        || call.call_operator_loc().is_some()
        || call.arguments().is_some()
        || call.block().is_some()
    {
        return None;
    }
    let receiver = call.receiver()?;
    matches!(
        receiver,
        Node::IntegerNode { .. }
            | Node::FloatNode { .. }
            | Node::RationalNode { .. }
            | Node::ImaginaryNode { .. }
    )
    .then_some(receiver)
}

/// The sign and the base-2^32 digits of an integer literal, `- 1` included.
pub(crate) fn integer_literal(node: &Node<'_>) -> Option<(bool, Vec<u32>)> {
    let negated = negated_numeric_literal(node);
    let value = negated.as_ref().unwrap_or(node).as_integer_node()?.value();
    let (negative, digits) = value.to_u32_digits();
    let zero = digits.iter().all(|digit| *digit == 0);
    Some((!zero && negative != negated.is_some(), digits.to_vec()))
}

/// Whether `node` is an integer literal for 0.
pub(crate) fn is_integer_zero(node: &Node<'_>) -> bool {
    integer_literal(node).is_some_and(|(_, digits)| digits.iter().all(|digit| *digit == 0))
}

/// An `int` in RuboCop's AST: an integer literal, or `__LINE__`.
pub(crate) fn is_int(node: &Node<'_>) -> bool {
    node.as_source_line_node().is_some() || integer_literal(node).is_some()
}

/// RuboCop's `recursive_basic_literal?`: a literal built only from basic
/// literals, possibly combined with comparison operators, `*`, `!`, `<=>`,
/// `&&`/`||`, parentheses, collections, ranges, and interpolation of such.
pub fn is_recursive_basic_literal(node: &Node<'_>) -> bool {
    match node {
        Node::StringNode { .. }
        | Node::XStringNode { .. }
        | Node::SymbolNode { .. }
        | Node::IntegerNode { .. }
        | Node::FloatNode { .. }
        | Node::RationalNode { .. }
        | Node::ImaginaryNode { .. }
        | Node::TrueNode { .. }
        | Node::FalseNode { .. }
        | Node::NilNode { .. }
        | Node::RegularExpressionNode { .. }
        | Node::SourceFileNode { .. }
        | Node::SourceLineNode { .. } => true,
        // `- 1` is the literal -1 in RuboCop's AST.
        Node::CallNode { .. } if negated_numeric_literal(node).is_some() => true,
        Node::CallNode { .. } => {
            let call = node.as_call_node().unwrap();
            const METHODS: [&[u8]; 10] = [
                b"==", b"===", b"!=", b"<=", b">=", b">", b"<", b"*", b"!", b"<=>",
            ];
            // RuboCop represents safe navigation as `csend`, not `send`.
            !call.is_safe_navigation()
                && METHODS.contains(&call.name().as_slice())
                && call.block().is_none()
                && call
                    .receiver()
                    .is_some_and(|receiver| is_recursive_basic_literal(&receiver))
                && call.arguments().is_none_or(|arguments| {
                    arguments
                        .arguments()
                        .iter()
                        .all(|argument| is_recursive_basic_literal(&argument))
                })
        }
        Node::AndNode { .. } => {
            let and = node.as_and_node().unwrap();
            is_recursive_basic_literal(&and.left()) && is_recursive_basic_literal(&and.right())
        }
        Node::OrNode { .. } => {
            let or = node.as_or_node().unwrap();
            is_recursive_basic_literal(&or.left()) && is_recursive_basic_literal(&or.right())
        }
        Node::InterpolatedStringNode { .. } => node
            .as_interpolated_string_node()
            .unwrap()
            .parts()
            .iter()
            .all(|part| is_recursive_basic_literal(&part)),
        Node::InterpolatedSymbolNode { .. } => node
            .as_interpolated_symbol_node()
            .unwrap()
            .parts()
            .iter()
            .all(|part| is_recursive_basic_literal(&part)),
        Node::InterpolatedXStringNode { .. } => node
            .as_interpolated_x_string_node()
            .unwrap()
            .parts()
            .iter()
            .all(|part| is_recursive_basic_literal(&part)),
        Node::InterpolatedRegularExpressionNode { .. } => node
            .as_interpolated_regular_expression_node()
            .unwrap()
            .parts()
            .iter()
            .all(|part| is_recursive_basic_literal(&part)),
        Node::EmbeddedStatementsNode { .. } => node
            .as_embedded_statements_node()
            .unwrap()
            .statements()
            .is_none_or(|statements| {
                statements
                    .body()
                    .iter()
                    .all(|statement| is_recursive_basic_literal(&statement))
            }),
        Node::StatementsNode { .. } => node
            .as_statements_node()
            .unwrap()
            .body()
            .iter()
            .all(|statement| is_recursive_basic_literal(&statement)),
        Node::ParenthesesNode { .. } => node
            .as_parentheses_node()
            .unwrap()
            .body()
            .is_none_or(|body| is_recursive_basic_literal(&body)),
        Node::ArrayNode { .. } => node
            .as_array_node()
            .unwrap()
            .elements()
            .iter()
            .all(|element| is_recursive_basic_literal(&element)),
        Node::HashNode { .. } => node
            .as_hash_node()
            .unwrap()
            .elements()
            .iter()
            .all(|element| is_recursive_basic_literal(&element)),
        Node::KeywordHashNode { .. } => node
            .as_keyword_hash_node()
            .unwrap()
            .elements()
            .iter()
            .all(|element| is_recursive_basic_literal(&element)),
        Node::AssocNode { .. } => {
            let pair = node.as_assoc_node().unwrap();
            is_recursive_basic_literal(&pair.key()) && is_recursive_basic_literal(&pair.value())
        }
        Node::RangeNode { .. } => {
            let range = node.as_range_node().unwrap();
            range
                .left()
                .is_none_or(|left| is_recursive_basic_literal(&left))
                && range
                    .right()
                    .is_none_or(|right| is_recursive_basic_literal(&right))
        }
        _ => false,
    }
}

/// RuboCop's `literal?`: the node's own type is a literal (contents are not
/// inspected, so `[foo]` counts).
pub fn is_literal(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::StringNode { .. }
            | Node::InterpolatedStringNode { .. }
            | Node::XStringNode { .. }
            | Node::InterpolatedXStringNode { .. }
            | Node::SymbolNode { .. }
            | Node::InterpolatedSymbolNode { .. }
            | Node::IntegerNode { .. }
            | Node::FloatNode { .. }
            | Node::RationalNode { .. }
            | Node::ImaginaryNode { .. }
            | Node::ArrayNode { .. }
            | Node::HashNode { .. }
            | Node::KeywordHashNode { .. }
            | Node::RegularExpressionNode { .. }
            | Node::InterpolatedRegularExpressionNode { .. }
            | Node::RangeNode { .. }
            | Node::TrueNode { .. }
            | Node::FalseNode { .. }
            | Node::NilNode { .. }
            | Node::SourceFileNode { .. }
            | Node::SourceLineNode { .. }
    ) || negated_numeric_literal(node).is_some()
}

/// RuboCop's `basic_literal?`: a literal that is not composite (no
/// interpolation, collection, range, regexp or backticks).
pub fn is_basic_literal(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::StringNode { .. }
            | Node::SymbolNode { .. }
            | Node::IntegerNode { .. }
            | Node::FloatNode { .. }
            | Node::RationalNode { .. }
            | Node::ImaginaryNode { .. }
            | Node::TrueNode { .. }
            | Node::FalseNode { .. }
            | Node::NilNode { .. }
            | Node::SourceFileNode { .. }
            | Node::SourceLineNode { .. }
    ) || negated_numeric_literal(node).is_some()
}

/// RuboCop's `operator_method?`, for Prism's method names (`-@`, `!`, `[]`,
/// `[]=`, `==`, …).
pub fn is_operator_method(name: &[u8]) -> bool {
    const OPERATOR_METHODS: [&[u8]; 30] = [
        b"|", b"^", b"&", b"<=>", b"==", b"===", b"=~", b">", b">=", b"<", b"<=", b"<<", b">>",
        b"+", b"-", b"*", b"/", b"%", b"**", b"~", b"+@", b"-@", b"!@", b"~@", b"[]", b"[]=", b"!",
        b"!=", b"!~", b"`",
    ];
    OPERATOR_METHODS.contains(&name)
}

/// Ruby's `Float#to_s`: the shortest digits that read back as the same
/// float, in fixed notation for decimal exponents from -4 to 15, else in
/// scientific notation with at least two exponent digits.
pub fn float_to_s(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f < 0.0 { "-Infinity" } else { "Infinity" }.into();
    }
    let sign = if f.is_sign_negative() { "-" } else { "" };
    if f == 0.0 {
        return format!("{sign}0.0");
    }
    let e = format!("{:e}", f.abs());
    let (mantissa, exp) = e.split_once('e').unwrap();
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let decpt = exp.parse::<i64>().unwrap() + 1;
    let n = digits.len() as i64;
    if 0 < decpt && decpt <= 15 {
        if n <= decpt {
            format!("{sign}{digits}{}.0", "0".repeat((decpt - n) as usize))
        } else {
            let (a, b) = digits.split_at(decpt as usize);
            format!("{sign}{a}.{b}")
        }
    } else if -4 < decpt && decpt <= 0 {
        format!("{sign}0.{}{digits}", "0".repeat(-decpt as usize))
    } else {
        let (a, b) = digits.split_at(1);
        let b = if b.is_empty() { "0" } else { b };
        let x = decpt - 1;
        format!(
            "{sign}{a}.{b}e{}{:02}",
            if x < 0 { '-' } else { '+' },
            x.unsigned_abs()
        )
    }
}

/// RuboCop's `heredoc?`: a string or command literal opened with `<<`.
pub fn is_heredoc(node: &Node<'_>) -> bool {
    let opening = match node {
        Node::StringNode { .. } => node.as_string_node().unwrap().opening_loc(),
        Node::InterpolatedStringNode { .. } => {
            node.as_interpolated_string_node().unwrap().opening_loc()
        }
        Node::XStringNode { .. } => Some(node.as_x_string_node().unwrap().opening_loc()),
        Node::InterpolatedXStringNode { .. } => {
            Some(node.as_interpolated_x_string_node().unwrap().opening_loc())
        }
        _ => None,
    };
    opening.is_some_and(|o| o.as_slice().starts_with(b"<<"))
}

/// RuboCop's `assignment?`: variable, constant and multiple assignments,
/// and their `op=`, `||=` and `&&=` forms (on calls and indexes too).
pub fn is_assignment(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::LocalVariableWriteNode { .. }
            | Node::InstanceVariableWriteNode { .. }
            | Node::ClassVariableWriteNode { .. }
            | Node::GlobalVariableWriteNode { .. }
            | Node::ConstantWriteNode { .. }
            | Node::ConstantPathWriteNode { .. }
            | Node::MultiWriteNode { .. }
            | Node::LocalVariableOperatorWriteNode { .. }
            | Node::LocalVariableOrWriteNode { .. }
            | Node::LocalVariableAndWriteNode { .. }
            | Node::InstanceVariableOperatorWriteNode { .. }
            | Node::InstanceVariableOrWriteNode { .. }
            | Node::InstanceVariableAndWriteNode { .. }
            | Node::ClassVariableOperatorWriteNode { .. }
            | Node::ClassVariableOrWriteNode { .. }
            | Node::ClassVariableAndWriteNode { .. }
            | Node::GlobalVariableOperatorWriteNode { .. }
            | Node::GlobalVariableOrWriteNode { .. }
            | Node::GlobalVariableAndWriteNode { .. }
            | Node::ConstantOperatorWriteNode { .. }
            | Node::ConstantOrWriteNode { .. }
            | Node::ConstantAndWriteNode { .. }
            | Node::ConstantPathOperatorWriteNode { .. }
            | Node::ConstantPathOrWriteNode { .. }
            | Node::ConstantPathAndWriteNode { .. }
            | Node::CallOperatorWriteNode { .. }
            | Node::CallOrWriteNode { .. }
            | Node::CallAndWriteNode { .. }
            | Node::IndexOperatorWriteNode { .. }
            | Node::IndexOrWriteNode { .. }
            | Node::IndexAndWriteNode { .. }
    )
}

/// The value of an assignment (`children.last`, `rhs`, `expression`).
pub(crate) fn assignment_value<'pr>(node: &Node<'pr>) -> Option<Node<'pr>> {
    Some(match node {
        Node::LocalVariableWriteNode { .. } => node.as_local_variable_write_node()?.value(),
        Node::InstanceVariableWriteNode { .. } => node.as_instance_variable_write_node()?.value(),
        Node::ClassVariableWriteNode { .. } => node.as_class_variable_write_node()?.value(),
        Node::GlobalVariableWriteNode { .. } => node.as_global_variable_write_node()?.value(),
        Node::ConstantWriteNode { .. } => node.as_constant_write_node()?.value(),
        Node::ConstantPathWriteNode { .. } => node.as_constant_path_write_node()?.value(),
        Node::MultiWriteNode { .. } => node.as_multi_write_node()?.value(),
        Node::LocalVariableOperatorWriteNode { .. } => {
            node.as_local_variable_operator_write_node()?.value()
        }
        Node::LocalVariableOrWriteNode { .. } => node.as_local_variable_or_write_node()?.value(),
        Node::LocalVariableAndWriteNode { .. } => node.as_local_variable_and_write_node()?.value(),
        Node::InstanceVariableOperatorWriteNode { .. } => {
            node.as_instance_variable_operator_write_node()?.value()
        }
        Node::InstanceVariableOrWriteNode { .. } => {
            node.as_instance_variable_or_write_node()?.value()
        }
        Node::InstanceVariableAndWriteNode { .. } => {
            node.as_instance_variable_and_write_node()?.value()
        }
        Node::ClassVariableOperatorWriteNode { .. } => {
            node.as_class_variable_operator_write_node()?.value()
        }
        Node::ClassVariableOrWriteNode { .. } => node.as_class_variable_or_write_node()?.value(),
        Node::ClassVariableAndWriteNode { .. } => node.as_class_variable_and_write_node()?.value(),
        Node::GlobalVariableOperatorWriteNode { .. } => {
            node.as_global_variable_operator_write_node()?.value()
        }
        Node::GlobalVariableOrWriteNode { .. } => node.as_global_variable_or_write_node()?.value(),
        Node::GlobalVariableAndWriteNode { .. } => {
            node.as_global_variable_and_write_node()?.value()
        }
        Node::ConstantOperatorWriteNode { .. } => node.as_constant_operator_write_node()?.value(),
        Node::ConstantOrWriteNode { .. } => node.as_constant_or_write_node()?.value(),
        Node::ConstantAndWriteNode { .. } => node.as_constant_and_write_node()?.value(),
        Node::ConstantPathOperatorWriteNode { .. } => {
            node.as_constant_path_operator_write_node()?.value()
        }
        Node::ConstantPathOrWriteNode { .. } => node.as_constant_path_or_write_node()?.value(),
        Node::ConstantPathAndWriteNode { .. } => node.as_constant_path_and_write_node()?.value(),
        Node::CallOperatorWriteNode { .. } => node.as_call_operator_write_node()?.value(),
        Node::CallOrWriteNode { .. } => node.as_call_or_write_node()?.value(),
        Node::CallAndWriteNode { .. } => node.as_call_and_write_node()?.value(),
        Node::IndexOperatorWriteNode { .. } => node.as_index_operator_write_node()?.value(),
        Node::IndexOrWriteNode { .. } => node.as_index_or_write_node()?.value(),
        Node::IndexAndWriteNode { .. } => node.as_index_and_write_node()?.value(),
        _ => return None,
    })
}

/// The constant path a `Foo::Bar = …` write (or its `||=`, `&&=` and `op=`
/// form) assigns.
pub fn constant_path_write_target<'pr>(node: &Node<'pr>) -> Option<Node<'pr>> {
    Some(match node {
        Node::ConstantPathWriteNode { .. } => {
            node.as_constant_path_write_node()?.target().as_node()
        }
        Node::ConstantPathOrWriteNode { .. } => {
            node.as_constant_path_or_write_node()?.target().as_node()
        }
        Node::ConstantPathAndWriteNode { .. } => {
            node.as_constant_path_and_write_node()?.target().as_node()
        }
        Node::ConstantPathOperatorWriteNode { .. } => node
            .as_constant_path_operator_write_node()?
            .target()
            .as_node(),
        _ => return None,
    })
}

/// RuboCop's `variable?`: a local, instance, class or global variable read.
pub fn is_variable(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::LocalVariableReadNode { .. }
            | Node::ItLocalVariableReadNode { .. }
            | Node::InstanceVariableReadNode { .. }
            | Node::ClassVariableReadNode { .. }
            | Node::GlobalVariableReadNode { .. }
    )
}

/// Whether a standalone static symbol is `sym`, not a physically composed
/// `dsym`, in the pinned reference. Extracted unchanged from SymbolArray for
/// Naming/VariableNumber; quoted hash labels and percent-array elements have
/// different builder ownership, so callers handle those contexts separately.
pub(crate) fn is_reference_symbol(n: &Node<'_>, file: &SourceFile) -> bool {
    let Some(s) = n.as_symbol_node() else {
        return false;
    };
    // The pinned builder represents empty quoted/%s symbols as dsym.
    if s.unescaped().is_empty() {
        return false;
    }
    let Some(loc) = s.value_loc() else {
        return true;
    };
    let single = s
        .opening_loc()
        .is_some_and(|l| l.as_slice() == b":'" || l.as_slice().starts_with(b"%s"));
    let mut heads = file
        .character_offsets(loc.start_offset()..loc.end_offset())
        .peekable();
    while let Some(i) = heads.next() {
        if !single && file.bytes[i] == b'\\' {
            if let Some(j) = heads.next()
                && file.bytes[j] == b'\r'
                && heads.peek().is_some_and(|&k| file.bytes[k] == b'\n')
            {
                heads.next();
            }
        } else if file.bytes[i] == b'\n' && i + 1 < loc.end_offset() {
            return false;
        }
    }
    true
}

/// RuboCop's `const_type?`: a constant reference (`Foo`, `Foo::Bar`, `::Foo`).
/// `__ENCODING__` counts: RuboCop's AST spells it `Encoding::UTF_8`.
/// RuboCop's `AllowedReceivers#receiver_name`: the name of a receiver up to
/// its first constant receiver (`Rails.cache`), else the first call of the
/// chain, else the node's source.
pub fn receiver_name(node: &Node<'_>) -> String {
    let call = node.as_call_node();
    // `Node#receiver`: a send's, or the call of a literal block's.
    let receiver = call.as_ref().and_then(|c| c.receiver());
    if let Some(receiver) = &receiver
        && !is_const(receiver)
    {
        return receiver_name(receiver);
    }
    // `send_type?`: not `&.` and not a literal block.
    match call.filter(|c| {
        !c.is_safe_navigation() && !c.block().is_some_and(|b| b.as_block_node().is_some())
    }) {
        Some(c) => {
            let name = String::from_utf8_lossy(c.name().as_slice());
            match receiver {
                Some(receiver) => format!("{}.{name}", receiver_name(&receiver)),
                None => name.into_owned(),
            }
        }
        None => String::from_utf8_lossy(node.location().as_slice()).into_owned(),
    }
}

pub fn is_const(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ConstantReadNode { .. }
            | Node::ConstantPathNode { .. }
            | Node::SourceEncodingNode { .. }
    )
}

/// RuboCop's `const_name`: the constant's written path without a leading
/// `::` (`Foo::Bar`). `None` for non-constants; a non-constant namespace
/// renders empty, as in RuboCop (`self::Foo` -> `::Foo`).
pub fn const_name(node: &Node<'_>) -> Option<String> {
    match node {
        Node::ConstantReadNode { .. } => Some(
            String::from_utf8_lossy(node.as_constant_read_node().unwrap().name().as_slice())
                .into_owned(),
        ),
        Node::ConstantPathNode { .. } => {
            let path = node.as_constant_path_node().unwrap();
            let short = short_const_name(node).unwrap_or_default();
            match path.parent() {
                None => Some(short),
                Some(parent) => Some(format!(
                    "{}::{short}",
                    const_name(&parent).unwrap_or_default()
                )),
            }
        }
        _ => None,
    }
}

/// The last segment of a constant reference (`Bar` in `Foo::Bar`).
pub fn short_const_name(node: &Node<'_>) -> Option<String> {
    match node {
        Node::ConstantReadNode { .. } => Some(
            String::from_utf8_lossy(node.as_constant_read_node().unwrap().name().as_slice())
                .into_owned(),
        ),
        Node::ConstantPathNode { .. } => node
            .as_constant_path_node()
            .unwrap()
            .name()
            .map(|name| String::from_utf8_lossy(name.as_slice()).into_owned()),
        _ => None,
    }
}

/// Whether `node` is `Name` or `::Name` for one of `names` (RuboCop's
/// `global_const?`).
pub fn is_global_const(node: &Node<'_>, names: &[&str]) -> bool {
    let top_level = match node {
        Node::ConstantReadNode { .. } => true,
        Node::ConstantPathNode { .. } => node.as_constant_path_node().unwrap().parent().is_none(),
        _ => false,
    };
    top_level && short_const_name(node).is_some_and(|name| names.contains(&name.as_str()))
}

/// RuboCop's `Node#pure?`, conservatively: literals, variables, constants,
/// `defined?` and `__FILE__`/`__LINE__` are pure, and so are arrays, hashes,
/// ranges, interpolations, parentheses, conditionals, loops and `begin`
/// without `rescue` whose parts are; anything else (a send, a block, a
/// splat, an assignment) is not.
pub(crate) fn is_pure(node: &Node<'_>) -> bool {
    fn all<'pr>(nodes: impl IntoIterator<Item = Node<'pr>>) -> bool {
        nodes.into_iter().all(|node| is_pure(&node))
    }
    fn statements(node: Option<ruby_prism::StatementsNode<'_>>) -> bool {
        node.is_none_or(|s| all(s.body().iter()))
    }
    match node {
        Node::SourceFileNode { .. }
        | Node::SourceLineNode { .. }
        // `__ENCODING__` is `Encoding::UTF_8`, a `const`.
        | Node::SourceEncodingNode { .. }
        | Node::ConstantReadNode { .. }
        | Node::ConstantPathNode { .. }
        | Node::ClassVariableReadNode { .. }
        | Node::DefinedNode { .. }
        | Node::FalseNode { .. }
        | Node::FloatNode { .. }
        | Node::GlobalVariableReadNode { .. }
        | Node::IntegerNode { .. }
        | Node::InstanceVariableReadNode { .. }
        | Node::LocalVariableReadNode { .. }
        | Node::ItLocalVariableReadNode { .. }
        | Node::NilNode { .. }
        | Node::StringNode { .. }
        | Node::SymbolNode { .. }
        | Node::TrueNode { .. }
        | Node::RegularExpressionNode { .. } => true,
        Node::CallNode { .. } => {
            // `- 1` is the literal -1 in RuboCop's AST.
            negated_numeric_literal(node).is_some_and(|literal| {
                matches!(literal, Node::IntegerNode { .. } | Node::FloatNode { .. })
            })
        }
        Node::AndNode { .. } => {
            let n = node.as_and_node().unwrap();
            is_pure(&n.left()) && is_pure(&n.right())
        }
        Node::OrNode { .. } => {
            let n = node.as_or_node().unwrap();
            is_pure(&n.left()) && is_pure(&n.right())
        }
        Node::ArrayNode { .. } => all(node.as_array_node().unwrap().elements().iter()),
        Node::HashNode { .. } => all(node.as_hash_node().unwrap().elements().iter()),
        Node::KeywordHashNode { .. } => all(node.as_keyword_hash_node().unwrap().elements().iter()),
        Node::AssocNode { .. } => {
            let n = node.as_assoc_node().unwrap();
            is_pure(&n.key()) && is_pure(&n.value())
        }
        Node::ImplicitNode { .. } => is_pure(&node.as_implicit_node().unwrap().value()),
        Node::ParenthesesNode { .. } => node.as_parentheses_node().unwrap().body().is_none_or(|b| is_pure(&b)),
        Node::StatementsNode { .. } => all(node.as_statements_node().unwrap().body().iter()),
        Node::InterpolatedStringNode { .. } => {
            all(node.as_interpolated_string_node().unwrap().parts().iter())
        }
        Node::InterpolatedSymbolNode { .. } => {
            all(node.as_interpolated_symbol_node().unwrap().parts().iter())
        }
        Node::InterpolatedRegularExpressionNode { .. } => {
            all(node.as_interpolated_regular_expression_node().unwrap().parts().iter())
        }
        Node::EmbeddedStatementsNode { .. } => {
            statements(node.as_embedded_statements_node().unwrap().statements())
        }
        Node::EmbeddedVariableNode { .. } => {
            is_pure(&node.as_embedded_variable_node().unwrap().variable())
        }
        Node::RangeNode { .. } => {
            let n = node.as_range_node().unwrap();
            n.left().is_none_or(|l| is_pure(&l)) && n.right().is_none_or(|r| is_pure(&r))
        }
        Node::FlipFlopNode { .. } => {
            let n = node.as_flip_flop_node().unwrap();
            n.left().is_none_or(|l| is_pure(&l)) && n.right().is_none_or(|r| is_pure(&r))
        }
        Node::IfNode { .. } => {
            let n = node.as_if_node().unwrap();
            is_pure(&n.predicate())
                && statements(n.statements())
                && n.subsequent().is_none_or(|s| is_pure(&s))
        }
        Node::UnlessNode { .. } => {
            let n = node.as_unless_node().unwrap();
            is_pure(&n.predicate())
                && statements(n.statements())
                && n.else_clause().is_none_or(|e| statements(e.statements()))
        }
        Node::ElseNode { .. } => statements(node.as_else_node().unwrap().statements()),
        Node::CaseNode { .. } => {
            let n = node.as_case_node().unwrap();
            n.predicate().is_none_or(|p| is_pure(&p))
                && all(n.conditions().iter())
                && n.else_clause().is_none_or(|e| statements(e.statements()))
        }
        Node::WhenNode { .. } => {
            let n = node.as_when_node().unwrap();
            all(n.conditions().iter()) && statements(n.statements())
        }
        Node::WhileNode { .. } => {
            let n = node.as_while_node().unwrap();
            is_pure(&n.predicate()) && statements(n.statements())
        }
        Node::UntilNode { .. } => {
            let n = node.as_until_node().unwrap();
            is_pure(&n.predicate()) && statements(n.statements())
        }
        // `kwbegin`, or `ensure`; a `rescue` is not pure.
        Node::BeginNode { .. } => {
            let n = node.as_begin_node().unwrap();
            n.rescue_clause().is_none()
                && statements(n.statements())
                && n.ensure_clause().is_none_or(|e| statements(e.statements()))
        }
        _ => false,
    }
}

/// Read-side `[]` send of a compound index assignment. Plain setters and
/// multiple-assignment targets have no getter. This borrows the original AST;
/// in particular it must not be used as a correctable literal expression.
pub(crate) struct IndexGetter<'pr> {
    pub receiver: Node<'pr>,
    pub arguments: Vec<Node<'pr>>,
    pub safe_navigation: bool,
    /// The end of the closing `]`: of the getter's source.
    pub closing_end: usize,
}
pub(crate) fn compound_index_getter<'pr>(node: &Node<'pr>) -> Option<IndexGetter<'pr>> {
    macro_rules! getter {
        ($access:ident) => {{
            let n = node.$access().unwrap();
            let mut arguments: Vec<_> = n
                .arguments()
                .map(|a| a.arguments().iter().collect())
                .unwrap_or_default();
            if let Some(block) = n.block() {
                arguments.push(block.as_node());
            }
            IndexGetter {
                receiver: n.receiver()?,
                arguments,
                safe_navigation: n.is_safe_navigation(),
                closing_end: n.closing_loc().end_offset(),
            }
        }};
    }
    Some(match node {
        Node::IndexOperatorWriteNode { .. } => getter!(as_index_operator_write_node),
        Node::IndexOrWriteNode { .. } => getter!(as_index_or_write_node),
        Node::IndexAndWriteNode { .. } => getter!(as_index_and_write_node),
        _ => return None,
    })
}

#[cfg(test)]
thread_local! {
    /// Number of argument nodes collected by `call_arguments` on this thread.
    pub(crate) static CALL_ARGUMENT_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A call's arguments as RuboCop's AST sees them: the positional ones, then
/// a block argument (`&blk`) as the last one. A literal block is not one.
pub fn call_arguments<'pr>(call: &CallNode<'pr>) -> Vec<Node<'pr>> {
    let mut arguments: Vec<Node<'pr>> = call
        .arguments()
        .map(|arguments| arguments.arguments().iter().collect())
        .unwrap_or_default();
    if let Some(block) = call
        .block()
        .filter(|block| block.as_block_argument_node().is_some())
    {
        arguments.push(block);
    }
    #[cfg(test)]
    CALL_ARGUMENT_VISITS.set(CALL_ARGUMENT_VISITS.get() + arguments.len());
    arguments
}

/// Where the parser gem's send node of a call carrying a literal block ends:
/// the block is not part of it. `call` is a call, `super` or bare `super`.
pub(crate) fn send_end(call: &Node<'_>) -> Option<usize> {
    if let Some(c) = call.as_call_node() {
        let ends = [
            c.receiver().map(|n| n.location().end_offset()),
            c.message_loc().map(|l| l.end_offset()),
            c.arguments().map(|a| a.location().end_offset()),
            c.closing_loc().map(|l| l.end_offset()),
        ];
        return ends.into_iter().flatten().max();
    }
    if let Some(s) = call.as_super_node() {
        let ends = [
            Some(s.keyword_loc().end_offset()),
            s.arguments().map(|a| a.location().end_offset()),
            s.rparen_loc().map(|l| l.end_offset()),
        ];
        return ends.into_iter().flatten().max();
    }
    Some(call.as_forwarding_super_node()?.location().start_offset() + "super".len())
}

/// Whether a call, `super` or `zsuper` has a literal block: in RuboCop's
/// AST, a `block` node around the send and everything in it.
pub(crate) fn has_literal_block(node: &Node<'_>) -> bool {
    let block = match node {
        Node::CallNode { .. } => node.as_call_node().unwrap().block(),
        Node::SuperNode { .. } => node.as_super_node().unwrap().block(),
        Node::ForwardingSuperNode { .. } => {
            return node.as_forwarding_super_node().unwrap().block().is_some();
        }
        _ => None,
    };
    block.is_some_and(|b| b.as_block_node().is_some())
}

/// A `send` in RuboCop's AST: a call without `&.` or a literal block that is
/// neither a `match_with_lvasgn` nor a negated literal (`- 1`).
pub(crate) fn is_send(node: &Node<'_>) -> bool {
    node.as_call_node()
        .is_some_and(|call| !call.is_safe_navigation() && !is_match_with_lvasgn(&call))
        && !has_literal_block(node)
        && negated_numeric_literal(node).is_none()
}

/// A `block` in RuboCop's AST, not a `numblock` or `itblock`: a literal
/// block's or lambda's parameters are neither numbered nor `it`.
pub(crate) fn plain_block_parameters(parameters: Option<Node<'_>>) -> bool {
    !matches!(
        parameters,
        Some(Node::NumberedParametersNode { .. } | Node::ItParametersNode { .. })
    )
}

/// Whether a node is the whole body of a `block` in RuboCop's AST (a
/// literal block or `->`, see [`plain_block_parameters`]): the one
/// statement of its body. `ancestors` are the node's, innermost first.
pub(crate) fn sole_body_of_block<'a, 'pr: 'a>(
    mut ancestors: impl Iterator<Item = &'a Node<'pr>>,
) -> bool {
    let Some(statements) = ancestors.next().and_then(|n| n.as_statements_node()) else {
        return false;
    };
    if statements.body().iter().count() != 1 {
        return false;
    }
    match ancestors.next() {
        Some(node @ Node::BlockNode { .. }) => {
            plain_block_parameters(node.as_block_node().unwrap().parameters())
        }
        Some(node @ Node::LambdaNode { .. }) => {
            plain_block_parameters(node.as_lambda_node().unwrap().parameters())
        }
        _ => false,
    }
}

/// Whether RuboCop's AST has a `match_with_lvasgn` instead of a `send` for
/// `call`: `/re/ =~ x`, with named captures or not.
pub(crate) fn is_match_with_lvasgn(call: &CallNode<'_>) -> bool {
    call.name().as_slice() == b"=~"
        && call.call_operator_loc().is_none()
        && call
            .receiver()
            .is_some_and(|r| r.as_regular_expression_node().is_some())
}

/// Whether `parent` (the first ancestor past an `ArgumentsNode`) is a `send`
/// above `child` in RuboCop's AST: a call (not `&.`), or the synthetic send
/// of a compound or multiple assignment's receiver and indices, though not of
/// its value, which belongs to the assignment.
pub(crate) fn is_send_parent(parent: &Node<'_>, child: &Node<'_>) -> bool {
    let (value, safe) = match parent {
        Node::CallNode { .. } => {
            let call = parent.as_call_node().unwrap();
            return !call.is_safe_navigation() && !is_match_with_lvasgn(&call);
        }
        Node::CallTargetNode { .. } => {
            return !parent.as_call_target_node().unwrap().is_safe_navigation();
        }
        Node::IndexTargetNode { .. } => return true,
        Node::CallAndWriteNode { .. } => {
            let n = parent.as_call_and_write_node().unwrap();
            (n.value(), n.is_safe_navigation())
        }
        Node::CallOrWriteNode { .. } => {
            let n = parent.as_call_or_write_node().unwrap();
            (n.value(), n.is_safe_navigation())
        }
        Node::CallOperatorWriteNode { .. } => {
            let n = parent.as_call_operator_write_node().unwrap();
            (n.value(), n.is_safe_navigation())
        }
        Node::IndexAndWriteNode { .. } => {
            (parent.as_index_and_write_node().unwrap().value(), false)
        }
        Node::IndexOrWriteNode { .. } => (parent.as_index_or_write_node().unwrap().value(), false),
        Node::IndexOperatorWriteNode { .. } => (
            parent.as_index_operator_write_node().unwrap().value(),
            false,
        ),
        _ => return false,
    };
    !safe && child.location().end_offset() <= value.location().start_offset()
}

/// Read-side send of a compound attribute assignment (`a.b += 1`, `a.b ||=
/// 1`, `a.b &&= 1`), which Prism fuses into one write node while RuboCop's
/// AST keeps the getter `(send a :b)` inside it; from [`call_or_getter`],
/// a call's too.
pub(crate) struct CallGetter<'pr> {
    pub receiver: Option<Node<'pr>>,
    pub name: ruby_prism::ConstantId<'pr>,
    pub message_loc: Option<ruby_prism::Location<'pr>>,
    pub call_operator_loc: Option<ruby_prism::Location<'pr>>,
    pub safe_navigation: bool,
}
pub(crate) fn compound_call_getter<'pr>(node: &Node<'pr>) -> Option<CallGetter<'pr>> {
    macro_rules! getter {
        ($access:ident) => {{
            let n = node.$access().unwrap();
            CallGetter {
                receiver: n.receiver(),
                name: n.read_name(),
                message_loc: n.message_loc(),
                call_operator_loc: n.call_operator_loc(),
                safe_navigation: n.is_safe_navigation(),
            }
        }};
    }
    Some(match node {
        Node::CallOperatorWriteNode { .. } => getter!(as_call_operator_write_node),
        Node::CallOrWriteNode { .. } => getter!(as_call_or_write_node),
        Node::CallAndWriteNode { .. } => getter!(as_call_and_write_node),
        _ => return None,
    })
}

/// Whether [`call_or_getter`] finds a call in nodes of this kind.
pub(crate) fn is_call_or_getter(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::CallNode { .. }
            | Node::CallOperatorWriteNode { .. }
            | Node::CallOrWriteNode { .. }
            | Node::CallAndWriteNode { .. }
    )
}

/// The `send` or `csend` that RuboCop's AST has for a call or in a compound
/// assignment.
pub(crate) fn call_or_getter<'pr>(node: &Node<'pr>) -> Option<CallGetter<'pr>> {
    let Some(call) = node.as_call_node() else {
        return compound_call_getter(node);
    };
    Some(CallGetter {
        receiver: call.receiver(),
        name: call.name(),
        message_loc: call.message_loc(),
        call_operator_loc: call.call_operator_loc(),
        safe_navigation: call.is_safe_navigation(),
    })
}

/// Where the call that [`call_or_getter`] finds in `node` ends, without its
/// literal block.
pub(crate) fn call_or_getter_end(node: &Node<'_>) -> usize {
    compound_call_getter(node)
        .and_then(|getter| getter.message_loc)
        .map_or_else(|| source_end(node), |name| name.end_offset())
}

/// `(args (arg $_) (arg $_))`: the two ordinary parameters that a literal
/// block takes, and nothing else (a trailing comma, `|a, b,|`, aside).
pub(crate) fn two_block_parameters<'pr>(
    block: &ruby_prism::BlockNode<'pr>,
) -> Option<(
    ruby_prism::RequiredParameterNode<'pr>,
    ruby_prism::RequiredParameterNode<'pr>,
)> {
    let bp = block.parameters()?.as_block_parameters_node()?;
    if !bp.locals().is_empty() {
        return None;
    }
    let p = bp.parameters()?;
    if p.requireds().len() != 2
        || !p.optionals().is_empty()
        || !p.posts().is_empty()
        || p.rest()
            .is_some_and(|r| r.as_implicit_rest_node().is_none())
        || !p.keywords().is_empty()
        || p.keyword_rest().is_some()
        || p.block().is_some()
    {
        return None;
    }
    let mut required = p.requireds().iter();
    Some((
        required.next()?.as_required_parameter_node()?,
        required.next()?.as_required_parameter_node()?,
    ))
}

/// The one statement that is the body of a literal block.
pub(crate) fn only_statement<'pr>(block: &ruby_prism::BlockNode<'pr>) -> Option<Node<'pr>> {
    let body = block.body()?.as_statements_node()?.body();
    body.first().filter(|_| body.len() == 1)
}

/// `(lvar name)`.
pub(crate) fn is_local_variable(node: &Node<'_>, name: &[u8]) -> bool {
    node.as_local_variable_read_node()
        .is_some_and(|n| n.name().as_slice() == name)
}

/// `(send (lvar left) operator (lvar right))`.
pub(crate) fn is_operation_on(node: &Node<'_>, left: &[u8], operator: &[u8], right: &[u8]) -> bool {
    node.as_call_node().is_some_and(|call| {
        call.name().as_slice() == operator
            && !call.is_safe_navigation()
            && !has_literal_block(node)
            && call.receiver().is_some_and(|r| is_local_variable(&r, left))
            && matches!(&call_arguments(&call)[..], [arg] if is_local_variable(arg, right))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether the first two statements of `source` are structurally equal.
    fn same(source: &str) -> bool {
        let result = ruby_prism::parse(source.as_bytes());
        assert_eq!(result.errors().count(), 0, "{source:?} must parse");
        let program = result.node();
        let statements = program.as_program_node().unwrap().statements().body();
        let first = statements.iter().next().unwrap();
        let second = statements.iter().nth(1).unwrap();
        same_node(&first, &second)
    }

    /// Pairs of statements, and whether RuboCop's nodes for them are equal
    /// by `==`, by `eql?` and by `to_s`.
    #[test]
    fn nodes_are_equal_as_in_rubocop() {
        for (source, value, hash, text) in [
            ("if a then b end; b if a", true, true, true),
            ("if a\nb\nend; a ? b : nil", false, false, false),
            ("a ? b : c; if a then b else c end", true, true, true),
            ("unless a; b; else; c; end; a ? c : b", true, true, true),
            ("unless a; b; end; if a; else; b; end", true, true, true),
            ("if a; b; else; end; if a; b; end", true, true, true),
            (
                "if a; elsif b; c; end; if a; else; if b; c; end; end",
                true,
                true,
                true,
            ),
            ("if a then b end; if a then (b) end", false, false, false),
            (
                "if a then b end; if !a then else b end",
                false,
                false,
                false,
            ),
            ("if a then b end; a && b", false, false, false),
            ("a && b; a and b", true, true, true),
            ("a && b && c; a && (b && c)", false, false, false),
            ("!x; not x", true, true, true),
            ("foo(!x); foo(x.!)", true, true, true),
            ("!(a == b); a != b", false, false, false),
            ("while a; b; end; b while a", true, true, true),
            ("b while a; begin; b; end while a", false, false, false),
            ("until a; b; end; b until a", true, true, true),
            ("until a; b; end; while !a; b; end", false, false, false),
            (
                "for a in xs; f(a); end; for a in xs do f(a) end",
                true,
                true,
                true,
            ),
            ("def f(a); a; end; def f(a) = a", true, true, true),
            ("def self.f(a); a; end; def self.f(a) = a", true, true, true),
            (
                "def f; a; rescue; b; end; def f = a rescue b",
                true,
                true,
                true,
            ),
            ("def f; a; end; def f; (a); end", false, false, false),
            (
                "case x; when 1; a; end; case x; when 1 then a end",
                true,
                true,
                true,
            ),
            (
                "case x; when 1; a; end; case x; when 1; a; else; end",
                true,
                true,
                true,
            ),
            (
                "case x; in [a]; a; end; case x; in a, then a end",
                false,
                false,
                false,
            ),
            (
                "case x; in [a, b]; a; end; case x; in a, b then a end",
                true,
                true,
                true,
            ),
            (
                "case x; in Foo(a) then a end; case x; in Foo[a] then a end",
                true,
                true,
                true,
            ),
            (
                "case x; in {k: 1} then a end; case x; in k: 1 then a end",
                true,
                true,
                true,
            ),
            (
                "case x; in {a:} then 1 end; case x; in {a: a} then 1 end",
                false,
                false,
                false,
            ),
            ("foo { a }; foo do a end", true, true, true),
            ("foo { a; b }; foo { (a; b) }", true, true, true),
            ("foo { |x| a }; foo { |x,| a }", true, true, true),
            ("->{ a }; lambda { a }", true, true, true),
            ("->(a) { a }; lambda { |a| a }", true, true, true),
            ("->{ a }; proc { a }", false, false, false),
            ("->{ _1 }; lambda { _1 }", true, true, true),
            ("foo { a }; foo(&a)", false, false, false),
            (
                "begin; x; rescue; y; else; end; begin; x; rescue; y; end",
                true,
                true,
                true,
            ),
            (
                "begin; x; rescue; y; end; begin; x rescue y; end",
                true,
                true,
                true,
            ),
            ("begin; x; rescue; y; end; x rescue y", false, false, false),
            (
                "begin; x; ensure; end; begin; x; ensure; nil; end",
                false,
                false,
                false,
            ),
            ("[\"#{x; y}\"]; [\"#{(x; y)}\"]", false, false, false),
            ("(a; b); begin; a; b; end", false, false, false),
            ("a.b; a::b", true, true, true),
            ("a.b; a&.b", false, false, false),
            ("a.call(1); a.(1)", true, true, true),
            ("foo(a); foo a", true, true, true),
            ("foo(a); foo((a))", false, false, false),
            ("foo; foo()", true, true, true),
            ("foo; self.foo", false, false, false),
            ("items[0]; items.[](0)", true, true, true),
            ("obj[1] = 2; obj.[]=(1, 2)", true, true, true),
            ("a.b = 1; a.b=(1)", false, false, false),
            ("a + b; a.+(b)", true, true, true),
            ("foo(a: 1); foo({a: 1})", true, true, true),
            ("x += 1; x = x + 1", false, false, false),
            ("a::B; a.B", false, false, false),
            ("x, y = 1, 2; x, y = [1, 2]", true, true, true),
            ("(a, b), = c; ((a, b)) = c", false, false, false),
            ("(a, b), = c; a, b = c", false, false, false),
            ("((a, b)) = c; a, b = c", true, true, true),
            ("(((a, b))) = c; a, b = c", false, false, false),
            ("((a, )) = c; a, = c", true, true, true),
            ("((*a)) = c; *a = c", true, true, true),
            (
                "class A; a; rescue; b; end; class A; a rescue b; end",
                true,
                true,
                true,
            ),
            ("class A < B; end; class A; B; end", false, false, false),
            (
                "module A; a; ensure; b; end; module A; a; b; end",
                false,
                false,
                false,
            ),
            (
                "class << a; b; rescue; c; end; class << a; b rescue c; end",
                true,
                true,
                true,
            ),
            ("a[1] ||= 1; a[1,] ||= 1", true, true, true),
            ("a[1] &&= 1; a[1] ||= 1", false, false, false),
            ("a[1] += 1; a[1,] += 1", true, true, true),
            ("a[1] += 1; a[1] -= 1", false, false, false),
            ("a[1], b = c; a[1,], b = c", true, true, true),
            ("super(a); super(a,)", true, true, true),
            ("super(); super", false, false, false),
            ("foo { |a, **nil| }; foo { |a, ** nil| }", true, true, true),
            (
                "foo { |*a, **b, &c| }; foo { |* a, ** b, & c| }",
                true,
                true,
                true,
            ),
            ("foo { |*a| }; foo { |*| }", false, false, false),
            ("/a/ =~ b; /a/.=~(b)", false, false, false),
            ("{k: 1}; {:k => 1}", true, true, true),
            (r#"{k: 1}; {"k": 1}"#, true, true, true),
            (r#"{k: 1}; {"k" => 1}"#, false, false, false),
            ("{x:}; {x: x}", true, true, true),
            ("{a: 1, b: 2}; {b: 2, a: 1}", false, false, false),
            (r#"%w[a b]; ["a", "b"]"#, true, true, true),
            ("%i[a b]; [:a, :b]", true, true, true),
            ("%w[a b]; %w(a  b)", true, true, true),
            ("-1; - 1", true, true, true),
            ("-1.5; - 1.5", true, true, true),
            ("-1r; - 1r", true, true, true),
            ("-1i; - 1i", true, true, true),
            ("1; 0b1", true, true, true),
            ("1; +1", true, true, true),
            ("1; + 1", false, false, false),
            ("-1; -(1)", false, false, false),
            ("-1; (-1)", false, false, false),
            ("-1; 1.-@", false, false, false),
            ("1; 1.0", false, false, false),
            ("[0.0]; [-0.0]", true, true, false),
            ("[0.0]; [- 0.0]", true, true, false),
            ("[1r]; [1.0r]", true, true, true),
            ("[1i]; [1ri]", true, false, false),
            ("[1i]; [1.0i]", true, false, false),
            ("[0.0i]; [-0.0i]", true, true, false),
            ("[1ri]; [1.0ri]", true, true, true),
            ("-1.abs; - 1.abs", false, false, false),
            ("186657005489253; 142714875718083", false, false, false),
            (
                "1.0414461810403506; 1.0316890681957467",
                false,
                false,
                false,
            ),
            ("9007199254740993i; 9007199254740992.0i", true, false, false),
            (
                "9007199254740994i; 9007199254740992.0i",
                false,
                false,
                false,
            ),
            ("9007199254740993i; 9007199254740992i", false, false, false),
            ("flags(__LINE__); flags(1)", true, true, true),
            ("flags(__LINE__)\nflags(__LINE__)", false, false, false),
            ("__ENCODING__; Encoding::UTF_8", true, true, true),
            ("__ENCODING__; ::Encoding::UTF_8", false, false, false),
            (
                "# coding: ISO-8859-1\nfoo(Encoding::UTF_8); foo(__ENCODING__)",
                true,
                true,
                true,
            ),
            (r#"[__FILE__]; ["test.rb"]"#, true, true, true),
            ("\"a\\nb\"; \"a\nb\"", false, false, false),
            ("\"a\nb\"; 'a\nb'", true, true, true),
            (r#""a"; 'a'"#, true, true, true),
            (r#""a"; ?a"#, true, true, true),
            (r#""a"; %q(a)"#, true, true, true),
            (r#""a"; "\u0061""#, true, true, true),
            (r#""ab"; "a" "b""#, false, false, false),
            ("\"ab\"; \"#{\"ab\"}\"", false, false, false),
            (r#"""; %q()"#, false, false, false),
            ("%q(); %Q()", true, true, true),
            ("\"\"; \"\\\n\"", false, false, false),
            (r#""a#{b}"; %(a#{b})"#, true, true, true),
            (r#""a#{b}"; "a#{(b)}""#, false, false, false),
            ("<<X; \"a\\n\"\na\nX\n", true, true, true),
            ("<<X; <<~X\na\nX\n  a\nX\n", true, true, true),
            ("<<X; \"a\\nb\\n\"\na\nb\nX\n", false, false, false),
            (r#":a; :"a""#, true, true, true),
            (":\"a\nb\"; :\"a\\nb\"", false, false, false),
            ("{\"a\nb\": 1}; {\"a\\nb\": 1}", true, true, true),
            ("`a`; %x(a)", true, true, true),
            (r#"[:""]; [:"\u{}"]"#, false, false, false),
            (r#"{"": 1}; {:"" => 1}"#, false, false, false),
            (r#"{"": 1}; {:"\u{}" => 1}"#, true, true, true),
            ("/a/; %r{a}", true, true, true),
            ("/a/im; /a/mi", true, true, true),
            ("/a/im; /a/iim", true, true, true),
            ("/a#{x}/im; /a#{x}/mi", true, true, true),
            ("/a/; /a/i", false, false, false),
            (r#"/a/; "a""#, false, false, false),
            ("/a\\/b/; %r{a/b}", true, true, true),
            ("if /x/im; y; end; if /x/mi; y; end", true, true, true),
            (
                "if /x#{z}/im; y; end; if %r{x#{z}}mi; y; end",
                true,
                true,
                true,
            ),
            ("# coding: UTF8-MAC\n\"é\"; \"e\u{301}\"", true, true, true),
            (
                "# coding: UTF8-MAC\n\"é\"; \"\\u0065\\u0301\"",
                false,
                false,
                false,
            ),
            (
                "# coding: UTF8-MAC\n/\\e\u{301}/im; /\\é/mi",
                true,
                true,
                true,
            ),
            ("# coding: UTF8-MAC\nae\u{301}; aé", true, true, true),
            (
                "# coding: UTF8-MAC\n->(ae\u{301}) { ae\u{301} }; ->(aé) { aé }",
                true,
                true,
                true,
            ),
        ] {
            let file = SourceFile::new("test.rb".into(), source.into());
            let parsed = crate::parser::parse(source.as_bytes());
            assert_eq!(parsed.errors().count(), 0, "{source}");
            file.record_encoding(&parsed);
            let body = parsed.node().as_program_node().unwrap().statements().body();
            let (a, b) = (body.iter().next().unwrap(), body.iter().nth(1).unwrap());
            assert_eq!(same_ast(&a, &b, &file), value, "==: {source}");
            assert_eq!(
                fingerprint_for_duplicate(&a, &file) == fingerprint_for_duplicate(&b, &file),
                hash,
                "eql?: {source}"
            );
            assert_eq!(
                fingerprint_for_require(&a, &file, None)
                    == fingerprint_for_require(&b, &file, None),
                text,
                "to_s: {source}"
            );
        }
    }

    #[test]
    fn gemspec_shorthand_symbols_do_not_inherit_local_span_projection() {
        struct Spans(std::collections::HashSet<(usize, usize)>);
        impl<'pr> NodeVisitor<'pr> for Spans {
            fn enter(&mut self, node: Node<'pr>) {
                let loc = node.location();
                self.0.insert((loc.start_offset(), loc.end_offset()));
            }
            fn leave(&mut self) {}
        }
        let source = "x=0; {x:}; {x: x}; {x: x()}; {y: x}";
        let file = SourceFile::new("test.rb".into(), source.into());
        let parsed = ruby_prism::parse(source.as_bytes());
        assert_eq!(parsed.errors().count(), 0);
        let nodes: Vec<_> = parsed
            .node()
            .as_program_node()
            .unwrap()
            .statements()
            .body()
            .iter()
            .skip(1)
            .collect();
        let mut spans = Spans(Default::default());
        walk(&mut spans, &parsed.node());
        let old: Vec<_> = nodes
            .iter()
            .map(|n| fingerprint_for_duplicate(n, &file))
            .collect();
        assert_eq!(old[0], old[1]);
        let keys: Vec<_> = nodes
            .iter()
            .map(|n| fingerprint_for_gemspec_key(n, &file, Some(&spans.0)))
            .collect();
        assert_eq!(keys[0], keys[1]);
        assert_ne!(keys[0], keys[2]);
        assert_ne!(keys[0], keys[3]);
        assert_eq!(
            old,
            nodes
                .iter()
                .map(|n| fingerprint_for_duplicate(n, &file))
                .collect::<Vec<_>>()
        );
    }
    #[test]
    fn an_it_read_as_a_local_equals_one() {
        struct Keys<'pr> {
            arrays: Vec<Node<'pr>>,
            spans: std::collections::HashSet<(usize, usize)>,
        }
        impl<'pr> NodeVisitor<'pr> for Keys<'pr> {
            fn enter(&mut self, node: Node<'pr>) {
                let loc = node.location();
                self.spans.insert((loc.start_offset(), loc.end_offset()));
                if node.as_array_node().is_some() {
                    self.arrays.push(node);
                }
            }
            fn leave(&mut self) {}
        }
        let source = "each { [it] }\nit = 1\n[it]\n[it()]\n";
        let file = SourceFile::new("test.rb".into(), source.into());
        let parsed = ruby_prism::parse(source.as_bytes());
        assert_eq!(parsed.errors().count(), 0);
        let mut keys = Keys {
            arrays: vec![],
            spans: Default::default(),
        };
        walk(&mut keys, &parsed.node());
        assert_eq!(keys.arrays.len(), 3);
        let projected: Vec<_> = keys
            .arrays
            .iter()
            .map(|node| fingerprint_for_gemspec_key(node, &file, Some(&keys.spans)))
            .collect();
        assert_eq!(projected[0], projected[1]);
        assert_ne!(projected[0], projected[2]);
    }

    #[test]
    fn equal_structures_ignore_layout() {
        assert!(same("a.x(arg)\na.x(arg)\n"));
        assert!(same("a + b\na+b\n"));
        assert!(same("foo(a, b)\nfoo a,b\n"));
        assert!(same("foo()\nfoo\n"));
        assert!(same("x && y\nx  &&  y\n"));
        assert!(same("[1,\n 2]\n[1, 2]\n"));
    }

    /// Whether two programs parse to equal trees, grouping aside.
    fn same_ignoring_grouping(a: &str, b: &str) -> bool {
        let first = ruby_prism::parse(a.as_bytes());
        let second = ruby_prism::parse(b.as_bytes());
        assert_eq!(first.errors().count(), 0, "{a:?} must parse");
        assert_eq!(second.errors().count(), 0, "{b:?} must parse");
        fingerprint_ignoring_grouping(&first.node(), a.as_bytes())
            == fingerprint_ignoring_grouping(&second.node(), b.as_bytes())
    }

    #[test]
    fn grouping_parentheses_are_transparent_when_ignoring_grouping() {
        for (a, b) in [
            ("(x)\n", "x\n"),
            ("foo((1))\n", "foo(1)\n"),
            ("foo (x)\n", "foo x\n"),
            ("(x).y(z)\n", "x.y(z)\n"),
            ("foo (x).y\n", "foo x.y\n"),
            ("[(1)]\n", "[1]\n"),
            ("\"#{(foo)}\"\n", "\"#{foo}\"\n"),
            ("def f\n  (a; b)\nend\n", "def f\n  a; b\nend\n"),
            ("x\n(a; b)\n", "x\na; b\n"),
            ("2**(-2)\n", "2**-2\n"),
            ("((x))\n", "x\n"),
            ("(__LINE__)\n", "__LINE__\n"),
        ] {
            assert!(same_ignoring_grouping(a, b), "{a:?} vs {b:?}");
        }
    }

    #[test]
    fn heredoc_bodies_are_not_own_text_when_ignoring_grouping() {
        for (a, b) in [
            ("x = (<<~A\n  a\nA\n)\n", "x = <<~A\n  a\nA\n"),
            ("x = (<<~A\n  a #{b}\nA\n)\n", "x = <<~A\n  a #{b}\nA\n"),
            ("x = (foo(<<~A)\n  a\nA\n)\n", "x = foo(<<~A)\n  a\nA\n"),
            ("x = (<<~`A`\n  a\nA\n)\n", "x = <<~`A`\n  a\nA\n"),
        ] {
            assert!(same_ignoring_grouping(a, b), "{a:?} vs {b:?}");
        }
        assert!(!same_ignoring_grouping(
            "x = (<<~A\n  a\nA\n)\n",
            "x = <<~A\n  b\nA\n"
        ));
    }

    #[test]
    fn same_operator_chains_are_flattened_when_ignoring_grouping() {
        assert!(same_ignoring_grouping("a && (b && c)\n", "a && b && c\n"));
        assert!(same_ignoring_grouping("(a && b) && c\n", "a && b && c\n"));
        assert!(same_ignoring_grouping(
            "a || (b || c) || d\n",
            "a || b || c || d\n"
        ));
        assert!(same_ignoring_grouping("x && (y and z)\n", "x && y and z\n"));
    }

    #[test]
    fn regrouping_that_changes_the_tree_is_seen() {
        for (a, b) in [
            ("(a || b) && c\n", "a || b && c\n"),
            ("a && (b || c)\n", "a && b || c\n"),
            ("(a + b) * c\n", "a + b * c\n"),
            ("-(1)\n", "-1\n"),
            ("(-2)**2\n", "-2**2\n"),
            ("-(1.foo)\n", "-1.foo\n"),
            ("x = (a; b)\n", "x = a; b\n"),
            ("(a; b).c\n", "a; b.c\n"),
            ("x = (a and b)\n", "x = a and b\n"),
            ("(\n__LINE__)\n", "__LINE__\n"),
            ("(x)\n", "y\n"),
            ("a && b\n", "a || b\n"),
        ] {
            assert!(!same_ignoring_grouping(a, b), "{a:?} vs {b:?}");
        }
    }

    #[test]
    fn plain_fingerprints_keep_grouping() {
        assert!(!same("(x)\nx\n"));
        assert!(!same("a && (b && c)\na && b && c\n"));
    }

    #[test]
    fn implicit_block_parameters_and_comments_are_layout() {
        assert!(same("foo {  it }\nfoo { it }\n"));
        assert!(same("foo {_1 * 2}\nfoo { _1 * 2 }\n"));
        assert!(same("-> () { x }\n-> { x }\n"));
        assert!(same("foo { || x }\nfoo { x }\n"));
        assert!(same("(qux # one\n)\n(qux # two\n)\n"));
        assert!(same("[a, # one\n b]\n[a, b]\n"));
    }

    #[test]
    fn interpolation_and_block_parameters_still_differ() {
        assert!(!same("\"#{a}\"\n\"#{b}\"\n"));
        assert!(!same("\"#@a\"\n\"#@b\"\n"));
        assert!(!same("foo { |a| a }\nfoo { |b| b }\n"));
        assert!(!same("foo { _1 }\nfoo { _2 }\n"));
        assert!(!same("foo { |;x| 1 }\nfoo { 1 }\n"));
        assert!(!same("[\"#\", a]\n[\"\", a]\n"));
    }

    #[test]
    fn literal_spellings_compare_by_value() {
        assert!(same("'a'\n\"a\"\n"));
        assert!(same(":a\n:\"a\"\n"));
        assert!(same("1.0\n1.00\n"));
        assert!(same("0x10\n16\n"));
        assert!(same("/./\n%r{.}\n"));
    }

    #[test]
    fn spellings_rubocop_does_not_keep_are_normalized() {
        assert!(same("a && b\na and b\n"));
        assert!(same("(a or b)\n(a || b)\n"));
        assert!(same("!a\nnot a\n"));
        assert!(same("!a\nnot(a)\n"));
        assert!(same("a.b\na::b\n"));
        assert!(same("a.b(1)\na::b 1\n"));
        assert!(same("{ a: 1 }\n{ :a => 1 }\n"));
        assert!(same("foo(a: 1)\nfoo({ a: 1 })\n"));
        assert!(same("foo(:a => 1, b: 2)\nfoo({ a: 1, :b => 2 })\n"));
        assert!(same("a.b { 1 }\na.b do 1 end\n"));
        assert!(same("foo { |x| x }\nfoo do |x| x end\n"));
        assert!(same("-> { a }\n-> do a end\n"));
        assert!(same("%w[a b]\n['a', 'b']\n"));
        assert!(same("%w[a b]\n%w(a b)\n"));
        assert!(same("%i[a b]\n[:a, :b]\n"));
        assert!(same("[1, 2,]\n[1, 2]\n"));
    }

    #[test]
    fn implicit_keyword_value_wrappers_are_transparent() {
        for source in [
            "foo(x:)\nfoo(x: x)\n",
            "foo(x: x)\nfoo(x:)\n",
            "foo { |x| bar(x:) }\nfoo { |x| bar(x: x) }\n",
            "{ X: }\n{ X: X }\n",
            "{ x:, y: }\n{ x: x, y: y }\n",
        ] {
            assert!(same(source), "{source}");
        }
        for source in [
            "foo(x:)\nfoo(x: y)\n",
            "{ x: }\n{ y: x }\n",
            "foo { |x| bar(x:) }\nfoo { |y| bar(x: x) }\n",
        ] {
            assert!(!same(source), "{source}");
        }
        assert!(same_ignoring_grouping("foo(x:)\n", "foo(x: x)\n"));
    }

    #[test]
    fn normalized_spellings_keep_structure() {
        assert!(!same("a && b\na || b\n"));
        assert!(!same("a and b\na or b\n"));
        assert!(!same("!a\n-a\n"));
        assert!(!same("!a\na\n"));
        assert!(!same("a::b\na&.b\n"));
        assert!(!same("a::b\na::B\n"));
        assert!(!same("{ a: 1 }\n{ a: 2 }\n"));
        assert!(!same("{ a: 1 }\n{ 'a' => 1 }\n"));
        assert!(!same("foo(a: 1)\nfoo(**{ a: 1 })\n"));
        assert!(!same("foo(a: 1)\nfoo([a: 1])\n"));
        assert!(!same("[1, 2]\n%w[1 2]\n"));
        assert!(!same("[[1], 2]\n[1, [2]]\n"));
        assert!(!same("[a, *b]\n[a, b]\n"));
        assert!(!same("{ a: 1, b: 2 }\n{ a: 1 }\n"));
        assert!(!same("a.b { 1 }\na.b { 2 }\n"));
        assert!(!same("a.b { 1 }\na.b\n"));
        assert!(!same("foo { |x| x }\nfoo { |y| y }\n"));
    }

    #[test]
    fn typed_children_are_fingerprinted_like_other_nodes() {
        // ruby-prism visits these as typed children, without its enter hook.
        // `super`'s block: `do…end` and `{…}`, `||` and no parameters.
        assert!(same("super { x }\nsuper do x end\n"));
        assert!(same("super { || x }\nsuper { x }\n"));
        assert!(!same("super { x }\nsuper { y }\n"));
        // Statements, arguments and `rescue`/`else`/`ensure` clauses.
        assert!(same(
            "begin; a; rescue; b; else; c; ensure; d; end\nbegin\n  a\nrescue\n  b\nelse\n  c\nensure\n  d\nend\n"
        ));
        assert!(!same(
            "begin; a; b; rescue; end\nbegin; a; rescue; b; end\n"
        ));
        assert!(!same(
            "begin; a; rescue; b; end\nbegin; a; ensure; b; end\n"
        ));
        assert!(same("super 1, 2\nsuper(1, 2)\n"));
        assert!(same("a[1, 2] += 3\na[1,2] += 3\n"));
        // Parameters, pattern captures, constant path targets.
        assert!(same("def m(a, &b); end\ndef m a, &b\nend\n"));
        assert!(!same("def m(&b); end\ndef m(&c); end\n"));
        assert!(!same(
            "case x; in Integer => n; end\ncase x; in Integer => m; end\n"
        ));
        assert!(!same("A::B ||= 1\nA::C ||= 1\n"));
        assert!(!same("a[1] += 2\na[2] += 2\n"));
    }

    #[test]
    fn every_node_of_the_full_tree_is_fingerprinted() {
        use crate::cops::testing::{FULL_TREE, preorder_kinds};
        let result = ruby_prism::parse(FULL_TREE.as_bytes());
        let Fingerprint(tokens, _) = fingerprint(&result.node());
        let opened = tokens
            .iter()
            .filter(|token| matches!(token, Token::Open(_)))
            .count();
        let closed = tokens
            .iter()
            .filter(|token| matches!(token, Token::Close(_)))
            .count();
        let leaves = tokens
            .iter()
            .filter(|token| matches!(token, Token::Leaf(..)))
            .count();
        assert_eq!(opened, closed);
        let kinds = preorder_kinds(FULL_TREE);
        // Implicit keyword-value wrappers deliberately emit no token.
        let implicit = kinds.iter().filter(|kind| *kind == "ImplicitNode").count();
        assert!(implicit > 0);
        assert_eq!(opened + leaves, kinds.len() - implicit);
    }

    #[test]
    fn different_structures_differ() {
        assert!(!same("a + b\na - b\n"));
        assert!(!same("a.b\na&.b\n"));
        assert!(!same("1\n1.0\n"));
        assert!(!same("'a'\n:a\n"));
        assert!(!same("foo(a)\nfoo(b)\n"));
        assert!(!same("foo(a, b)\nfoo(a, [b])\n"));
        assert!(!same("foo(bar(a), b)\nfoo(bar(a, b))\n"));
        assert!(!same("/a/i\n/a/\n"));
        assert!(!same("/(a)/\n/a/\n"));
        assert!(!same("\"(\"\n\")\"\n"));
        assert!(!same("x\n(x)\n"));
        assert!(!same("a && b && c\na && b\n"));
        assert!(!same("__LINE__\n__LINE__\n"));
    }

    #[test]
    fn variables_and_calls_differ() {
        // `x` is a local variable read in the second statement only.
        let result = ruby_prism::parse(b"x = 1\nx\n");
        let program = result.node();
        let read = program.as_program_node().unwrap().statements().body();
        let read = read.iter().nth(1).unwrap();
        let call_result = ruby_prism::parse(b"x\n");
        let call_program = call_result.node();
        let call = call_program.as_program_node().unwrap().statements().body();
        let call = call.iter().next().unwrap();
        assert!(!same_node(&read, &call));
    }

    fn recursive_literal(source: &str) -> bool {
        let result = ruby_prism::parse(source.as_bytes());
        let program = result.node();
        let statements = program.as_program_node().unwrap().statements().body();
        is_recursive_basic_literal(&statements.iter().next().unwrap())
    }

    #[test]
    fn recursive_basic_literals() {
        for source in [
            "!true",
            "1.==(2)",
            "[1.==(2)]",
            "\"#{2}\"",
            "(1)",
            "(false && true)",
            "(false <=> true)",
            "(false or true)",
            "[1, 2, 3]",
            "{ :a => 1, :b => 2 }",
            "{ a: 1, b: 2 }",
            "/./",
            "%r{abx}ixo",
            "1.0",
            "1",
            "false",
            "nil",
            "'str'",
            "(42..)",
        ] {
            assert!(recursive_literal(source), "{source} is a literal");
        }
    }

    #[test]
    fn non_literals() {
        for source in [
            "\"#{some_method_call}\"",
            "(x && false)",
            "(x == false)",
            "(x or false)",
            "[some_method_call]",
            "1&.==(2)",
            "[1&.==(2)]",
            "{ a: [1&.==(2)] }",
            "1.==(2&.==(3))",
            "1&.==(2).==(false)",
            "{ :sym => some_method_call }",
            "{ some_method_call => :sym }",
            "/.#{some_method_call}/",
            "%r{abx#{foo}}ixo",
            "some_method_call",
            "some_method_call(x, y)",
            "1 + 1",
            "Foo",
            "[*a]",
        ] {
            assert!(!recursive_literal(source), "{source} is not a literal");
        }
    }

    #[test]
    fn basic_literals_exclude_composites() {
        let basic = |source: &str| {
            let result = ruby_prism::parse(source.as_bytes());
            let program = result.node();
            let statements = program.as_program_node().unwrap().statements().body();
            is_basic_literal(&statements.iter().next().unwrap())
        };
        for source in [
            "1", "1.0", "1r", "1i", "'a'", ":a", "nil", "true", "__FILE__",
        ] {
            assert!(basic(source), "{source} is a basic literal");
        }
        for source in [
            "\"#{a}\"",
            "`a`",
            ":\"#{a}\"",
            "[1]",
            "{}",
            "1..2",
            "/a/",
            "a",
        ] {
            assert!(!basic(source), "{source} is not a basic literal");
        }
    }

    #[test]
    fn operator_methods() {
        for name in ["-@", "!", "[]", "[]=", "==", "<=>", "**", "`"] {
            assert!(is_operator_method(name.as_bytes()), "{name} is an operator");
        }
        for name in ["foo", "foo=", "call", "<<~"] {
            assert!(
                !is_operator_method(name.as_bytes()),
                "{name} is not an operator"
            );
        }
    }

    #[test]
    fn const_names() {
        let names: Vec<Option<String>> = ["Foo", "Foo::Bar", "::Foo", "foo"]
            .iter()
            .map(|source| {
                let result = ruby_prism::parse(source.as_bytes());
                let program = result.node();
                let statements = program.as_program_node().unwrap().statements().body();
                const_name(&statements.iter().next().unwrap())
            })
            .collect();
        assert_eq!(
            names,
            vec![
                Some("Foo".to_string()),
                Some("Foo::Bar".to_string()),
                Some("Foo".to_string()),
                None
            ]
        );
    }

    #[test]
    fn call_arguments_end_with_a_block_argument() {
        let kinds: Vec<Vec<String>> = ["foo(a, *b, k: 1, &c)", "foo(a) { }", "foo", "foo(&c)"]
            .iter()
            .map(|source| {
                let result = ruby_prism::parse(source.as_bytes());
                let program = result.node();
                let statements = program.as_program_node().unwrap().statements().body();
                let call = statements.iter().next().unwrap().as_call_node().unwrap();
                call_arguments(&call)
                    .iter()
                    .map(|argument| {
                        let dump = format!("{argument:?}");
                        dump[..dump.find('(').unwrap_or(dump.len())].to_string()
                    })
                    .collect()
            })
            .collect();
        assert_eq!(
            kinds,
            [
                vec![
                    "CallNode",
                    "SplatNode",
                    "KeywordHashNode",
                    "BlockArgumentNode"
                ],
                vec!["CallNode"],
                vec![],
                vec!["BlockArgumentNode"],
            ]
        );
    }

    /// `- 1` is a number for the cops, as for RuboCop: offense counts and
    /// corrected texts are RuboCop's.
    #[test]
    fn a_number_after_a_spaced_minus_is_a_literal() {
        let registry = crate::cops::Registry::new();
        for (name, source, count, corrected) in [
            (
                "Lint/RedundantSplatExpansion",
                "a = *- 1\n",
                1,
                "a = [- 1]\n",
            ),
            (
                "Lint/ArrayLiteralInRegexp",
                "/#{[1, - 2]}/\n",
                1,
                "/(?:1|\\-2)/\n",
            ),
            (
                "Lint/DeprecatedOpenSSLConstant",
                "OpenSSL::Digest::SHA256.digest(- 1)\n",
                1,
                "OpenSSL::Digest.digest('SHA256', - 1)\n",
            ),
            (
                "Lint/UnmodifiedReduceAccumulator",
                "x.reduce { |a, e| e * - 1 }\n",
                1,
                "x.reduce { |a, e| e * - 1 }\n",
            ),
            (
                "Layout/SpaceAroundOperators",
                "- 1 / 48r\n",
                0,
                "- 1 / 48r\n",
            ),
            (
                "Style/AccessorGrouping",
                "class A\n  attr_reader :a\n  - 1\n  attr_reader :b\nend\n",
                2,
                "class A\n  attr_reader :a, :b\n  - 1\nend\n",
            ),
            (
                "Style/ArrayIntersect",
                "(a & b).size > - 0\n",
                1,
                "a.intersect?(b)\n",
            ),
            (
                "Style/CaseEquality",
                "Array === - 1\n",
                1,
                "- 1.is_a?(Array)\n",
            ),
            (
                "Style/EvalWithLocation",
                "eval 'a', b, __FILE__, - 1\n",
                1,
                "eval 'a', b, __FILE__, __LINE__\n",
            ),
            (
                "Style/For",
                "for i in - 1 do\n  p i\nend\n",
                1,
                "- 1.each do |i|\n  p i\nend\n",
            ),
            (
                "Style/FormatString",
                "'%d' % - 1\n",
                1,
                "format('%d', - 1)\n",
            ),
            ("Style/NilComparison", "- 1 == nil\n", 1, "- 1.nil?\n"),
            ("Style/NonNilCheck", "- 1 != nil\n", 1, "!- 1.nil?\n"),
            (
                "Style/RedundantException",
                "raise RuntimeError, - 1\n",
                1,
                "raise - 1.to_s\n",
            ),
            ("Style/RedundantFormat", "format('%d', - 1)\n", 1, "'-1'\n"),
            (
                "Style/RedundantFreeze",
                "- 1.freeze\n(- 1).freeze\n",
                2,
                "- 1\n(- 1)\n",
            ),
            (
                "Style/UnpackFirst",
                "'a'.unpack('b')[- 0]\n",
                1,
                "'a'.unpack1('b')\n",
            ),
        ] {
            let cop = registry.cops().iter().find(|c| c.name() == name).unwrap();
            let offenses = crate::cops::testing::correction_offenses(&**cop, source);
            assert_eq!(offenses.len(), count, "{name}");
            let fixed = crate::cops::testing::fix_until_stable(&**cop, source);
            assert_eq!(fixed, corrected, "{name}");
        }
    }
}

#[cfg(test)]
mod folding_tests {
    use super::*;

    fn folded(source: &str) -> Fingerprint<'static> {
        let parsed = crate::parser::parse(source.as_bytes());
        assert_eq!(parsed.errors().count(), 0, "{source}");
        fingerprint_folding_strings(&parsed.node(), source.as_bytes()).into_owned()
    }

    #[test]
    fn string_concatenations_fold_to_one_canonical_string() {
        for (a, b) in [
            ("x('a' \\\n  'b')", "x('ab')"),
            ("x(\"a\" \\\n  'b')", "x(\"a\" + 'b')"),
            ("x('a' \\\n  \"b\")", "x('a' + \"b\")"),
            ("x(\"#{y}a\" \\\n 'b')", "x(\"#{y}ab\")"),
            ("x('a' + \"#{y}\" + 'b')", "x(\"a#{y}b\")"),
            ("x(\"a\".+('b'))", "x('ab')"),
            ("x(\"a\" \"b\" \"c\")", "x(\"abc\")"),
        ] {
            assert_eq!(folded(a), folded(b), "{a} / {b}");
        }
    }

    #[test]
    fn other_trees_stay_distinct() {
        for (a, b) in [
            ("x('a' + b)", "x('ab')"),
            ("x('a' - 'b')", "x('ab')"),
            ("x('a', 'b')", "x('ab')"),
            ("x(:a)", "x('a')"),
            ("x(`a`)", "x('a')"),
            ("x(\"#{y}\")", "x(y)"),
            ("x('a' + 'b')", "x('ba')"),
            ("x(a + 'b')", "x(a + 'c')"),
            ("x(1 + 2)", "x(3)"),
        ] {
            assert_ne!(folded(a), folded(b), "{a} / {b}");
        }
        // Without strings, the plain fingerprint is unchanged.
        for source in ["foo(1, bar(2)) { |x| x + 1 }", "a = b.c&.d(*e, **f)"] {
            let parsed = crate::parser::parse(source.as_bytes());
            assert_eq!(
                fingerprint_folding_strings(&parsed.node(), source.as_bytes()),
                fingerprint(&parsed.node())
            );
        }
    }
}
