//! A `.rubocop.yml` as RuboCop sees it.
//!
//! RuboCop's `ConfigLoader.load_yaml_configuration` parses the file with
//! Psych, warns about duplicate keys on the way (`YAMLDuplicationChecker`),
//! and turns the first document into Ruby objects with
//! `Psych::Visitors::ToRuby` and a class loader that permits only `Regexp`
//! and `Symbol`. This module does the same on `yaml-rust2`'s event parser:
//! it builds Psych's node tree, checks it for duplicate keys, then revives it
//! as Ruby 3.4's Psych 5.2 does, with `ScalarScanner#tokenize`'s scalar
//! resolution, tags, aliases and `<<` merge keys.
//!
//! RuboCop runs the file through ERB first; that is for the caller. Syntax
//! errors are `yaml-rust2`'s, in Psych's form; where libyaml takes or
//! rejects what `yaml-rust2` does not, this module follows libyaml in the
//! cases it knows of.

use std::collections::HashMap;

use anyhow::{Result, anyhow, bail};
use yaml_rust2::{
    parser::{Event, MarkedEventReceiver, Parser, Tag},
    scanner::{Marker, Scanner, TScalarStyle, Token, TokenType},
};

/// A value as Psych revives it.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Null,
    Bool(bool),
    /// An `Integer`; one beyond `i64` is a `Float` instead.
    Int(i64),
    Float(f64),
    Str(String),
    Sym(String),
    /// `!ruby/regexp /source/options`, the options among `m`, `i`, `x` and
    /// `n`, in that order. The source is not checked.
    Regexp {
        source: String,
        options: String,
    },
    Seq(Vec<Node>),
    /// A `Hash`, in insertion order, its keys distinct as Ruby's `eql?`
    /// sees them.
    Map(Vec<(Node, Node)>),
}

impl Node {
    pub fn is_null(&self) -> bool {
        matches!(self, Node::Null)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Node::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Node::Str(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_seq(&self) -> Option<&[Node]> {
        match self {
            Node::Seq(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&[(Node, Node)]> {
        match self {
            Node::Map(pairs) => Some(pairs),
            _ => None,
        }
    }

    /// The value of a mapping under the string key `key`.
    pub fn get(&self, key: &str) -> Option<&Node> {
        self.as_map()?
            .iter()
            .find(|(k, _)| k.as_str() == Some(key))
            .map(|(_, value)| value)
    }
}

/// A loaded file.
#[derive(Debug)]
pub struct Loaded {
    /// The first document; `Null` when the file has none.
    pub root: Node,
    /// RuboCop's warnings about duplicate keys, in its words, in any
    /// document.
    pub warnings: Vec<String>,
}

/// Load `text`, named `display_path` in warnings and errors, as RuboCop
/// does. An error is Psych's message after the path, such as
/// `.rubocop.yml: Tried to load unspecified class: Date`, or for invalid
/// YAML one in the form of Psych's `SyntaxError`,
/// `(.rubocop.yml): problem at line 2 column 1`. The warnings found before
/// an error, which RuboCop prints, are lost with it.
pub fn load(text: &str, display_path: &str) -> Result<Loaded> {
    // libyaml skips a byte order mark; yaml-rust2 does not.
    let mut text = text.strip_prefix('\u{feff}').unwrap_or(text).to_owned();
    // yaml-rust2 fails on two things that libyaml takes: an alias to an
    // anchor not seen yet, which Psych fails on only when it revives it, as
    // it never does after the first document; and a plain `-` before one of
    // `,[]{}`. Each becomes a plain scalar of as many `x`s, noted by its
    // position, and the text is parsed again.
    let mut patches = HashMap::new();
    let syntax_error = |mark: &Marker, problem: &str| -> anyhow::Error {
        anyhow!(
            "({display_path}): {problem} at line {} column {}",
            mark.line(),
            mark.col() + 1
        )
    };
    loop {
        let prescan = prescan(&text);
        let mut builder = Builder {
            path: display_path,
            patches: &patches,
            starts: &prescan.starts,
            stop: prescan.error.as_ref().map(|(mark, _)| mark.index()),
            stopped: false,
            open: Vec::new(),
            documents: 0,
            first: None,
            warnings: Vec::new(),
            error: None,
        };
        let parsed = Parser::new_from_str(&text).load(&mut builder, true);
        if let Some(message) = builder.error {
            bail!("{display_path}: {message}");
        }
        if let Err(error) = parsed
            && builder
                .stop
                .is_none_or(|stop| error.marker().index() < stop)
        {
            let index = error.marker().index();
            let patch = match error.info() {
                UNKNOWN_ANCHOR => mask_alias(&mut text, index).map(Patch::Alias),
                LONE_DASH => mask_dash(&mut text, index).then_some(Patch::Dash),
                _ => None,
            };
            if let Some(patch) = patch {
                patches.insert(index, patch);
                continue;
            }
            return Err(syntax_error(error.marker(), error.info()));
        }
        if let Some((mark, problem)) = &prescan.error {
            return Err(syntax_error(mark, problem));
        }
        let root = match &builder.first {
            Some(tree) => Reviver::default()
                .accept(tree)
                .map_err(|message| anyhow!("{display_path}: {message}"))?,
            None => Node::Null,
        };
        return Ok(Loaded {
            root,
            warnings: builder.warnings,
        });
    }
}

const UNKNOWN_ANCHOR: &str = "while parsing node, found unknown anchor";
const LONE_DASH: &str = "plain scalar cannot start with '-' followed by ,[]{}";

/// What a plain scalar of `x`s stands for.
enum Patch {
    /// An alias to the anchor of this name, not seen yet.
    Alias(String),
    /// A `-`.
    Dash,
}

/// Replace the `-` at character `index` of `text` with an `x`.
fn mask_dash(text: &mut String, index: usize) -> bool {
    let Some((start, '-')) = text.char_indices().nth(index) else {
        return false;
    };
    text.replace_range(start..=start, "x");
    true
}

/// Replace the alias at character `index` of `text` with as many `x`s, and
/// give its name.
fn mask_alias(text: &mut String, index: usize) -> Option<String> {
    let (start, _) = text.char_indices().nth(index)?;
    let name: String = text[start..]
        .strip_prefix('*')?
        .chars()
        .take_while(|&c| {
            !matches!(
                c,
                ' ' | '\t' | '\r' | '\n' | '\u{feff}' | '\0' | ',' | '[' | ']' | '{' | '}'
            )
        })
        .collect();
    let end = start + 1 + name.len();
    let mask = "x".repeat(1 + name.chars().count());
    text.replace_range(start..end, &mask);
    Some(name)
}

/// What libyaml makes of the tokens and yaml-rust2's parser does not.
#[derive(Default)]
struct Prescan {
    /// The line where a scalar starts, by the index of its token, when that
    /// is an earlier line: that of its anchor or tag, or of its block
    /// indicator, where yaml-rust2 marks the content.
    starts: HashMap<usize, usize>,
    /// The first token that libyaml rejects, and why: a `...` before any
    /// document, anything but a document start or a directive after a
    /// `...`, or a mapping value without a key.
    error: Option<(Marker, &'static str)>,
}

fn prescan(text: &str) -> Prescan {
    let chars: Vec<char> = text.chars().collect();
    let mut prescan = Prescan::default();
    let mut started = false;
    let mut after_end = false;
    // For each open collection, whether it is a mapping, and whether a key
    // came since it opened or since its last value or entry.
    let mut open: Vec<(bool, bool)> = Vec::new();
    // Where the anchor or the tag of the next node is.
    let mut properties: Option<Marker> = None;
    for Token(mark, token) in Scanner::new(text.chars()) {
        let mut problem = None;
        match &token {
            TokenType::StreamStart(_) => {}
            TokenType::DocumentEnd if !started => {
                problem = Some("did not find expected node content")
            }
            TokenType::DocumentEnd => after_end = true,
            TokenType::StreamEnd
            | TokenType::DocumentStart
            | TokenType::VersionDirective(..)
            | TokenType::TagDirective(..) => {
                after_end = false;
                started = true;
            }
            _ if after_end => problem = Some("did not find expected <document start>"),
            TokenType::BlockMappingStart | TokenType::FlowMappingStart => open.push((true, false)),
            TokenType::BlockSequenceStart | TokenType::FlowSequenceStart => {
                open.push((false, false));
            }
            TokenType::BlockEnd | TokenType::FlowMappingEnd | TokenType::FlowSequenceEnd => {
                open.pop();
            }
            TokenType::Key | TokenType::FlowEntry => {
                if let Some((_, keyed)) = open.last_mut() {
                    *keyed = matches!(token, TokenType::Key);
                }
            }
            TokenType::Value => {
                if let Some((true, keyed)) = open.last_mut() {
                    if !*keyed {
                        problem = Some("did not find expected key");
                    }
                    *keyed = false;
                }
            }
            TokenType::Anchor(_) | TokenType::Tag(..) => {
                properties.get_or_insert(mark);
            }
            TokenType::Scalar(style, _) => {
                let line = match properties {
                    Some(start) => start.line(),
                    None if matches!(style, TScalarStyle::Literal | TScalarStyle::Folded) => {
                        let before = &chars[..mark.index().min(chars.len())];
                        let blank = before
                            .iter()
                            .rev()
                            .take_while(|c| matches!(c, ' ' | '\t' | '\r' | '\n'));
                        mark.line() - blank.filter(|c| **c == '\n').count()
                    }
                    None => mark.line(),
                };
                if line != mark.line() {
                    prescan.starts.insert(mark.index(), line);
                }
            }
            _ => {}
        }
        if !matches!(token, TokenType::Anchor(_) | TokenType::Tag(..)) {
            properties = None;
        }
        if !matches!(token, TokenType::StreamStart(_) | TokenType::DocumentEnd) {
            started = true;
        }
        if let Some(problem) = problem {
            prescan.error = Some((mark, problem));
            break;
        }
    }
    prescan
}

/// A node of Psych's tree.
#[derive(Debug)]
enum Tree {
    Scalar {
        value: String,
        tag: Option<String>,
        /// libyaml's `quoted_implicit`: quoted or a block scalar, untagged.
        quoted: bool,
        anchor: usize,
        line: usize,
    },
    Seq {
        tag: Option<String>,
        anchor: usize,
        children: Vec<Tree>,
    },
    /// Keys and values alternate.
    Map {
        tag: Option<String>,
        anchor: usize,
        children: Vec<Tree>,
    },
    Alias(usize),
    UnknownAlias(String),
}

/// Builds Psych's tree from the events, and checks each mapping for
/// duplicate keys as `YAMLDuplicationChecker` does when it ends.
struct Builder<'a> {
    path: &'a str,
    patches: &'a HashMap<usize, Patch>,
    starts: &'a HashMap<usize, usize>,
    /// The index where libyaml stops with a syntax error.
    stop: Option<usize>,
    stopped: bool,
    open: Vec<Tree>,
    documents: usize,
    first: Option<Tree>,
    warnings: Vec<String>,
    /// The checker's `NoMethodError` on a key that is not a scalar. It ends
    /// the parse.
    error: Option<String>,
}

impl Builder<'_> {
    fn add(&mut self, node: Tree) {
        match self.open.last_mut() {
            Some(Tree::Seq { children, .. } | Tree::Map { children, .. }) => children.push(node),
            _ if self.documents == 1 => self.first = Some(node),
            _ => {}
        }
    }

    fn check_duplicates(&mut self, children: &[Tree]) {
        let mut seen: HashMap<&str, usize> = HashMap::new();
        for key in children.iter().step_by(2) {
            let Tree::Scalar { value, line, .. } = key else {
                let class = match key {
                    Tree::Seq { .. } => "Sequence",
                    Tree::Map { .. } => "Mapping",
                    _ => "Alias",
                };
                self.error = Some(format!(
                    "undefined method 'value' for an instance of Psych::Nodes::{class}"
                ));
                return;
            };
            if let Some(previous) = seen.insert(value, *line) {
                self.warnings.push(format!(
                    "{}:{previous}: `{value}` is concealed by line {line}",
                    self.path
                ));
            }
        }
    }
}

fn full_tag(tag: Option<Tag>) -> Option<String> {
    tag.map(|tag| tag.handle + &tag.suffix)
}

impl MarkedEventReceiver for Builder<'_> {
    fn on_event(&mut self, event: Event, mark: Marker) {
        self.stopped |= self.stop.is_some_and(|stop| mark.index() >= stop);
        if self.stopped || self.error.is_some() {
            return;
        }
        match event {
            Event::DocumentStart => self.documents += 1,
            Event::Scalar(value, style, anchor, tag) => {
                let patch = self
                    .patches
                    .get(&mark.index())
                    .filter(|_| style == TScalarStyle::Plain);
                let node = match patch {
                    Some(Patch::Alias(name)) => Tree::UnknownAlias(name.clone()),
                    _ => Tree::Scalar {
                        quoted: tag.is_none() && style != TScalarStyle::Plain,
                        tag: full_tag(tag),
                        value: match patch {
                            Some(Patch::Dash) => "-".into(),
                            _ => value,
                        },
                        anchor,
                        line: self
                            .starts
                            .get(&mark.index())
                            .copied()
                            .unwrap_or(mark.line()),
                    },
                };
                self.add(node);
            }
            Event::Alias(id) => self.add(Tree::Alias(id)),
            Event::SequenceStart(anchor, tag) => self.open.push(Tree::Seq {
                tag: full_tag(tag),
                anchor,
                children: Vec::new(),
            }),
            Event::MappingStart(anchor, tag) => self.open.push(Tree::Map {
                tag: full_tag(tag),
                anchor,
                children: Vec::new(),
            }),
            Event::SequenceEnd | Event::MappingEnd => {
                let Some(node) = self.open.pop() else { return };
                if let Tree::Map { children, .. } = &node {
                    self.check_duplicates(children);
                }
                self.add(node);
            }
            _ => {}
        }
    }
}

const VISIT_NIL: &str =
    "undefined method 'visit_NilClass' for an instance of Psych::Visitors::ToRuby";

fn disallowed(class: &str) -> String {
    format!("Tried to load unspecified class: {class}")
}

/// The restricted class loader's `load`: nothing for an empty name, else an
/// error, `Regexp` and `Symbol` included, as the tags that name a class
/// make no use of either.
fn resolve_class(class: &str) -> Result<(), String> {
    if class.is_empty() {
        Ok(())
    } else {
        Err(disallowed(class))
    }
}

/// `resolve_class(class).allocate`, which always fails.
fn allocate(class: &str) -> String {
    match resolve_class(class) {
        Ok(()) => "undefined method 'allocate' for nil".into(),
        Err(error) => error,
    }
}

/// The class of a tag `prefix(?::(.*))?`: `Some("")` without one.
fn tag_class<'a>(tag: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = tag.strip_prefix(prefix)?;
    if rest.is_empty() {
        Some("")
    } else {
        rest.strip_prefix(':')
    }
}

/// The class of a tag `prefix:?(.*)`.
fn loose_tag_class<'a>(tag: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = tag.strip_prefix(prefix)?;
    Some(rest.strip_prefix(':').unwrap_or(rest))
}

/// The class of a string tag: `!str`, `!ruby/string` with or without one,
/// or YAML's own.
fn string_tag_class(tag: &str) -> Option<&str> {
    if tag == "tag:yaml.org,2002:str" {
        return Some("");
    }
    tag_class(tag, "!str").or_else(|| tag_class(tag, "!ruby/string"))
}

/// `Psych::Visitors::ToRuby`.
#[derive(Default)]
struct Reviver {
    /// The value of each anchor visited; `None` while it is being built.
    anchors: HashMap<usize, Option<Node>>,
}

impl Reviver {
    fn begin(&mut self, anchor: usize) {
        if anchor != 0 {
            self.anchors.insert(anchor, None);
        }
    }

    fn register(&mut self, anchor: usize, node: &Node) {
        if anchor != 0 {
            self.anchors.insert(anchor, Some(node.clone()));
        }
    }

    fn accept(&mut self, tree: &Tree) -> Result<Node, String> {
        match tree {
            Tree::Scalar {
                value,
                tag,
                quoted,
                anchor,
                ..
            } => {
                let node = deserialize(value, tag.as_deref(), *quoted)?;
                self.register(*anchor, &node);
                Ok(node)
            }
            Tree::Seq {
                tag,
                anchor,
                children,
            } => self.sequence(tag.as_deref(), *anchor, children),
            Tree::Map {
                tag,
                anchor,
                children,
            } => self.mapping(tag.as_deref(), *anchor, children),
            Tree::Alias(id) => match self.anchors.get(id) {
                Some(Some(node)) => Ok(node.clone()),
                // Psych gives a collection that contains itself.
                Some(None) => Err("An alias refers to the collection that contains it".into()),
                // An anchor on a node that Psych skips.
                None => Err("An alias referenced an unknown anchor".into()),
            },
            Tree::UnknownAlias(name) => {
                Err(format!("An alias referenced an unknown anchor: {name}"))
            }
        }
    }

    fn sequence(
        &mut self,
        tag: Option<&str>,
        anchor: usize,
        children: &[Tree],
    ) -> Result<Node, String> {
        let tag = tag.unwrap_or_default();
        if matches!(tag, "!omap" | "tag:yaml.org,2002:omap") {
            self.begin(anchor);
            let mut pairs = Vec::new();
            for child in children {
                let (Tree::Seq { children, .. } | Tree::Map { children, .. }) = child else {
                    return Err("undefined method 'first' for nil".into());
                };
                let (Some(first), Some(last)) = (children.first(), children.last()) else {
                    return Err(VISIT_NIL.into());
                };
                let key = self.accept(first)?;
                let value = self.accept(last)?;
                insert(&mut pairs, key, value);
            }
            let node = Node::Map(pairs);
            self.register(anchor, &node);
            return Ok(node);
        }
        if let Some(class) = tag
            .strip_prefix("!seq:")
            .or_else(|| tag.strip_prefix("!ruby/array:"))
        {
            return Err(allocate(class));
        }
        self.begin(anchor);
        let items = children
            .iter()
            .map(|child| self.accept(child))
            .collect::<Result<_, _>>()?;
        let node = Node::Seq(items);
        self.register(anchor, &node);
        Ok(node)
    }

    fn mapping(
        &mut self,
        tag: Option<&str>,
        anchor: usize,
        children: &[Tree],
    ) -> Result<Node, String> {
        let Some(tag) = tag else {
            return self.hash(anchor, children);
        };
        if let Some(class) = loose_tag_class(tag, "!ruby/struct") {
            return Err(disallowed(if class.is_empty() { "Struct" } else { class }));
        }
        if let Some(class) = loose_tag_class(tag, "!ruby/object") {
            return match class {
                "Hash" => self.hash(anchor, children),
                "" => Err(disallowed("Object")),
                class => Err(disallowed(class)),
            };
        }
        if let Some(class) = string_tag_class(tag) {
            resolve_class(class)?;
            // The value under `str`; the other keys would be instance
            // variables of it.
            let mut string = Node::Null;
            for pair in children.chunks(2) {
                let key = self.accept(&pair[0])?;
                let value = self.accept(pair.get(1).ok_or(VISIT_NIL)?)?;
                if key.as_str() == Some("str") {
                    string = value;
                    self.register(anchor, &string);
                }
            }
            return Ok(string);
        }
        if let Some(class) = tag.strip_prefix("!ruby/array:") {
            return Err(allocate(class));
        }
        if tag == "!ruby/range" {
            return Err(disallowed("Range"));
        }
        if let Some(class) = loose_tag_class(tag, "!ruby/exception") {
            for child in children {
                self.accept(child)?;
            }
            return Err(disallowed(if class.is_empty() {
                "Exception"
            } else {
                class
            }));
        }
        if matches!(tag, "!set" | "tag:yaml.org,2002:set") {
            return Err(disallowed("Psych::Set"));
        }
        if tag == "!ruby/hash-with-ivars" {
            return self.hash_with_ivars(anchor, children);
        }
        if let Some(class) = tag_class(tag, "!ruby/hash-with-ivars")
            .or_else(|| tag.strip_prefix("!map:"))
            .or_else(|| tag.strip_prefix("!ruby/hash:"))
            .or_else(|| tag.strip_prefix("!ruby/marshalable:"))
        {
            return Err(allocate(class));
        }
        if matches!(tag, "!omap" | "tag:yaml.org,2002:omap") {
            return Err(disallowed("Psych::Omap"));
        }
        self.hash(anchor, children)
    }

    fn hash(&mut self, anchor: usize, children: &[Tree]) -> Result<Node, String> {
        self.begin(anchor);
        let mut pairs = Vec::new();
        self.revive_hash(&mut pairs, children)?;
        let node = Node::Map(pairs);
        self.register(anchor, &node);
        Ok(node)
    }

    /// The hash under `elements`; `ivars` would be its instance variables.
    fn hash_with_ivars(&mut self, anchor: usize, children: &[Tree]) -> Result<Node, String> {
        self.begin(anchor);
        let mut pairs = Vec::new();
        for pair in children.chunks(2) {
            let (Tree::Scalar { value: key, .. }, Some(value)) = (&pair[0], pair.get(1)) else {
                continue;
            };
            let entries = match value {
                Tree::Seq { children, .. } | Tree::Map { children, .. } => children,
                _ if matches!(key.as_str(), "elements" | "ivars") => {
                    return Err("undefined method 'each_slice' for nil".into());
                }
                _ => continue,
            };
            match key.as_str() {
                "elements" => self.revive_hash(&mut pairs, entries)?,
                "ivars" => {
                    for entry in entries.chunks(2) {
                        self.accept(&entry[0])?;
                        self.accept(entry.get(1).ok_or(VISIT_NIL)?)?;
                    }
                }
                _ => {}
            }
        }
        let node = Node::Map(pairs);
        self.register(anchor, &node);
        Ok(node)
    }

    /// `revive_hash`: the pairs of `children` into `pairs`, merging the
    /// values of `<<` keys.
    fn revive_hash(
        &mut self,
        pairs: &mut Vec<(Node, Node)>,
        children: &[Tree],
    ) -> Result<(), String> {
        for pair in children.chunks(2) {
            let key = self.accept(&pair[0])?;
            let value_tree = pair.get(1).ok_or(VISIT_NIL)?;
            let value = self.accept(value_tree)?;
            let merges = key.as_str() == Some("<<")
                && !matches!(&pair[0], Tree::Scalar { tag: Some(tag), .. } if tag == "tag:yaml.org,2002:str");
            if !merges {
                insert(pairs, key, value);
                continue;
            }
            // `Hash#merge!` with a hash, or with each of a sequence of
            // hashes, the last first; anything else is a `TypeError` that
            // keeps the value under `<<`.
            match (value_tree, value) {
                (Tree::Alias(_) | Tree::Map { .. }, Node::Map(other)) => merge(pairs, other),
                (Tree::Seq { .. }, Node::Seq(items))
                    if items.iter().all(|item| matches!(item, Node::Map(_))) =>
                {
                    let mut merged = Vec::new();
                    for item in items.into_iter().rev() {
                        if let Node::Map(other) = item {
                            merge(&mut merged, other);
                        }
                    }
                    merge(pairs, merged);
                }
                // An empty `!!omap`, whose pairs there are none of.
                (Tree::Seq { .. }, Node::Map(other)) if other.is_empty() => {}
                (_, value) => insert(pairs, key, value),
            }
        }
        Ok(())
    }
}

/// `Hash#[]=`: a key already there keeps its place.
fn insert(pairs: &mut Vec<(Node, Node)>, key: Node, value: Node) {
    match pairs.iter_mut().find(|(k, _)| eql(k, &key)) {
        Some(pair) => pair.1 = value,
        None => pairs.push((key, value)),
    }
}

/// `Hash#merge!`.
fn merge(pairs: &mut Vec<(Node, Node)>, other: Vec<(Node, Node)>) {
    for (key, value) in other {
        insert(pairs, key, value);
    }
}

/// Ruby's `eql?` for hash keys. Every NaN is Psych's `Float::NAN`, the same
/// object, so equal to itself.
fn eql(a: &Node, b: &Node) -> bool {
    match (a, b) {
        (Node::Float(x), Node::Float(y)) => x == y || (x.is_nan() && y.is_nan()),
        (Node::Seq(x), Node::Seq(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| eql(x, y))
        }
        (Node::Map(x), Node::Map(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.iter().any(|(k2, v2)| eql(k, k2) && eql(v, v2)))
        }
        _ => a == b,
    }
}

/// `ToRuby#deserialize`: a scalar by its tag.
fn deserialize(value: &str, tag: Option<&str>, quoted: bool) -> Result<Node, String> {
    if quoted {
        return Ok(Node::Str(value.into()));
    }
    let Some(tag) = tag else {
        return tokenize(value);
    };
    if matches!(tag, "!binary" | "tag:yaml.org,2002:binary") {
        let bytes = unpack_base64(value);
        return Ok(Node::Str(String::from_utf8_lossy(&bytes).into_owned()));
    }
    if let Some(class) = string_tag_class(tag) {
        resolve_class(class)?;
        return Ok(Node::Str(value.into()));
    }
    match tag {
        "!ruby/object:BigDecimal" => Err(disallowed("BigDecimal")),
        "!ruby/object:DateTime" => Err(disallowed("DateTime")),
        // Psych gives an `Encoding`, which has no `Node`.
        "!ruby/encoding" => Err("!ruby/encoding is not supported".into()),
        "!ruby/object:Complex" => Err(disallowed("Complex")),
        "!ruby/object:Rational" => Err(disallowed("Rational")),
        "!ruby/class" | "!ruby/module" => resolve_class(value).map(|()| Node::Null),
        "tag:yaml.org,2002:float" | "!float" => to_float(tokenize(value)?),
        "!ruby/regexp" => regexp(value),
        "!ruby/range" => Err(disallowed("Range")),
        _ if tag.starts_with("!ruby/sym") => Ok(Node::Sym(value.into())),
        _ => tokenize(value),
    }
}

/// `Float()` of a tokenized scalar.
fn to_float(node: Node) -> Result<Node, String> {
    match node {
        Node::Int(value) => Ok(Node::Float(value as f64)),
        Node::Float(value) => Ok(Node::Float(value)),
        Node::Null => Err("can't convert nil into Float".into()),
        Node::Bool(value) => Err(format!("can't convert {value} into Float")),
        Node::Str(text) => ruby_float(&text)
            .map(Node::Float)
            .ok_or_else(|| format!("invalid value for Float(): {}", inspect(&text))),
        // A symbol; `tokenize` gives nothing else.
        _ => Err("can't convert Symbol into Float".into()),
    }
}

/// `!ruby/regexp`: Psych matches the value with
/// `/^\/(.*)\/([mixn]*)$/m`, its anchors those of lines.
fn regexp(value: &str) -> Result<Node, String> {
    let bytes = value.as_bytes();
    let line_starts = std::iter::once(0).chain(
        bytes
            .iter()
            .enumerate()
            .filter(|(_, b)| **b == b'\n')
            .map(|(i, _)| i + 1),
    );
    for start in line_starts {
        if bytes.get(start) != Some(&b'/') {
            continue;
        }
        for end in (start + 1..bytes.len()).rev() {
            if bytes[end] != b'/' {
                continue;
            }
            let flags_end = end
                + 1
                + bytes[end + 1..]
                    .iter()
                    .take_while(|b| b"mixn".contains(b))
                    .count();
            if bytes.get(flags_end).is_none_or(|b| *b == b'\n') {
                let flags = &value[end + 1..flags_end];
                return Ok(Node::Regexp {
                    source: value[start + 1..end].into(),
                    options: "mixn".chars().filter(|c| flags.contains(*c)).collect(),
                });
            }
        }
    }
    Err("no implicit conversion of Integer into String".into())
}

/// `String#unpack1('m')`: base64 that skips what is not, and stops at `=`.
fn unpack_base64(text: &str) -> Vec<u8> {
    fn sextet(byte: u8) -> Option<u32> {
        match byte {
            b'A'..=b'Z' => Some(u32::from(byte - b'A')),
            b'a'..=b'z' => Some(u32::from(byte - b'a') + 26),
            b'0'..=b'9' => Some(u32::from(byte - b'0') + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::new();
    let mut sextets = Vec::with_capacity(4);
    for &byte in text.as_bytes() {
        if byte == b'=' && sextets.len() >= 2 {
            break;
        }
        if let Some(value) = sextet(byte) {
            sextets.push(value);
        }
        if let [a, b, c, d] = sextets[..] {
            let bits = a << 18 | b << 12 | c << 6 | d;
            out.extend_from_slice(&bits.to_be_bytes()[1..]);
            sextets.clear();
        }
    }
    match sextets[..] {
        [a, b] => out.push((a << 2 | b >> 4) as u8),
        [a, b, c] => out.extend_from_slice(&[(a << 2 | b >> 4) as u8, (b << 4 | c >> 2) as u8]),
        _ => {}
    }
    out
}

/// `Psych::ScalarScanner#tokenize` with the restricted class loader.
fn tokenize(text: &str) -> Result<Node, String> {
    if text.is_empty() {
        return Ok(Node::Null);
    }
    if starts_like_a_word(text) || text.contains('\n') {
        return Ok(word(text));
    }
    if is_time(text) {
        return Err(disallowed("Time"));
    }
    if is_date(text) {
        return Err(disallowed("Date"));
    }
    if eq_fold(text, ".inf") || eq_fold(text, "+.inf") {
        return Ok(Node::Float(f64::INFINITY));
    }
    if eq_fold(text, "-.inf") {
        return Ok(Node::Float(f64::NEG_INFINITY));
    }
    if eq_fold(text, ".nan") {
        return Ok(Node::Float(f64::NAN));
    }
    if let Some(name) = text.strip_prefix(':')
        && !name.is_empty()
    {
        return Ok(Node::Sym(symbol(name)));
    }
    if let Some(node) = sexagesimal(text) {
        return Ok(node);
    }
    if is_float(text) {
        if matches!(text, "." | "-." | "+.") {
            return Ok(Node::Str(text.into()));
        }
        let mut number: String = text.chars().filter(|c| !matches!(c, ',' | '_')).collect();
        if let Some(dot) = number.find('.')
            && number[dot + 1..]
                .chars()
                .next()
                .is_none_or(|c| matches!(c, 'e' | 'E'))
        {
            number.remove(dot);
        }
        return ruby_float(&number)
            .map(Node::Float)
            .ok_or_else(|| format!("invalid value for Float(): {}", inspect(&number)));
    }
    if is_integer(text) {
        return Ok(integer(text));
    }
    Ok(Node::Str(text.into()))
}

/// `tokenize`'s first test, `/^[^\d.:-]?[[:alpha:]_\s!@#$%\^&*(){}<>|\/\\~;=]+/`,
/// on a line without breaks.
fn starts_like_a_word(text: &str) -> bool {
    fn word_char(c: char) -> bool {
        c.is_alphabetic() || "_!@#$%^&*(){}<>|/\\~;= \t\n\x0b\x0c\r".contains(c)
    }
    let mut chars = text.chars();
    let (Some(first), second) = (chars.next(), chars.next()) else {
        return false;
    };
    word_char(first)
        || (!matches!(first, '0'..='9' | '.' | ':' | '-') && second.is_some_and(word_char))
}

/// A word or a text with line breaks: a string unless it is short and, on
/// one of its lines, a null or a boolean.
fn word(text: &str) -> Node {
    if text.chars().count() > 5 {
        return Node::Str(text.into());
    }
    // `/^[^ytonf~]/i`: a line that starts otherwise, an empty one included.
    let mut line_start = true;
    for c in text.chars() {
        if line_start && !"ytonfYTONF~".contains(c) {
            return Node::Str(text.into());
        }
        line_start = c == '\n';
    }
    let any_line = |words: &[&str]| {
        text.split('\n')
            .any(|line| words.iter().any(|word| eq_fold(line, word)))
    };
    if text == "~" || any_line(&["null"]) {
        Node::Null
    } else if any_line(&["yes", "true", "on"]) {
        Node::Bool(true)
    } else if any_line(&["no", "false", "off"]) {
        Node::Bool(false)
    } else {
        Node::Str(text.into())
    }
}

/// Whether `text` matches the lowercase ASCII `word` ignoring case, as
/// Onigmo folds it: `ſ` is an `s`.
fn eq_fold(text: &str, word: &str) -> bool {
    let fold = |c: char| match c {
        'ſ' => 's',
        '\u{212a}' => 'k',
        c => c.to_ascii_lowercase(),
    };
    text.chars().map(fold).eq(word.chars())
}

/// `ScalarScanner::TIME`.
fn is_time(text: &str) -> bool {
    const BLANKS: &[u8] = b" \t\n\x0b\x0c\r";
    let bytes = text.strip_prefix('-').unwrap_or(text).as_bytes();
    let mut i = 0;
    let digits = |i: &mut usize, min: usize, max: usize| {
        let n = bytes[*i..]
            .iter()
            .take(max)
            .take_while(|b| b.is_ascii_digit())
            .count();
        *i += n;
        n >= min
    };
    let byte = |i: &mut usize, set: &[u8]| {
        let found = bytes.get(*i).is_some_and(|b| set.contains(b));
        *i += usize::from(found);
        found
    };
    if !(digits(&mut i, 4, 4)
        && byte(&mut i, b"-")
        && digits(&mut i, 1, 2)
        && byte(&mut i, b"-")
        && digits(&mut i, 1, 2))
    {
        return false;
    }
    if !byte(&mut i, b"Tt") {
        let n = bytes[i..].iter().take_while(|b| BLANKS.contains(b)).count();
        if n == 0 {
            return false;
        }
        i += n;
    }
    if !(digits(&mut i, 1, 2)
        && byte(&mut i, b":")
        && digits(&mut i, 2, 2)
        && byte(&mut i, b":")
        && digits(&mut i, 2, 2))
    {
        return false;
    }
    if byte(&mut i, b".") {
        digits(&mut i, 0, usize::MAX);
    }
    if i == bytes.len() {
        return true;
    }
    i += bytes[i..].iter().take_while(|b| BLANKS.contains(b)).count();
    let zone = &bytes[i..];
    match zone.split_first() {
        Some((b'Z', [])) => true,
        Some((b'-' | b'+', offset)) => match offset.iter().position(|b| *b == b':') {
            None => (1..=4).contains(&offset.len()) && offset.iter().all(u8::is_ascii_digit),
            Some(colon) => {
                let (hours, minutes) = (&offset[..colon], &offset[colon + 1..]);
                (1..=2).contains(&hours.len())
                    && hours.iter().all(u8::is_ascii_digit)
                    && matches!(minutes.len(), 0 | 2)
                    && minutes.iter().all(u8::is_ascii_digit)
            }
        },
        _ => false,
    }
}

/// `tokenize`'s date, `/^\d{4}-(?:1[012]|0\d|\d)-(?:[12]\d|3[01]|0\d|\d)$/`.
fn is_date(text: &str) -> bool {
    let mut parts = text.split('-');
    let (Some(year), Some(month), Some(day), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    year.len() == 4
        && digits(year)
        && digits(month)
        && digits(day)
        && matches!(month.as_bytes(), [_] | [b'0', _] | [b'1', b'0'..=b'2'])
        && matches!(day.as_bytes(), [_] | [b'0'..=b'2', _] | [b'3', b'0' | b'1'])
}

/// A symbol's name after its `:`: the text between quotes when it is
/// quoted, less a leading `:`.
fn symbol(name: &str) -> String {
    if let Some(quote) = name.chars().next().filter(|c| matches!(c, '"' | '\''))
        && let Some(end) = name[1..].rfind(quote)
    {
        let quoted = &name[1..1 + end];
        return quoted.strip_prefix(':').unwrap_or(quoted).into();
    }
    name.into()
}

/// `tokenize`'s base-60 integers and floats, such as `12:30` and
/// `1:30:15.5`. The first part counts 3600, as Psych's
/// `60 ** (e - 2).abs` has it, also of two parts.
fn sexagesimal(text: &str) -> Option<Node> {
    let parts: Vec<&str> = text.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let base60 = |part: &str| matches!(part.as_bytes(), [b'0'..=b'9'] | [b'0'..=b'5', b'0'..=b'9']);
    let first = parts[0].strip_prefix(['-', '+']).unwrap_or(parts[0]);
    if !first.starts_with(|c: char| c.is_ascii_digit())
        || !first.bytes().all(|b| b.is_ascii_digit() || b == b'_')
        || !parts[1..parts.len() - 1].iter().all(|part| base60(part))
    {
        return None;
    }
    let last = parts[parts.len() - 1];
    let weight = |e: usize| 60i128.pow((e as i32 - 2).unsigned_abs());
    if base60(last) {
        let mut exact = Some(0i128);
        let mut approximate = 0.0;
        for (e, part) in parts.iter().enumerate() {
            let (negative, digits) = leading_digits(part);
            let sign = if negative { -1 } else { 1 };
            exact = exact.and_then(|sum| {
                sum.checked_add(digits.parse::<i128>().ok()?.checked_mul(sign * weight(e))?)
            });
            approximate += digits.parse::<f64>().ok()? * (sign * weight(e)) as f64;
        }
        return Some(int_node(exact, approximate));
    }
    let (whole, fraction) = last.split_once('.')?;
    if !base60(whole) || !fraction.bytes().all(|b| b.is_ascii_digit() || b == b'_') {
        return None;
    }
    let sum = parts.iter().enumerate().fold(0.0, |sum, (e, part)| {
        sum + leading_float(part) * weight(e) as f64
    });
    Some(Node::Float(sum))
}

/// The digits `String#to_i` reads from `[-+]?[0-9][0-9_]*`, and whether
/// they are negative.
fn leading_digits(text: &str) -> (bool, String) {
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    (
        text.starts_with('-'),
        digit_run(unsigned, u8::is_ascii_digit).0,
    )
}

/// `String#to_f` of a part of a base-60 float.
fn leading_float(text: &str) -> f64 {
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    let (mut number, n) = digit_run(unsigned, u8::is_ascii_digit);
    if let Some(fraction) = unsigned[n..].strip_prefix('.') {
        let (digits, _) = digit_run(fraction, u8::is_ascii_digit);
        if !digits.is_empty() {
            number.push('.');
            number.push_str(&digits);
        }
    }
    let value: f64 = number.parse().unwrap_or(0.0);
    if text.starts_with('-') { -value } else { value }
}

/// The digits at the start of `text`, single underscores between them
/// dropped, and the length they take.
fn digit_run(text: &str, digit: fn(&u8) -> bool) -> (String, usize) {
    let bytes = text.as_bytes();
    let mut digits = String::new();
    let mut i = 0;
    while i < bytes.len() {
        if digit(&bytes[i]) {
            digits.push(char::from(bytes[i]));
            i += 1;
        } else if bytes[i] == b'_' && i > 0 && bytes.get(i + 1).is_some_and(digit) {
            i += 1;
        } else {
            break;
        }
    }
    (digits, i)
}

/// `ScalarScanner::FLOAT`: `[-+]?([0-9][0-9_,]*)?\.[0-9]*([eE][-+][0-9]+)?`.
fn is_float(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = usize::from(matches!(bytes.first(), Some(b'-' | b'+')));
    if bytes.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
        i += bytes[i..]
            .iter()
            .take_while(|b| b.is_ascii_digit() || matches!(b, b'_' | b','))
            .count();
    }
    if bytes.get(i) != Some(&b'.') {
        return false;
    }
    i += 1;
    i += bytes[i..].iter().take_while(|b| b.is_ascii_digit()).count();
    if matches!(bytes.get(i), Some(b'e' | b'E'))
        && matches!(bytes.get(i + 1), Some(b'-' | b'+'))
        && bytes.get(i + 2).is_some_and(u8::is_ascii_digit)
    {
        i += 2;
        i += bytes[i..].iter().take_while(|b| b.is_ascii_digit()).count();
    }
    i == bytes.len()
}

/// `ScalarScanner::INTEGER_LEGACY`: binary, octal, decimal or hexadecimal,
/// with `_` and `,` between the digits.
fn is_integer(text: &str) -> bool {
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    let digits = |rest: &str, digit: fn(&u8) -> bool| {
        rest.bytes().all(|b| digit(&b) || matches!(b, b'_' | b','))
            && rest.bytes().any(|b| digit(&b))
    };
    if let Some(rest) = unsigned.strip_prefix("0b") {
        return digits(rest, |b| matches!(b, b'0' | b'1'));
    }
    if let Some(rest) = unsigned.strip_prefix("0x") {
        return digits(rest, u8::is_ascii_hexdigit);
    }
    if let Some(rest) = unsigned.strip_prefix('0') {
        return rest.is_empty() || digits(rest, |b| matches!(b, b'0'..=b'7'));
    }
    let bytes = unsigned.as_bytes();
    let Some((first, mut rest)) = bytes.split_first() else {
        return false;
    };
    if !matches!(first, b'1'..=b'9') {
        return false;
    }
    loop {
        match rest {
            [] => return true,
            [b'0'..=b'9', tail @ ..] | [b'_' | b',', b'0'..=b'9', tail @ ..] => rest = tail,
            _ => return false,
        }
    }
}

/// `Integer()` of an integer that `is_integer`, less its `_` and `,`.
fn integer(text: &str) -> Node {
    let number: String = text.chars().filter(|c| !matches!(c, '_' | ',')).collect();
    let negative = number.starts_with('-');
    let unsigned = number.strip_prefix(['-', '+']).unwrap_or(&number);
    let (digits, radix) = if let Some(digits) = unsigned.strip_prefix("0b") {
        (digits, 2)
    } else if let Some(digits) = unsigned.strip_prefix("0x") {
        (digits, 16)
    } else if unsigned.len() > 1
        && let Some(digits) = unsigned.strip_prefix('0')
    {
        (digits, 8)
    } else {
        (unsigned, 10)
    };
    let exact = i128::from_str_radix(digits, radix)
        .ok()
        .map(|value| if negative { -value } else { value });
    let approximate = if radix == 10 {
        digits.parse().unwrap_or(0.0)
    } else {
        digits.chars().fold(0.0, |sum, c| {
            sum * f64::from(radix) + f64::from(c.to_digit(radix).unwrap_or(0))
        })
    };
    int_node(exact, if negative { -approximate } else { approximate })
}

/// An `Integer`, or a `Float` beyond `i64`: the nearest one within `i128`,
/// else `approximate`.
fn int_node(exact: Option<i128>, approximate: f64) -> Node {
    match exact {
        Some(value) => i64::try_from(value).map_or(Node::Float(value as f64), Node::Int),
        None => Node::Float(approximate),
    }
}

/// Ruby's `Float()` of a string: decimal or hexadecimal, single underscores
/// between digits, blanks around.
fn ruby_float(text: &str) -> Option<f64> {
    let text = text.trim_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let negative = text.starts_with('-');
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    let value = match unsigned
        .strip_prefix("0x")
        .or_else(|| unsigned.strip_prefix("0X"))
    {
        Some(hex) => hex_float(hex)?,
        None => decimal_float(unsigned)?,
    };
    Some(if negative { -value } else { value })
}

fn decimal_float(text: &str) -> Option<f64> {
    let (whole, n) = digit_run(text, u8::is_ascii_digit);
    let mut rest = &text[n..];
    let mut fraction = String::new();
    if let Some(after) = rest.strip_prefix('.') {
        let (digits, n) = digit_run(after, u8::is_ascii_digit);
        fraction = digits;
        rest = &after[n..];
    }
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    let mut exponent = String::from("0");
    if let Some(after) = rest.strip_prefix(['e', 'E']) {
        let sign = if after.starts_with('-') { "-" } else { "" };
        let after = after.strip_prefix(['-', '+']).unwrap_or(after);
        let (digits, n) = digit_run(after, u8::is_ascii_digit);
        if digits.is_empty() {
            return None;
        }
        exponent = format!("{sign}{digits}");
        rest = &after[n..];
    }
    if !rest.is_empty() {
        return None;
    }
    let or_zero = |digits: &str| {
        if digits.is_empty() {
            "0".to_string()
        } else {
            digits.to_string()
        }
    };
    format!("{}.{}e{exponent}", or_zero(&whole), or_zero(&fraction))
        .parse()
        .ok()
}

fn hex_float(text: &str) -> Option<f64> {
    let (whole, n) = digit_run(text, u8::is_ascii_hexdigit);
    if whole.is_empty() {
        return None;
    }
    let mut rest = &text[n..];
    let mut digits = whole;
    let mut exponent: i32 = 0;
    if let Some(after) = rest.strip_prefix('.') {
        let (fraction, n) = digit_run(after, u8::is_ascii_hexdigit);
        exponent -= 4 * fraction.len() as i32;
        digits.push_str(&fraction);
        rest = &after[n..];
    }
    if let Some(after) = rest.strip_prefix(['p', 'P']) {
        let negative = after.starts_with('-');
        let after = after.strip_prefix(['-', '+']).unwrap_or(after);
        let (power, n) = digit_run(after, u8::is_ascii_digit);
        let power: i32 = power.parse().ok()?;
        exponent += if negative { -power } else { power };
        rest = &after[n..];
    }
    if !rest.is_empty() {
        return None;
    }
    let mantissa = digits.chars().fold(0.0, |sum, c| {
        sum * 16.0 + f64::from(c.to_digit(16).unwrap_or(0))
    });
    Some(mantissa * 2f64.powi(exponent))
}

/// Ruby's `String#inspect`, for messages.
fn inspect(text: &str) -> String {
    let mut out = String::from('"');
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x1b' => out.push_str("\\e"),
            '#' if matches!(chars.peek(), Some('{' | '$' | '@')) => out.push_str("\\#"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    //! The tables give each input as Ruby 3.4.1's Psych 5.2.2 loads it in
    //! RuboCop's way, printed by a script with the `show` below: a symbol as
    //! `:` and its name inspected, a regexp as `Re(source, options)`, a
    //! syntax error as `SYNTAX`, any other error as `ERR` and its message,
    //! and the duplicate key warnings after `WARN`.

    use super::{Node, inspect, load};
    use crate::cops::ast::float_to_s;

    fn show(node: &Node) -> String {
        let join = |items: Vec<String>| items.join(", ");
        match node {
            Node::Null => "nil".into(),
            Node::Bool(value) => value.to_string(),
            Node::Int(value) => value.to_string(),
            Node::Float(value) => float_to_s(*value),
            Node::Str(text) => inspect(text),
            Node::Sym(name) => format!(":{}", inspect(name)),
            Node::Regexp { source, options } => {
                let bits: u32 = options
                    .chars()
                    .map(|c| match c {
                        'i' => 1,
                        'x' => 2,
                        'm' => 4,
                        _ => 32,
                    })
                    .sum();
                format!("Re({}, {bits})", inspect(source))
            }
            Node::Seq(items) => format!("[{}]", join(items.iter().map(show).collect())),
            Node::Map(pairs) => format!(
                "{{{}}}",
                join(
                    pairs
                        .iter()
                        .map(|(k, v)| format!("{} => {}", show(k), show(v)))
                        .collect()
                )
            ),
        }
    }

    fn render(text: &str) -> String {
        match load(text, "p") {
            Ok(loaded) => {
                let mut out = show(&loaded.root);
                if !loaded.warnings.is_empty() {
                    let warnings: Vec<String> =
                        loaded.warnings.iter().map(|w| inspect(w)).collect();
                    out += &format!("  WARN [{}]", warnings.join(", "));
                }
                out
            }
            Err(error) => {
                let message = error.to_string();
                if message.starts_with("(p): ") {
                    "SYNTAX".into()
                } else {
                    format!("ERR {}", message.strip_prefix("p: ").unwrap_or(&message))
                }
            }
        }
    }

    fn check(cases: &[(&str, &str)]) {
        let failures: Vec<String> = cases
            .iter()
            .filter_map(|(text, expected)| {
                let actual = render(text);
                (actual != *expected)
                    .then(|| format!("{text:?}\n  expected {expected}\n  actual   {actual}"))
            })
            .collect();
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn plain_scalars_resolve_as_psych_tokenizes_them() {
        check(PLAIN_SCALARS);
    }

    #[test]
    fn numbers_resolve_as_psych_tokenizes_them() {
        check(NUMBERS);
    }

    #[test]
    fn base_60_numbers_resolve_as_psych_tokenizes_them() {
        check(SEXAGESIMALS);
    }

    #[test]
    fn dates_and_times_are_classes_psych_may_not_load() {
        check(DATES_AND_TIMES);
    }

    #[test]
    fn symbols() {
        check(SYMBOLS);
    }

    #[test]
    fn quoted_and_block_scalars_are_strings() {
        check(QUOTED_AND_BLOCK);
    }

    #[test]
    fn tags() {
        check(TAGS);
    }

    #[test]
    fn tags_of_classes_psych_may_not_load() {
        check(DISALLOWED);
    }

    #[test]
    fn regexps() {
        check(REGEXPS);
    }

    #[test]
    fn anchors_and_aliases() {
        check(ANCHORS);
    }

    #[test]
    fn merge_keys() {
        check(MERGES);
    }

    #[test]
    fn keys_are_distinct_as_ruby_hashes_see_them() {
        check(KEYS);
    }

    #[test]
    fn duplicate_keys_warn_and_the_last_wins() {
        check(DUPLICATES);
    }

    #[test]
    fn documents() {
        check(DOCUMENTS);
    }

    #[test]
    fn syntax_errors() {
        check(SYNTAX_ERRORS);
    }

    #[test]
    fn errors_name_the_path() {
        let error = |text| load(text, ".rubocop.yml").unwrap_err().to_string();
        assert_eq!(
            error("Style/Foo:\n  Since: 2024-01-01\n"),
            ".rubocop.yml: Tried to load unspecified class: Date"
        );
        assert_eq!(
            error("a: *b\n"),
            ".rubocop.yml: An alias referenced an unknown anchor: b"
        );
        assert_eq!(
            error("a: [1, 2\n"),
            "(.rubocop.yml): while parsing a flow sequence, expected ',' or ']' at line 2 column 1"
        );
    }

    #[test]
    fn warnings_name_the_path() {
        let loaded = load("a: 1\na: 2\n", "sub/.rubocop.yml").unwrap();
        assert_eq!(
            loaded.warnings,
            ["sub/.rubocop.yml:1: `a` is concealed by line 2"]
        );
    }

    #[test]
    fn helpers_read_a_mapping() {
        let root = load(
            "Style/Foo:\n  Enabled: false\n  Max: 3\n  List: [a]\n  Other:\n",
            "p",
        )
        .unwrap()
        .root;
        let cop = root.get("Style/Foo").unwrap();
        assert_eq!(cop.get("Enabled").and_then(Node::as_bool), Some(false));
        assert_eq!(cop.get("Max"), Some(&Node::Int(3)));
        assert_eq!(
            cop.get("List").and_then(Node::as_seq),
            Some(&[Node::Str("a".into())][..])
        );
        assert!(cop.get("Other").is_some_and(Node::is_null));
        assert_eq!(cop.get("Missing"), None);
        assert_eq!(root.as_map().map(<[_]>::len), Some(1));
        assert_eq!(root.as_str(), None);
        assert_eq!(Node::Str("x".into()).as_str(), Some("x"));
        assert_eq!(Node::Int(1).get("x"), None);
    }

    // Where this module cannot give what Psych gives.

    #[test]
    fn an_integer_beyond_i64_is_the_nearest_float() {
        // Psych: 9223372036854775808 and 359999999999999999998200.
        let root = load("a: 9223372036854775808\nb: 99999999999999999999:30\n", "p")
            .unwrap()
            .root;
        assert_eq!(
            root.get("a"),
            Some(&Node::Float(9_223_372_036_854_775_808.0))
        );
        assert_eq!(root.get("b"), Some(&Node::Float(3.6e23)));
    }

    #[test]
    fn a_collection_that_contains_itself_is_an_error() {
        // Psych gives a recursive array.
        let error = load("a: &x [1, *x]\n", "p").unwrap_err().to_string();
        assert_eq!(
            error,
            "p: An alias refers to the collection that contains it"
        );
    }

    #[test]
    fn an_encoding_is_an_error() {
        // Psych gives `Encoding::UTF_8`.
        let error = load("a: !ruby/encoding UTF-8\n", "p")
            .unwrap_err()
            .to_string();
        assert_eq!(error, "p: !ruby/encoding is not supported");
    }

    #[test]
    fn a_regexp_source_is_not_checked() {
        // Psych raises `end pattern with unmatched parenthesis: /(/`.
        let root = load("a: !ruby/regexp /(/\n", "p").unwrap().root;
        assert_eq!(
            root.get("a"),
            Some(&Node::Regexp {
                source: "(".into(),
                options: String::new()
            })
        );
    }

    const PLAIN_SCALARS: &[(&str, &str)] = &[
        ("v: yes", "{\"v\" => true}"),
        ("v: Yes", "{\"v\" => true}"),
        ("v: YES", "{\"v\" => true}"),
        ("v: yEs", "{\"v\" => true}"),
        ("v: no", "{\"v\" => false}"),
        ("v: No", "{\"v\" => false}"),
        ("v: NO", "{\"v\" => false}"),
        ("v: on", "{\"v\" => true}"),
        ("v: On", "{\"v\" => true}"),
        ("v: ON", "{\"v\" => true}"),
        ("v: off", "{\"v\" => false}"),
        ("v: Off", "{\"v\" => false}"),
        ("v: OFF", "{\"v\" => false}"),
        ("v: true", "{\"v\" => true}"),
        ("v: True", "{\"v\" => true}"),
        ("v: TRUE", "{\"v\" => true}"),
        ("v: tRuE", "{\"v\" => true}"),
        ("v: false", "{\"v\" => false}"),
        ("v: False", "{\"v\" => false}"),
        ("v: FALSE", "{\"v\" => false}"),
        ("v: y", "{\"v\" => \"y\"}"),
        ("v: Y", "{\"v\" => \"Y\"}"),
        ("v: n", "{\"v\" => \"n\"}"),
        ("v: N", "{\"v\" => \"N\"}"),
        ("v: yeſ", "{\"v\" => true}"),
        ("v: NO!", "{\"v\" => \"NO!\"}"),
        ("v: n0", "{\"v\" => \"n0\"}"),
        ("v: yes please", "{\"v\" => \"yes please\"}"),
        ("v: true false", "{\"v\" => \"true false\"}"),
        ("v: null", "{\"v\" => nil}"),
        ("v: Null", "{\"v\" => nil}"),
        ("v: NULL", "{\"v\" => nil}"),
        ("v: nULL", "{\"v\" => nil}"),
        ("v: ~", "{\"v\" => nil}"),
        ("v:", "{\"v\" => nil}"),
        ("v: ~foo", "{\"v\" => \"~foo\"}"),
        ("v: ~/foo", "{\"v\" => \"~/foo\"}"),
        ("v: on\n\n  on", "{\"v\" => true}"),
        ("v: yes\n  no", "{\"v\" => \"yes no\"}"),
        ("v: a\n\n  b", "{\"v\" => \"a\\nb\"}"),
        ("v: y\n\n  x", "{\"v\" => \"y\\nx\"}"),
        ("v: abc", "{\"v\" => \"abc\"}"),
        ("v: hello world", "{\"v\" => \"hello world\"}"),
        ("v: =", "{\"v\" => \"=\"}"),
        ("v: <<", "{\"v\" => \"<<\"}"),
        ("v: /foo/", "{\"v\" => \"/foo/\"}"),
        ("v: _", "{\"v\" => \"_\"}"),
        ("v: +", "{\"v\" => \"+\"}"),
        ("v: -", "SYNTAX"),
        ("v: [-]", "{\"v\" => [\"-\"]}"),
        ("v: [-, _]", "{\"v\" => [\"-\", \"_\"]}"),
        ("v: {a: -}", "{\"v\" => {\"a\" => \"-\"}}"),
        ("v: [!!str -, &d -, *d]", "{\"v\" => [\"-\", \"-\", \"-\"]}"),
        ("v: Infinity", "{\"v\" => \"Infinity\"}"),
        ("v: inf", "{\"v\" => \"inf\"}"),
        ("v: nan", "{\"v\" => \"nan\"}"),
    ];

    const NUMBERS: &[(&str, &str)] = &[
        ("v: 1", "{\"v\" => 1}"),
        ("v: -1", "{\"v\" => -1}"),
        ("v: +1", "{\"v\" => 1}"),
        ("v: 0", "{\"v\" => 0}"),
        ("v: -0", "{\"v\" => 0}"),
        ("v: +0", "{\"v\" => 0}"),
        ("v: 00", "{\"v\" => 0}"),
        ("v: 0777", "{\"v\" => 511}"),
        ("v: 01_000", "{\"v\" => 512}"),
        ("v: 0777_", "{\"v\" => 511}"),
        ("v: 0o17", "{\"v\" => \"0o17\"}"),
        ("v: 0o8", "{\"v\" => \"0o8\"}"),
        ("v: 08", "{\"v\" => \"08\"}"),
        ("v: 09", "{\"v\" => \"09\"}"),
        ("v: 0x1F", "{\"v\" => 31}"),
        ("v: +0x1f", "{\"v\" => 31}"),
        ("v: 0X1F", "{\"v\" => \"0X1F\"}"),
        ("v: 0xG", "{\"v\" => \"0xG\"}"),
        ("v: 0x_1", "{\"v\" => 1}"),
        ("v: 0x1F_,", "{\"v\" => 31}"),
        ("v: 0b101", "{\"v\" => 5}"),
        ("v: -0b11", "{\"v\" => -3}"),
        ("v: 0b_1", "{\"v\" => 1}"),
        ("v: 0b1,0", "{\"v\" => 2}"),
        ("v: 0b2", "{\"v\" => \"0b2\"}"),
        ("v: 0b", "{\"v\" => \"0b\"}"),
        ("v: 0x", "{\"v\" => \"0x\"}"),
        ("v: 1_000", "{\"v\" => 1000}"),
        ("v: 1,000", "{\"v\" => 1000}"),
        ("v: 1,0", "{\"v\" => 10}"),
        ("v: 1__0", "{\"v\" => \"1__0\"}"),
        ("v: 1_", "{\"v\" => \"1_\"}"),
        ("v: _1", "{\"v\" => \"_1\"}"),
        ("v: -_1", "{\"v\" => \"-_1\"}"),
        ("v: 1,,0", "{\"v\" => \"1,,0\"}"),
        ("v: 1,", "{\"v\" => \"1,\"}"),
        ("v: 0_7", "{\"v\" => 7}"),
        ("v: 0,7", "{\"v\" => 7}"),
        ("v: 9223372036854775807", "{\"v\" => 9223372036854775807}"),
        ("v: -9223372036854775808", "{\"v\" => -9223372036854775808}"),
        ("v: 3.4", "{\"v\" => 3.4}"),
        ("v: 1.10", "{\"v\" => 1.1}"),
        ("v: 2.7", "{\"v\" => 2.7}"),
        ("v: 2.70", "{\"v\" => 2.7}"),
        ("v: 10.0", "{\"v\" => 10.0}"),
        ("v: 1.0.0", "{\"v\" => \"1.0.0\"}"),
        ("v: 1.2.3", "{\"v\" => \"1.2.3\"}"),
        ("v: 3.4.1", "{\"v\" => \"3.4.1\"}"),
        ("v: 1.", "{\"v\" => 1.0}"),
        ("v: 0.", "{\"v\" => 0.0}"),
        ("v: .5", "{\"v\" => 0.5}"),
        ("v: -.5", "{\"v\" => -0.5}"),
        ("v: +.5", "{\"v\" => 0.5}"),
        ("v: '.5'", "{\"v\" => \".5\"}"),
        ("v: .1.2", "{\"v\" => \".1.2\"}"),
        ("v: 0.0", "{\"v\" => 0.0}"),
        ("v: -0.0", "{\"v\" => -0.0}"),
        ("v: 1_0.0", "{\"v\" => 10.0}"),
        ("v: 1_000.5", "{\"v\" => 1000.5}"),
        ("v: 1,000.5", "{\"v\" => 1000.5}"),
        ("v: 1,.5", "{\"v\" => 1.5}"),
        ("v: _.5", "{\"v\" => \"_.5\"}"),
        ("v: 1.0_0", "{\"v\" => \"1.0_0\"}"),
        ("v: 1._5", "{\"v\" => \"1._5\"}"),
        ("v: 1._", "{\"v\" => \"1._\"}"),
        ("v: 1.5e3", "{\"v\" => \"1.5e3\"}"),
        ("v: 1.5e+3", "{\"v\" => 1500.0}"),
        ("v: 1.5E-3", "{\"v\" => 0.0015}"),
        ("v: 1.5e+3_0", "{\"v\" => \"1.5e+3_0\"}"),
        ("v: 1e3", "{\"v\" => \"1e3\"}"),
        ("v: 1.e3", "{\"v\" => \"1.e3\"}"),
        ("v: 1e", "{\"v\" => \"1e\"}"),
        ("v: 1e400", "{\"v\" => \"1e400\"}"),
        ("v: .", "{\"v\" => \".\"}"),
        ("v: -.", "{\"v\" => \"-.\"}"),
        ("v: +.", "{\"v\" => \"+.\"}"),
        ("v: .e+3", "ERR invalid value for Float(): \"e+3\""),
        ("v: -.e+3", "ERR invalid value for Float(): \"-e+3\""),
        ("v: .inf", "{\"v\" => Infinity}"),
        ("v: -.inf", "{\"v\" => -Infinity}"),
        ("v: +.inf", "{\"v\" => Infinity}"),
        ("v: .Inf", "{\"v\" => Infinity}"),
        ("v: .INF", "{\"v\" => Infinity}"),
        ("v: .nan", "{\"v\" => NaN}"),
        ("v: .NaN", "{\"v\" => NaN}"),
        ("v: .NAN", "{\"v\" => NaN}"),
        ("v: 1 000", "{\"v\" => \"1 000\"}"),
    ];

    const SEXAGESIMALS: &[(&str, &str)] = &[
        ("v: 12:30", "{\"v\" => 45000}"),
        ("v: 1:30:45", "{\"v\" => 5445}"),
        ("v: 12:30.5", "{\"v\" => 45030.0}"),
        ("v: 1:30.", "{\"v\" => 5400.0}"),
        ("v: 1:05:30.5_5", "{\"v\" => 3930.55}"),
        ("v: 1:60", "{\"v\" => \"1:60\"}"),
        ("v: 1:2", "{\"v\" => 3720}"),
        ("v: 1:5", "{\"v\" => 3900}"),
        ("v: -1:30", "{\"v\" => -1800}"),
        ("v: +1:30", "{\"v\" => 5400}"),
        ("v: 190:20:30", "{\"v\" => 685230}"),
        ("v: 12_30:15", "{\"v\" => 4428900}"),
        ("v: 1__0:30", "{\"v\" => 5400}"),
        ("v: 12:30:45:10", "{\"v\" => \"12:30:45:10\"}"),
    ];

    const DATES_AND_TIMES: &[(&str, &str)] = &[
        ("v: 2024-01-01", "ERR Tried to load unspecified class: Date"),
        ("v: 2024-1-1", "ERR Tried to load unspecified class: Date"),
        ("v: 2024-1-31", "ERR Tried to load unspecified class: Date"),
        ("v: 2024-00-00", "ERR Tried to load unspecified class: Date"),
        ("v: 2024-02-30", "ERR Tried to load unspecified class: Date"),
        ("v: 2024-13-01", "{\"v\" => \"2024-13-01\"}"),
        ("v: 2024-1-32", "{\"v\" => \"2024-1-32\"}"),
        ("v: 12024-01-01", "{\"v\" => \"12024-01-01\"}"),
        ("v: 2024-001-01", "{\"v\" => \"2024-001-01\"}"),
        ("v: '2024-01-01'", "{\"v\" => \"2024-01-01\"}"),
        (
            "v: 2024-01-01 10:00:00",
            "ERR Tried to load unspecified class: Time",
        ),
        (
            "v: 2024-01-01T10:00:00Z",
            "ERR Tried to load unspecified class: Time",
        ),
        (
            "v: 2024-01-01T10:00:00.123+05:30",
            "ERR Tried to load unspecified class: Time",
        ),
        (
            "v: 2024-01-01 10:00:00 Z",
            "ERR Tried to load unspecified class: Time",
        ),
        (
            "v: 2024-01-01  10:00:00",
            "ERR Tried to load unspecified class: Time",
        ),
        (
            "v: 2024-01-01T1:00:00",
            "ERR Tried to load unspecified class: Time",
        ),
        (
            "v: 2024-01-01T10:00:00+5",
            "ERR Tried to load unspecified class: Time",
        ),
        (
            "v: 2024-01-01T10:00:00+530",
            "ERR Tried to load unspecified class: Time",
        ),
        (
            "v: 2024-01-01T10:00:00+5:3",
            "{\"v\" => \"2024-01-01T10:00:00+5:3\"}",
        ),
        (
            "v: 2024-01-01T10:00:00.",
            "ERR Tried to load unspecified class: Time",
        ),
        (
            "v: 2024-01-01T10:00:00x",
            "{\"v\" => \"2024-01-01T10:00:00x\"}",
        ),
        (
            "v: -2024-01-01T10:00:00",
            "ERR Tried to load unspecified class: Time",
        ),
        (
            "v: 2001-12-14t21:59:43.10-05:00",
            "ERR Tried to load unspecified class: Time",
        ),
        (
            "v: 2024-01-01 # date\nw: 1",
            "ERR Tried to load unspecified class: Date",
        ),
    ];

    const SYMBOLS: &[(&str, &str)] = &[
        ("v: :sym", "{\"v\" => :\"sym\"}"),
        ("v: :\"quoted sym\"", "{\"v\" => :\"quoted sym\"}"),
        ("v: :'single sym'", "{\"v\" => :\"single sym\"}"),
        ("v: :1", "{\"v\" => :\"1\"}"),
        ("v: :a b", "{\"v\" => :\"a b\"}"),
        ("v: :\"a\"b", "{\"v\" => :\"a\"}"),
        ("v: :\"\"", "{\"v\" => :\"\"}"),
        ("v: :\"a", "{\"v\" => :\"\\\"a\"}"),
        ("v: :\":a\"", "{\"v\" => :\"a\"}"),
        ("v: ':sym'", "{\"v\" => \":sym\"}"),
        ("v: !ruby/symbol foo", "{\"v\" => :\"foo\"}"),
        ("v: !ruby/sym foo", "{\"v\" => :\"foo\"}"),
        ("v: !ruby/symbol :foo", "{\"v\" => :\":foo\"}"),
        ("v: !ruby/symbol 'a b'", "{\"v\" => :\"a b\"}"),
        ("v: !ruby/symbolx foo", "{\"v\" => :\"foo\"}"),
        ("v: !ruby/sym:foo bar", "{\"v\" => :\"bar\"}"),
        ("v: !ruby/sym ''", "{\"v\" => :\"\"}"),
        ("v: !ruby/symbol", "{\"v\" => :\"\"}"),
        (
            ":a: 1\n:a: 2\n",
            "{:\"a\" => 2}  WARN [\"p:1: `:a` is concealed by line 2\"]",
        ),
        (":a: 1\n!ruby/symbol a: 2\n", "{:\"a\" => 2}"),
    ];

    const QUOTED_AND_BLOCK: &[(&str, &str)] = &[
        ("v: 'quoted'", "{\"v\" => \"quoted\"}"),
        ("v: '1'", "{\"v\" => \"1\"}"),
        ("v: \"1\"", "{\"v\" => \"1\"}"),
        ("v: 'yes'", "{\"v\" => \"yes\"}"),
        ("v: \"\"", "{\"v\" => \"\"}"),
        ("v: ''", "{\"v\" => \"\"}"),
        ("v: 'a' ", "{\"v\" => \"a\"}"),
        ("v: \"~\"", "{\"v\" => \"~\"}"),
        ("v: 'null'", "{\"v\" => \"null\"}"),
        ("v: \"a\\tb\"", "{\"v\" => \"a\\tb\"}"),
        ("v: 'it''s'", "{\"v\" => \"it's\"}"),
        ("v: |\n  yes\n", "{\"v\" => \"yes\\n\"}"),
        ("v: >\n  1\n", "{\"v\" => \"1\\n\"}"),
        ("v: |-\n  a\n  b\n", "{\"v\" => \"a\\nb\"}"),
        ("v: >-\n  a\n  b\n", "{\"v\" => \"a b\"}"),
    ];

    const TAGS: &[(&str, &str)] = &[
        ("v: !!str 3", "{\"v\" => \"3\"}"),
        ("v: !!str", "{\"v\" => \"\"}"),
        ("v: !!str 2024-01-01", "{\"v\" => \"2024-01-01\"}"),
        ("v: !!int 3", "{\"v\" => 3}"),
        ("v: !!int '3'", "{\"v\" => 3}"),
        ("v: !!int abc", "{\"v\" => \"abc\"}"),
        ("v: !!int 3.5", "{\"v\" => 3.5}"),
        ("v: !!int \" 1\"", "{\"v\" => \" 1\"}"),
        (
            "v: !!int 2024-01-01",
            "ERR Tried to load unspecified class: Date",
        ),
        ("v: !!float 3", "{\"v\" => 3.0}"),
        ("v: !!float '3'", "{\"v\" => 3.0}"),
        ("v: !!float 1e3", "{\"v\" => 1000.0}"),
        ("v: !!float abc", "ERR invalid value for Float(): \"abc\""),
        ("v: !!float", "ERR can't convert nil into Float"),
        ("v: !!float yes", "ERR can't convert true into Float"),
        ("v: !!float :a", "ERR can't convert Symbol into Float"),
        ("v: !!float 1.0_0", "{\"v\" => 1.0}"),
        ("v: !!float ' 1.5 '", "{\"v\" => 1.5}"),
        ("v: !!float 0x1A", "{\"v\" => 26.0}"),
        (
            "v: !!float Infinity",
            "ERR invalid value for Float(): \"Infinity\"",
        ),
        ("v: !!float .inf", "{\"v\" => Infinity}"),
        ("v: !!float 1_000", "{\"v\" => 1000.0}"),
        ("v: !!float 1.", "{\"v\" => 1.0}"),
        ("v: !!float 1.e5", "{\"v\" => 100000.0}"),
        ("v: !!float '.'", "ERR invalid value for Float(): \".\""),
        ("v: !!float .e+3", "ERR invalid value for Float(): \"e+3\""),
        ("v: !!float -0", "{\"v\" => 0.0}"),
        ("v: !!float 1e400", "{\"v\" => Infinity}"),
        ("v: !!float 1_000.5", "{\"v\" => 1000.5}"),
        ("v: !!bool yes", "{\"v\" => true}"),
        ("v: !!bool 'on'", "{\"v\" => true}"),
        ("v: !!bool maybe", "{\"v\" => \"maybe\"}"),
        ("v: !!bool \"on\\n\"", "{\"v\" => true}"),
        ("v: !!bool \"\\non\"", "{\"v\" => \"\\non\"}"),
        ("v: !!null ''", "{\"v\" => nil}"),
        ("v: !!null null", "{\"v\" => nil}"),
        ("v: !!null x", "{\"v\" => \"x\"}"),
        (
            "v: !!timestamp 2024-01-01",
            "ERR Tried to load unspecified class: Date",
        ),
        ("v: ! 123", "{\"v\" => 123}"),
        ("v: ! '123'", "{\"v\" => 123}"),
        ("v: ! a", "{\"v\" => \"a\"}"),
        ("v: !foo 123", "{\"v\" => 123}"),
        ("v: !foo '123'", "{\"v\" => 123}"),
        ("v: !foo bar", "{\"v\" => \"bar\"}"),
        ("v: !<tag:yaml.org,2002:str> 3", "{\"v\" => \"3\"}"),
        (
            "%TAG !e! tag:e.com,2000:\n---\na: !e!foo 1\n",
            "{\"a\" => 1}",
        ),
        ("v: !binary aGVsbG8=", "{\"v\" => \"hello\"}"),
        ("v: !!binary aGVs\n  bG8=", "{\"v\" => \"hello\"}"),
        ("v: !str foo", "{\"v\" => \"foo\"}"),
        ("v: !ruby/string foo", "{\"v\" => \"foo\"}"),
        (
            "v: !ruby/string:Foo foo",
            "ERR Tried to load unspecified class: Foo",
        ),
        ("v: !!str {str: foo, x: 1}", "{\"v\" => \"foo\"}"),
        ("v: !!seq [1]", "{\"v\" => [1]}"),
        ("v: !!map {a: 1}", "{\"v\" => {\"a\" => 1}}"),
        ("v: !foo {a: 1}", "{\"v\" => {\"a\" => 1}}"),
        ("v: !foo [1]", "{\"v\" => [1]}"),
        ("v: !ruby/array [1]", "{\"v\" => [1]}"),
        ("v: !ruby/object:Foo [1]", "{\"v\" => [1]}"),
        ("v: !ruby/object:Foo bar", "{\"v\" => \"bar\"}"),
        ("v: !ruby/object:Hash {a: 1}", "{\"v\" => {\"a\" => 1}}"),
        (
            "v: !ruby/hash-with-ivars {elements: {a: 1}, ivars: {'@x': 2}}",
            "{\"v\" => {\"a\" => 1}}",
        ),
        (
            "v: !ruby/hash-with-ivars {elements: [a, 1]}",
            "{\"v\" => {\"a\" => 1}}",
        ),
        (
            "v: !!omap [{a: 1}, {b: 2}]",
            "{\"v\" => {\"a\" => 1, \"b\" => 2}}",
        ),
        (
            "a: !!omap [{a: 1, b: 2}, [x, y, z]]\n",
            "{\"a\" => {\"a\" => 2, \"x\" => \"z\"}}",
        ),
        ("v: !ruby/class ''", "{\"v\" => nil}"),
    ];

    const DISALLOWED: &[(&str, &str)] = &[
        (
            "v: !ruby/object:Foo {a: 1}",
            "ERR Tried to load unspecified class: Foo",
        ),
        (
            "v: !ruby/object {a: 1}",
            "ERR Tried to load unspecified class: Object",
        ),
        (
            "v: !ruby/struct:Foo {a: 1}",
            "ERR Tried to load unspecified class: Foo",
        ),
        (
            "v: !ruby/struct {a: 1}",
            "ERR Tried to load unspecified class: Struct",
        ),
        (
            "v: !ruby/range 1..2",
            "ERR Tried to load unspecified class: Range",
        ),
        (
            "v: !ruby/class Foo",
            "ERR Tried to load unspecified class: Foo",
        ),
        (
            "v: !ruby/module Foo",
            "ERR Tried to load unspecified class: Foo",
        ),
        (
            "v: !ruby/object:BigDecimal 1.5",
            "ERR Tried to load unspecified class: BigDecimal",
        ),
        (
            "v: !ruby/object:Complex 1+2i",
            "ERR Tried to load unspecified class: Complex",
        ),
        (
            "v: !ruby/object:Rational 1/2",
            "ERR Tried to load unspecified class: Rational",
        ),
        (
            "v: !ruby/object:DateTime 2024-01-01 10:00:00",
            "ERR Tried to load unspecified class: DateTime",
        ),
        (
            "v: !ruby/array:Foo [1]",
            "ERR Tried to load unspecified class: Foo",
        ),
        (
            "v: !ruby/array: [1]",
            "ERR undefined method 'allocate' for nil",
        ),
        ("v: !map: {}", "ERR undefined method 'allocate' for nil"),
        (
            "v: !!set {a: 1}",
            "ERR Tried to load unspecified class: Psych::Set",
        ),
        (
            "v: !ruby/hash:Foo {a: 1}",
            "ERR Tried to load unspecified class: Foo",
        ),
        (
            "v: !ruby/hash-with-ivars:Foo {}",
            "ERR Tried to load unspecified class: Foo",
        ),
        (
            "v: !ruby/exception {message: hi}",
            "ERR Tried to load unspecified class: Exception",
        ),
        (
            "v: !ruby/marshalable:Foo {a: 1}",
            "ERR Tried to load unspecified class: Foo",
        ),
        (
            "v: !!omap {a: 1}",
            "ERR Tried to load unspecified class: Psych::Omap",
        ),
        ("v: !!omap [x]", "ERR undefined method 'first' for nil"),
        (
            "v: !!omap [{}]",
            "ERR undefined method 'visit_NilClass' for an instance of Psych::Visitors::ToRuby",
        ),
    ];

    const REGEXPS: &[(&str, &str)] = &[
        ("v: !ruby/regexp /foo/", "{\"v\" => Re(\"foo\", 0)}"),
        ("v: !ruby/regexp /foo/i", "{\"v\" => Re(\"foo\", 1)}"),
        ("v: !ruby/regexp /a b/mix", "{\"v\" => Re(\"a b\", 7)}"),
        ("v: !ruby/regexp /a/xx", "{\"v\" => Re(\"a\", 2)}"),
        ("v: !ruby/regexp /foo/n", "{\"v\" => Re(\"foo\", 32)}"),
        ("v: !ruby/regexp //", "{\"v\" => Re(\"\", 0)}"),
        ("v: !ruby/regexp /a/b/", "{\"v\" => Re(\"a/b\", 0)}"),
        ("v: !ruby/regexp /\\d+/", "{\"v\" => Re(\"\\\\d+\", 0)}"),
        ("v: !ruby/regexp '/a\\b/'", "{\"v\" => Re(\"a\\\\b\", 0)}"),
        (
            "v: !ruby/regexp \"/a\\nb/i\"",
            "{\"v\" => Re(\"a\\nb\", 1)}",
        ),
        ("v: !ruby/regexp \"x\\n/a/m\"", "{\"v\" => Re(\"a\", 4)}"),
        ("v: !ruby/regexp \"/a/i\\nzz\"", "{\"v\" => Re(\"a\", 1)}"),
        (
            "v: !ruby/regexp /foo/u",
            "ERR no implicit conversion of Integer into String",
        ),
        (
            "v: !ruby/regexp foo",
            "ERR no implicit conversion of Integer into String",
        ),
        (
            "v: !ruby/regexp",
            "ERR no implicit conversion of Integer into String",
        ),
        (
            "v: [!ruby/regexp /a/im, !ruby/regexp /a/mi]",
            "{\"v\" => [Re(\"a\", 5), Re(\"a\", 5)]}",
        ),
        (
            "? !ruby/regexp /a/im\n: 1\n? !ruby/regexp /a/mi\n: 2\n",
            "{Re(\"a\", 5) => 2}",
        ),
    ];

    const ANCHORS: &[(&str, &str)] = &[
        (
            "a: &x {k: 1}\nb: *x\n",
            "{\"a\" => {\"k\" => 1}, \"b\" => {\"k\" => 1}}",
        ),
        (
            "a: &x [1, 2]\nb: *x\n",
            "{\"a\" => [1, 2], \"b\" => [1, 2]}",
        ),
        (
            "a: &x 1\nb: &x 2\nc: *x\n",
            "{\"a\" => 1, \"b\" => 2, \"c\" => 2}",
        ),
        ("a: &x !!str 1\nb: *x\n", "{\"a\" => \"1\", \"b\" => \"1\"}"),
        ("v: &a\n", "{\"v\" => nil}"),
        ("&k a: 1\nb: *k\n", "{\"a\" => 1, \"b\" => \"a\"}"),
        (
            "a: *nope\n",
            "ERR An alias referenced an unknown anchor: nope",
        ),
        ("a: *nope\nb: [\n", "SYNTAX"),
        ("---\na: 1\n---\nb: *nope\n", "{\"a\" => 1}"),
        (
            "---\na: 1\n---\n*nope : 1\n",
            "ERR undefined method 'value' for an instance of Psych::Nodes::Alias",
        ),
        (
            "a: é\nb: *unknown\n",
            "ERR An alias referenced an unknown anchor: unknown",
        ),
        (
            "a: 1\r\nb: *nope\r\n",
            "ERR An alias referenced an unknown anchor: nope",
        ),
        (
            "c:\n  <<: *x\n",
            "ERR An alias referenced an unknown anchor: x",
        ),
        (
            "&k a: 1\n*k : 2\n",
            "ERR undefined method 'value' for an instance of Psych::Nodes::Alias",
        ),
        (
            "a: &x [&y 1, *y]\nb: *x\n",
            "{\"a\" => [1, 1], \"b\" => [1, 1]}",
        ),
    ];

    const MERGES: &[(&str, &str)] = &[
        (
            "base: &b\n  x: 1\n  y: 2\nd:\n  <<: *b\n  y: 3\n",
            "{\"base\" => {\"x\" => 1, \"y\" => 2}, \"d\" => {\"x\" => 1, \"y\" => 3}}",
        ),
        (
            "base: &b\n  x: 1\n  y: 2\nd:\n  y: 3\n  <<: *b\n",
            "{\"base\" => {\"x\" => 1, \"y\" => 2}, \"d\" => {\"y\" => 2, \"x\" => 1}}",
        ),
        (
            "a: &a {x: 1, y: 1}\nb: &b {y: 2, z: 2}\nc:\n  <<: [*a, *b]\n",
            "{\"a\" => {\"x\" => 1, \"y\" => 1}, \"b\" => {\"y\" => 2, \"z\" => 2}, \"c\" => {\"y\" => 1, \"z\" => 2, \"x\" => 1}}",
        ),
        (
            "a: &a {x: 1, y: 1}\nb: &b {y: 2, z: 2}\nc:\n  w: 0\n  <<: [*a, *b]\n  x: 9\n",
            "{\"a\" => {\"x\" => 1, \"y\" => 1}, \"b\" => {\"y\" => 2, \"z\" => 2}, \"c\" => {\"w\" => 0, \"y\" => 1, \"z\" => 2, \"x\" => 9}}",
        ),
        (
            "c:\n  <<: {p: 1}\n  q: 2\n",
            "{\"c\" => {\"p\" => 1, \"q\" => 2}}",
        ),
        ("c:\n  <<: 1\n", "{\"c\" => {\"<<\" => 1}}"),
        ("c:\n  <<: [1, 2]\n", "{\"c\" => {\"<<\" => [1, 2]}}"),
        (
            "c:\n  <<: [{a: 1}, 2]\n",
            "{\"c\" => {\"<<\" => [{\"a\" => 1}, 2]}}",
        ),
        ("c:\n  '<<': {a: 1}\n", "{\"c\" => {\"a\" => 1}}"),
        ("c:\n  \"<<\": {a: 1}\n", "{\"c\" => {\"a\" => 1}}"),
        (
            "c:\n  !!str <<: {a: 1}\n",
            "{\"c\" => {\"<<\" => {\"a\" => 1}}}",
        ),
        ("c:\n  ! <<: {a: 1}\n", "{\"c\" => {\"a\" => 1}}"),
        (
            "c:\n  <<: {a: 1}\n  <<: {b: 2}\n",
            "{\"c\" => {\"a\" => 1, \"b\" => 2}}  WARN [\"p:2: `<<` is concealed by line 3\"]",
        ),
        ("c:\n  <<: ~\n", "{\"c\" => {\"<<\" => nil}}"),
        ("c:\n  <<: []\n", "{\"c\" => {}}"),
        (
            "a: &a [1, 2]\nc:\n  <<: *a\n",
            "{\"a\" => [1, 2], \"c\" => {\"<<\" => [1, 2]}}",
        ),
        ("- &a [1, 2]\n- <<: *a\n", "[[1, 2], {\"<<\" => [1, 2]}]"),
        (
            "a: &a {x: 1}\nc:\n  <<: &m {y: 2}\n  z: *m\n",
            "{\"a\" => {\"x\" => 1}, \"c\" => {\"y\" => 2, \"z\" => {\"y\" => 2}}}",
        ),
        (
            "a:\n  - &e {x: 1}\n  - <<: *e\n    y: 2\n",
            "{\"a\" => [{\"x\" => 1}, {\"x\" => 1, \"y\" => 2}]}",
        ),
        (
            "a: &a {x: {p: 1}}\nb:\n  <<: *a\n  x: {q: 2}\n",
            "{\"a\" => {\"x\" => {\"p\" => 1}}, \"b\" => {\"x\" => {\"q\" => 2}}}",
        ),
        (
            "v: !ruby/hash-with-ivars {elements: {<<: {a: 1}, b: 2}}",
            "{\"v\" => {\"a\" => 1, \"b\" => 2}}",
        ),
    ];

    const KEYS: &[(&str, &str)] = &[
        (
            "1: x\n'1': y\n",
            "{1 => \"x\", \"1\" => \"y\"}  WARN [\"p:1: `1` is concealed by line 2\"]",
        ),
        ("1: x\n0x1: y\n", "{1 => \"y\"}"),
        ("yes: x\ntrue: y\n", "{true => \"y\"}"),
        ("1.0: a\n1: b\n", "{1.0 => \"a\", 1 => \"b\"}"),
        ("1.0: a\n1.00: b\n", "{1.0 => \"b\"}"),
        (".nan: a\n.NaN: b\n", "{NaN => \"b\"}"),
        ("null: 1\n~: 2\n", "{nil => 2}"),
        (
            "? [a]\n: 1\n",
            "ERR undefined method 'value' for an instance of Psych::Nodes::Sequence",
        ),
        (
            "{[a]: 1}",
            "ERR undefined method 'value' for an instance of Psych::Nodes::Sequence",
        ),
        (
            "? {a: 1}\n: 2\n",
            "ERR undefined method 'value' for an instance of Psych::Nodes::Mapping",
        ),
    ];

    const DUPLICATES: &[(&str, &str)] = &[
        (
            "a: 1\na: 2\n",
            "{\"a\" => 2}  WARN [\"p:1: `a` is concealed by line 2\"]",
        ),
        (
            "a: 1\nb: 2\na: 3\na: 4\n",
            "{\"a\" => 4, \"b\" => 2}  WARN [\"p:1: `a` is concealed by line 3\", \"p:3: `a` is concealed by line 4\"]",
        ),
        (
            "x:\n  a: 1\n  a: 2\nx: 3\n",
            "{\"x\" => 3}  WARN [\"p:2: `a` is concealed by line 3\", \"p:1: `x` is concealed by line 4\"]",
        ),
        (
            "x:\n  a: 1\n  a: 2\ny:\n  b: 1\n  b: 2\n",
            "{\"x\" => {\"a\" => 2}, \"y\" => {\"b\" => 2}}  WARN [\"p:2: `a` is concealed by line 3\", \"p:5: `b` is concealed by line 6\"]",
        ),
        (
            "'a': 1\na: 2\n",
            "{\"a\" => 2}  WARN [\"p:1: `a` is concealed by line 2\"]",
        ),
        (
            "v: \"x\"\n\"v\": y\n",
            "{\"v\" => \"y\"}  WARN [\"p:1: `v` is concealed by line 2\"]",
        ),
        (
            "a: 1\n? a\n: 2\n",
            "{\"a\" => 2}  WARN [\"p:1: `a` is concealed by line 2\"]",
        ),
        (
            "{a: 1, a: 2}",
            "{\"a\" => 2}  WARN [\"p:1: `a` is concealed by line 1\"]",
        ),
        (
            "a: 1\n\n\n\na: 2\n",
            "{\"a\" => 2}  WARN [\"p:1: `a` is concealed by line 5\"]",
        ),
        (
            "? |\n  key\n: 1\n? |\n  key\n: 2\n",
            "{\"key\\n\" => 2}  WARN [\"p:1: `key\\n` is concealed by line 4\"]",
        ),
        (
            "? &a\n  key\n: 1\nkey: 2\n",
            "{\"key\" => 2}  WARN [\"p:1: `key` is concealed by line 4\"]",
        ),
        (
            "? !!str\n  key\n: 1\n? >\n\n  key\n: 2\n",
            "{\"key\" => 1, \"\\nkey\\n\" => 2}",
        ),
        (
            "- {a: 1, a: 2}\n- {a: 3, a: 4}\n",
            "[{\"a\" => 2}, {\"a\" => 4}]  WARN [\"p:1: `a` is concealed by line 1\", \"p:2: `a` is concealed by line 2\"]",
        ),
        (
            "Style/Foo:\n  Enabled: true\n  Enabled: false\nStyle/Foo:\n  Max: 1\n",
            "{\"Style/Foo\" => {\"Max\" => 1}}  WARN [\"p:2: `Enabled` is concealed by line 3\", \"p:1: `Style/Foo` is concealed by line 4\"]",
        ),
        ("a: 1\na: 2\nb: [\n", "SYNTAX"),
    ];

    const DOCUMENTS: &[(&str, &str)] = &[
        ("", "nil"),
        ("# just a comment\n", "nil"),
        ("# one\n# two\n\n", "nil"),
        ("---\n", "nil"),
        ("--- ~\n", "nil"),
        ("---\na: 1\n---\nb: 2\n", "{\"a\" => 1}"),
        (
            "---\na: 1\n---\nb: 2\nb: 3\n",
            "{\"a\" => 1}  WARN [\"p:4: `b` is concealed by line 5\"]",
        ),
        ("---\na: 1\n---\n[\n", "SYNTAX"),
        ("--- !!str\nfoo\n--- 1\n", "\"foo\""),
        ("x: 1\n...\n---\ny: 2\n", "{\"x\" => 1}"),
        ("a: 1\n...\n", "{\"a\" => 1}"),
        ("a: 1\n...\n...\n--- 2\n", "{\"a\" => 1}"),
        ("%YAML 1.1\n---\na: 1\n", "{\"a\" => 1}"),
        ("- a\n- b\n", "[\"a\", \"b\"]"),
        ("foo", "\"foo\""),
        ("\u{feff}a: 1\n", "{\"a\" => 1}"),
        ("a: 1\r\nb: 2\r\n", "{\"a\" => 1, \"b\" => 2}"),
    ];

    const SYNTAX_ERRORS: &[(&str, &str)] = &[
        (": 1\n: 2\n", "SYNTAX"),
        ("a: 1\n: 2\n", "SYNTAX"),
        ("{a: 1, : 2}", "SYNTAX"),
        ("...\n", "SYNTAX"),
        ("# c\n...\na: 1\n", "SYNTAX"),
        ("a: 1\n...\nb: 2\n", "SYNTAX"),
        ("a: b: c\n", "SYNTAX"),
        ("a:\n\tb: 1\n", "SYNTAX"),
        ("a: 'x\n", "SYNTAX"),
        ("a: [1, 2\n", "SYNTAX"),
        ("v: @foo", "SYNTAX"),
        ("v: %foo", "SYNTAX"),
        ("v: :", "SYNTAX"),
        ("v: ::", "SYNTAX"),
        ("v: [a, b]: c\n", "SYNTAX"),
        ("a: 1:30:\n", "SYNTAX"),
        ("a: ,1\n", "SYNTAX"),
    ];
}
