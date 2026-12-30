# Configuration

- [.rubocop.yml](#rubocopyml)
- [rustocop.toml](#rustocoptoml)
- [Settings](#settings)
- [Cop selection](#cop-selection)
- [Ruby version](#ruby-version)
- [Inline directives](#inline-directives)

## .rubocop.yml

rustocop needs no configuration. It reads the config that RuboCop would read,
unless there is a [`rustocop.toml`](#rustocoptoml) or `--config` names
another file:

- the nearest `.rubocop.yml` from the folder of a file up to the project root
  (the folder of the outermost `Gemfile` or `gems.rb`), so a folder with a
  `.rubocop.yml` of its own, such as `spec/`, runs with it;
- else `.config/.rubocop.yml` or `.config/rubocop/config.yml` in the project
  root, `~/.rubocop.yml`, or `$XDG_CONFIG_HOME/rubocop/config.yml`;
- else RuboCop's defaults.

`--config FILE` (`-c`) names the config of every file: a `.rubocop.yml`, or a
`rustocop.toml` when its name ends in `.toml`.

A `.rubocop.yml` means what it means to RuboCop 1.92, which lays it over a
copy of RuboCop's own `config/default.yml`, as RuboCop does:

- **Inheritance.** `inherit_from` (files, globs and `.rubocop_todo.yml`),
  `inherit_gem` and `inherit_mode`, also for lists such as `AllowedNames`.
- **Paths.** `Include` and `Exclude` are relative to the `.rubocop*` file
  that names them, else to the current directory, and can be regexps. An
  `AllCops: Exclude` or a cop's `Exclude` replaces RuboCop's default one
  unless `inherit_mode` merges them, and a parent folder's `AllCops: Exclude`
  joins a config that has an `AllCops` section.
- **Departments.** A department's `Enabled`, `Include`, `Exclude`,
  `AutoCorrect`, `Severity`, `Safe`, `SafeAutoCorrect` and `NewCops`.
- **Severities and safety.** A cop's `Severity` is the severity of its
  offenses, and `AllCops: FailLevel` the lowest severity that makes the exit
  code 1. A cop that `Safe: false` or `SafeAutoCorrect: false` marks unsafe
  is corrected only by `-A`, and `SafeAutoCorrect: true` lets `-a` correct
  an unsafe one.
- **`ActiveSupportExtensionsEnabled` and `StringLiteralsFrozenByDefault`**,
  which the cops that read them follow, as RuboCop's do.
- **New cops.** `Enabled: pending`, and `NewCops` as `enable`, `disable`,
  `pending` or a version.
- **`DisabledByDefault`, `EnabledByDefault` and `Preview`.**
- **Extensions.** The default config of each gem that `plugins` or `require`
  names joins RuboCop's, as it does in RuboCop: rubocop-rails' default
  excludes apply, for example. rustocop has its own copy of
  rubocop-performance's, so that gem need not be installed, and runs the
  Performance cops it has ported. The cops of other extensions do not run,
  but directives may name them, as in RuboCop. Since rustocop cannot tell
  whether such a cop would find something, a disable of one that RuboCop runs is reported as
  unnecessary only when the cop is already disabled there; a disable of
  one that the config turns off is reported as RuboCop reports it.
- **ERB and remote configs.** A config runs through ERB, with `ruby`, in its
  folder. An `inherit_from` URL is fetched with `ruby` into RuboCop's cache
  folder and fetched again after a day, as RuboCop does.
- **The target Ruby version.** A config that is found must target a Ruby
  that RuboCop knows, whether `TargetRubyVersion`,
  `RUBOCOP_TARGET_RUBY_VERSION`, the gemspec or a version file names it.
  A target that RuboCop's parser does not parse ends the run when a Ruby
  file is to be read, as in RuboCop, with a config or without one:
  `ParserEngine: parser_whitequark` takes 3.4 and older, `parser_prism` 3.3
  to 4.1 (and 3.5), and the default engine the first below 3.3 and the second
  from 3.3.
- **Obsolete config.** Renamed, removed and extracted cops and parameters get
  RuboCop's errors and warnings, and a renamed cop's old section still
  applies to it, as do the old names of `AllowedMethods` and
  `AllowedPatterns`.
- **RuboCop's checks.** An unknown cop or department, an empty section, an
  invalid style, or an `Enabled` that is neither a boolean nor `pending`
  stops the run with RuboCop's message, and RuboCop's warnings are printed.

What rustocop leaves out, with a warning on stderr where the config uses it:

- **Parameters without a rustocop [setting](#settings).** The cop runs with
  RuboCop's default for them.
- **An extension's default for a parameter of RuboCop's own cop** that
  rustocop has no setting for.
- **Target Ruby versions before 3.4**, which are checked as 3.4 (see
  [Ruby version](#ruby-version)).
- **An extension whose gem is not found**: its defaults are left out. A
  config that loads such an extension, or a local file with `require`, may
  name a cop that rustocop does not know, as a custom cop would, so that is
  a warning instead of an error. Directives may then name that cop, and any
  cop outside rustocop's departments.

`inherit_gem`, `plugins` and `require` run `ruby` to find their gems, with
Bundler when the project has a `Gemfile`, else with RubyGems. Without Ruby
or without the gem, `inherit_gem` is an error.

## rustocop.toml

An optional `rustocop.toml`, rustocop's own config, is discovered upward from
the current directory to the git root, and takes the place of any
`.rubocop.yml`. Paths in it are relative to the file, and in its globs `*`,
`?` and `[...]` do not match `/`; `**` matches any number of folders. Its
`exclude` adds to RuboCop's default `AllCops: Exclude`.

```toml
exclude = ["bin/**", "spec/fixtures/**"]
ruby_version = "4.0"
plugins = ["rubocop-performance"]
active_support_extensions = true

[cops."Style"]
enabled = false

[cops."Lint/Debugger"]
exclude = ["spec/support/**"]

[cops."Layout/LineLength"]
max = 100
allowed_patterns = ['^\s*#', '\A +(it|describe) ']

[cops."Metrics/MethodLength"]
max = 25

[cops."Style/StringLiterals"]
enforced_style = "double_quotes"
```

`active_support_extensions` is RuboCop's `AllCops:
ActiveSupportExtensionsEnabled` (`false` by default), and
`string_literals_frozen_by_default` its `StringLiteralsFrozenByDefault`
(unset by default).

`plugins` loads RuboCop plugins whose cops rustocop has; so far that is
rubocop-performance. Its `Performance` department and the cops rustocop has
ported then run with the plugin's defaults, as in a `.rubocop.yml` that loads
it; a table for one of its cops not ported yet is an error.

Validation is strict: unknown keys, plugins, cops or departments, invalid
globs and unsupported Ruby versions are errors before any linting. Department
tables accept only `enabled`. Every cop table accepts `enabled`, `exclude`, `include`
and `autocorrect`. `include` is RuboCop's `Include` of a cop: the cop checks only the
files that one of its globs matches, as in

```toml
[cops."Style/StringLiterals"]
include = ["app/**/*", "config/**/*", "lib/**/*", "test/**/*", "Gemfile"]
```

It replaces the paths a cop is fixed to (such as the Gemfiles of the Bundler
cops), but not the paths it is fixed to skip.

`autocorrect = false` is RuboCop's `AutoCorrect: false` of a cop: the cop
reports its offenses, `-a` and `-A` leave them, and `--format json` says they
are not `correctable`. `true`, the default, keeps the cop's corrections, which
is what RuboCop's `always` and `contextual` mean on the command line.

## Settings

A setting has the name of the RuboCop parameter in snake case, and its
meaning. `cargo run --example list_cops -- --settings` prints every setting
the cops declare.

### `max`

A whole number of at least 1, the `Max` of the same cop in RuboCop.
`Layout/LineLength` accepts it, and so do nine Metrics cops: `AbcSize`,
`BlockLength`, `BlockNesting`, `ClassLength`, `CyclomaticComplexity`,
`MethodLength`, `ModuleLength`, `ParameterLists` and `PerceivedComplexity`.
`Metrics/ParameterLists` also
takes `max_optional_parameters` (3, 0 or more) and `count_keyword_args`
(`true`; `false` leaves named keywords out of the count). Every other
parameter of these cops is fixed at RuboCop's default.

### `min_size`

A whole number, 0 or more, the `MinSize` of `Style/SymbolArray` and
`Style/WordArray` (2 by default): a bracketed array with fewer elements is
not reported in their `percent` style.

### Other thresholds

Whole numbers of at least 1, the parameter of the same name in RuboCop.

- `Style/GuardClause`: `min_body_length` (1), the lines that a method's
  final conditional must span beyond its first to be reported. Its
  `allow_consecutive_conditionals` (`false`) accepts such a conditional
  right after another one.
- `Style/HashLikeCase` and `Style/CaseLikeIf`: `min_branches_count` (3), the
  branches a `case` or an `if` chain needs.
- `Style/MultipleComparison`: `comparisons_threshold` (2), the comparisons
  of one variable it needs. Its `allow_method_comparison` (`true`) leaves
  out a comparison with a method call and does not compare a call.

### `enforced_style`

The `EnforcedStyle` of the same cop in RuboCop.

- `Bundler/GemVersion`: `"required"` (the default) or `"forbidden"`, a
  version (or a commit reference) for each gem; its `allowed_gems` names
  gems left alone.
- `Layout/AccessModifierIndentation`: `"indent"` (the default) or
  `"outdent"`: a bare access modifier is one step deeper than the `end` of its
  class, module or block, or as deep as it. While `"outdent"` is set, enabled
  or not, `Layout/IndentationWidth` does not check a leading modifier, and
  `Layout/CommentIndentation` indents a comment above a bare modifier one
  step deeper than the modifier, as in RuboCop.
- `Layout/ArgumentAlignment`, `Layout/ArrayAlignment` and
  `Layout/ParameterAlignment`: `"with_first_argument"`,
  `"with_first_element"` and `"with_first_parameter"` (the defaults) align
  the items of a multi-line call, array or method definition with the first
  one; `"with_fixed_indentation"` indents them one step from the start of the
  line. As in RuboCop, `Layout/FirstArgumentIndentation`,
  `Layout/FirstHashElementIndentation` and `Layout/HashAlignment` follow the
  fixed style of `Layout/ArgumentAlignment` while it is enabled, and
  `Layout/FirstArrayElementIndentation` that of `Layout/ArrayAlignment`.
- `Layout/CaseIndentation`: `"case"` (the default) or `"end"`, the keyword
  that `when` and `in` are as deep as.
- `Layout/EmptyLinesAroundAccessModifier`: `"around"` (the default) or
  `"only_before"`, which wants a blank line before a bare access modifier
  and, after `private` or `protected`, none after it. As in RuboCop, its
  correction adds no blank line at the start or end of a block while
  `Layout/EmptyLinesAroundBlockBody` is enabled.
- `Layout/EndOfLine`: `"native"` (the default, `"lf"` on every platform
  rustocop runs on), `"lf"` or `"crlf"`: the line ending that the first line
  with another one is reported for.
- `Layout/FirstArgumentIndentation`:
  `"special_for_inner_method_call_in_parentheses"` (the default),
  `"special_for_inner_method_call"`, `"consistent"` or
  `"consistent_relative_to_receiver"`: whether a first argument after a line
  break is indented from the start of an inner call (one that is an argument
  of a parenthesized call, of any call, of no call, or every call) instead of
  the previous line.
- `Layout/FirstArrayElementIndentation` and
  `Layout/FirstHashElementIndentation`: `"special_inside_parentheses"` (the
  default), `"consistent"`, or `"align_brackets"` and `"align_braces"`. The
  first element is indented from the first position after a `(` on the line
  of the opening bracket or brace, from the start of that line (`consistent`),
  or from the bracket or brace itself.
- `Layout/IndentationConsistency`: `"normal"` (the default) or
  `"indented_internal_methods"`, which checks the statements between access
  modifiers as separate groups. While it is set, enabled or not,
  `Layout/IndentationWidth` checks the member after `private` or `protected`
  one step deeper than the modifier, in classes, modules and blocks, as in
  RuboCop.
- `Layout/LineEndStringConcatenationIndentation`: `"aligned"` (the default)
  or `"indented"`, for the parts of a string concatenated with backslashes:
  aligned with the first part, or indented one step from its line (or from
  the pair it is the value of).
- `Layout/MultilineMethodCallIndentation`: `"aligned"` (the default),
  `"indented"` or `"indented_relative_to_receiver"`, for a method call that
  continues a chain on a new line.
- `Layout/MultilineOperationIndentation`: `"aligned"` (the default) or
  `"indented"`, for the right operand of a binary operator, `&&` or `||` on
  a new line.
- `Layout/SpaceInsideBlockBraces`: `"space"` (the default) or `"no_space"`,
  inside the braces of a block. Its `space_before_block_parameters` (`true`)
  wants `{ |x|`; `false` wants `{|x|`. Enabled or not, `"no_space"` also
  makes `Layout/SpaceBeforeSemicolon` report `{ ;` and
  `Layout/SpaceAfterSemicolon` accept `;}`, as in RuboCop.
- `Layout/SpaceAroundEqualsInParameterDefault` and
  `Layout/SpaceBeforeBlockBraces`: `"space"` (the default) or `"no_space"`,
  around the `=` of a parameter's default value and before the `{` of a
  block. In the `no_space` style a multi-line block is left alone, as in
  RuboCop. While `Layout/SpaceBeforeBlockBraces` is enabled, its `"no_space"`
  also lets `Layout/SpaceAroundKeyword` accept `super{`, as in RuboCop.
- `Layout/SpaceInsideArrayLiteralBrackets`: `"no_space"` (the default),
  `"space"` or `"compact"`. `Layout/FirstArrayElementLineBreak` and
  `Layout/LineLength` read `"compact"`, as in RuboCop.
- `Layout/SpaceInsideHashLiteralBraces`: `"space"` (the default),
  `"no_space"` or `"compact"` (spaces, except between the braces of nested
  hashes: `{ a: { b: 1 }}`). With `"no_space"`, `Layout/SpaceAfterComma`
  accepts a comma right before `}`, as in RuboCop.
- `Naming/MemoizedInstanceVariableName`:
  `enforced_style_for_leading_underscores`, `"disallowed"` (the default),
  `"required"` or `"optional"`: whether a memoized variable is `@_name`.
- `Style/Alias`: `"prefer_alias"` (the default) or `"prefer_alias_method"`.
- `Style/ClassAndModuleChildren`: `"nested"` (the default) or `"compact"`
  (`class Foo::Bar` instead of a class or module whose body is one class or
  module). `enforced_style_for_classes` and `enforced_style_for_modules` take
  the same values and override it for one kind.
- `Style/ClassMethodsDefinitions`: `"def_self"` (the default) reports
  public methods inside `class << self`; `"self_class"` reports each
  `def self.name`.
- `Style/FormatString`: `"format"` (the default), `"sprintf"` or
  `"percent"` (`String#%`), the one way to format a string.
- `Style/FrozenStringLiteralComment`: `"always"` (the default), the comment
  is set to `true` or `false`; `"always_true"`, it is set to `true`; or
  `"never"`, there is none.
- `Lint/InheritException`: `"standard_error"` (the default) or
  `"runtime_error"`, the class to inherit from instead of `Exception`.
- `Style/EmptyMethod`: `"compact"` (the default) puts an empty method on one
  line (`def foo; end`); `"expanded"` puts its `end` on the next line.
- `Naming/BlockForwarding`: `"anonymous"` (the default) or `"explicit"`,
  which names an anonymous `&` parameter and its forwards `&block`. While
  this cop is enabled, `"explicit"` also stops `Style/ArgumentsForwarding`
  from making a block argument anonymous, as in RuboCop.
- `Style/AndOr`: `"conditionals"` (the default), which reports `and` and `or`
  in conditions, or `"always"`.
- `Style/CommandLiteral`: `"backticks"` (the default), `"percent_x"` or
  `"mixed"` (backticks on one line, `%x` across lines). With the default
  `allow_inner_backticks = false`, a command that contains a backtick takes
  `%x` in every style but `percent_x`.
- `Style/EmptyElse`: `"both"` (the default), `"empty"` or `"nil"`: whether an
  `else` with no body, with only `nil`, or either is reported.
  `allow_comments = true` accepts one with a comment on a line from the first
  `else` or `elsif` to the `end`.
- `Style/HashSyntax`: `"ruby19"` (the default), `"hash_rockets"`,
  `"no_mixed_keys"` or `"ruby19_no_mixed_keys"`.
- `Style/MagicCommentFormat`: `"snake_case"` (the default) or
  `"kebab_case"`, the separator in magic comment directives.
  `directive_capitalization` is `"lowercase"` (the default) or `"uppercase"`;
  `value_capitalization`, unset by default, checks the values too.
- `Style/NumericPredicate`: `"predicate"` (the default, `x.zero?`) or
  `"comparison"` (`x == 0`).
- `Style/RescueStandardError`: `"explicit"` (the default), a `rescue`
  names its error class, or `"implicit"`, a `rescue` of `StandardError`
  alone omits it.
- `Style/SpecialGlobalVars`: `"use_english_names"` (the default,
  `$LOAD_PATH`, `$ERROR_INFO`), `"use_perl_names"` (`$:`, `$!`) or
  `"use_builtin_english_names"` (Perl names, except `$LOAD_PATH`,
  `$LOADED_FEATURES` and `$PROGRAM_NAME`). With `require_english` (`true`, the
  default), the correction to English names also adds `require 'English'`.
- `Style/StringLiterals`: `"single_quotes"` (the default) or
  `"double_quotes"`. `Style/EmptyLiteral`, `Style/EmptyHeredoc` and
  `Style/RedundantRegexpArgument` write a string in the quotes of this style,
  and in single quotes when this cop is disabled, as in RuboCop.
- `Style/StringLiteralsInInterpolation`: the same two values, for the strings
  inside `#{}`. It does not follow `Style/StringLiterals`.
- `Style/ItBlockParameter`: `"allow_single_line"` (the default) reports a
  block that reads `_1` alone and a multi-line block that reads `it`;
  `"only_numbered_parameters"` reports only the first, `"always"` also a
  block's only named parameter, and `"disallow"` every read of `it`.
- `Style/QuotedSymbols`: the same two values, or `"same_as_string_literals"`.
  Without a setting it has the style of `Style/StringLiterals`, and single
  quotes when that cop is disabled.
- `Style/SymbolArray` and `Style/WordArray`: `"percent"` (the default),
  `%i[]` and `%w[]`, or `"brackets"`, `[:a, :b]` and `['a', 'b']`. The
  delimiters they write are those of
  [`preferred_delimiters`](#preferred_delimiters); `Style/WordArray` also
  takes [`word_regex`](#word_regex).
- `Style/TernaryParentheses`: `"require_no_parentheses"` (the default),
  `"require_parentheses"` or `"require_parentheses_when_complex"`, for the
  condition of a ternary. While it is enabled with one of the last two,
  `Style/RedundantParentheses` accepts parentheses on a ternary, as in
  RuboCop.
- `Style/EndlessMethod`: `"allow_single_line"` (the default) reports an
  endless method over several lines, `"allow_always"` none and `"disallow"`
  every one. RuboCop's `"require_single_line"` and `"require_always"` are not
  offered. As in RuboCop, `Style/SingleLineMethods` does not correct to an
  endless method in the `"disallow"` style.
- `Style/Lambda`: `"line_count_dependent"` (the default: `->` on one line,
  `lambda` over several), `"lambda"` or `"literal"` (`->`) for all lambdas.
- `Style/MutableConstant`: `"literals"` (the default) reports a mutable
  literal assigned to a constant; `"strict"` reports any value that is not
  known to be immutable.
- `Style/NumberedParameters`: `"allow_single_line"` (the default) or
  `"disallow"`.
- `Style/RegexpLiteral`: `"slashes"` (the default), `"percent_r"` or `"mixed"`
  (slashes on one line, `%r` over several); `allow_inner_slashes` (`false`)
  lets slashes hold an escaped slash.
- `Style/PercentQLiterals`: `"lower_case_q"` (the default: `%q` unless
  `%Q` is needed) or `"upper_case_q"` (`%Q` wherever it reads the same).
- `Style/BarePercentLiterals`: `"bare_percent"` (the default: `%()` over
  `%Q()`) or `"percent_q"` (`%Q()` over `%()`).
- `Style/NumericLiteralPrefix`: `enforced_octal_style` is `"zero_with_o"` (the
  default: `0o17`) or `"zero_only"` (`017`).
- `Style/UnlessLogicalOperators`: `"forbid_mixed_logical_operators"` (the
  default) or `"forbid_logical_operators"`, which reports any `&&`, `||`,
  `and` or `or` that is the condition of an `unless`.
- `Style/AccessorGrouping`: `"grouped"` (the default) or `"separated"`, one
  attribute per `attr_reader` (and the other accessor methods).
- `Style/ClassCheck`: `"is_a?"` (the default) or `"kind_of?"`.
- `Style/PreferredHashMethods`: `"short"` (the default: `key?`, `value?`) or
  `"verbose"` (`has_key?`, `has_value?`).
- `Style/HashAsLastArrayItem`: `"braces"` (the default) or `"no_braces"`, for
  a hash that ends an array.

### `enforced_style_align_with`

The `EnforcedStyleAlignWith` of `Layout/EndAlignment`: `"keyword"` (the
default), `"variable"` or `"start_of_line"`. As in RuboCop,
`Layout/ElseAlignment`, `Layout/IndentationWidth` and the correction of
`Style/ConditionalAssignment` follow it, even while `Layout/EndAlignment` is
disabled.

`Layout/BeginEndAlignment` and `Layout/DefEndAlignment` take the same key:
`"start_of_line"` (the default) aligns the `end` with the start of the
line, `"begin"` and `"def"` with the keyword, also after a modifier such as
`private def`. As in RuboCop, `Layout/IndentationWidth` then indents the body
of such a definition from `def`, enabled or not. `Layout/RescueEnsureAlignment`
aligns `rescue` and `ensure` with the start of the line that opens their body
while `Layout/BeginEndAlignment` is enabled with `"start_of_line"`; otherwise,
as in RuboCop, with the `begin`, `def` or other node that opens it, or for a
block with the start of its call's last line.

### `enforced_style_for_empty_brackets` and `enforced_style_for_empty_braces`

The spacing inside empty brackets of `Layout/SpaceInsideArrayLiteralBrackets`
and inside empty braces of `Layout/SpaceInsideBlockBraces` and
`Layout/SpaceInsideHashLiteralBraces`: `"no_space"` (the default) or
`"space"`. For `Layout/SpaceBeforeBlockBraces`, `enforced_style_for_empty_braces`
is the space before empty braces: `"space"` (the default) or `"no_space"`.

### `enforced_style_for_multiline`

The `EnforcedStyleForMultiline` of `Style/TrailingCommaInArguments`,
`Style/TrailingCommaInArrayLiteral` and `Style/TrailingCommaInHashLiteral`,
for a comma after the last argument, element or pair:

- `"no_comma"` (the default): never.
- `"comma"`: when each item of a multi-line list is on its own line.
- `"consistent_comma"`: in every multi-line list (but not after the
  arguments of a call that end on the line of its method name).
- `"diff_comma"`: in a multi-line list whose last item is followed by a line
  break.

### `allow_multiple_return_values` and `allow_as_expression_separator`

`true` or `false` (the default). `Style/RedundantReturn` accepts a `return`
of several values (`return 1, 2`) with `allow_multiple_return_values`;
`Style/Semicolon` accepts a semicolon between two expressions on a line
(`x = 1; y = 2`) with `allow_as_expression_separator`.

### Other `true` or `false` settings

The parameter of the same name in RuboCop, with RuboCop's default.

- `Bundler/OrderedGems` and `Gemspec/OrderedDependencies`:
  `consider_punctuation` (`false`) sorts with `-` and `_` instead of
  ignoring them, and `treat_comments_as_group_separators` (`true`) false
  keeps the comment lines above a declaration with it, so they no longer
  start a new group and move along when it is reordered.
- `Layout/EmptyLineBetweenDefs`: `empty_line_between_method_defs`,
  `empty_line_between_class_defs` and `empty_line_between_module_defs`
  (`true`) choose the definitions it separates, and
  `allow_adjacent_one_line_defs` (`true`) accepts one-line definitions that
  follow each other.
- `Layout/FirstArrayElementLineBreak`, `Layout/FirstHashElementLineBreak`,
  `Layout/FirstMethodArgumentLineBreak`, `Layout/FirstMethodParameterLineBreak`,
  `Layout/MultilineArrayLineBreaks`, `Layout/MultilineHashKeyLineBreaks`,
  `Layout/MultilineMethodArgumentLineBreaks` and
  `Layout/MultilineMethodParameterLineBreaks`: `allow_multiline_final_element`
  (`false`) accepts a last element that starts on the line of the others and
  spans several lines.
- `Lint/DuplicateBranch`: `ignore_literal_branches` and
  `ignore_constant_branches` (both `false`) leave out branches whose body is
  a literal (of literals) or a constant.
- `Lint/AssignmentInCondition`: `allow_safe_assignment` (`true`) accepts an
  assignment in its own parentheses, `if (line = gets)`; without it, that is
  reported too and nothing is corrected.
- `Lint/UnusedMethodArgument`: `allow_unused_keyword_arguments` (`false`),
  `ignore_empty_methods` (`true`) and `ignore_not_implemented_methods`
  (`true`, a body that raises `NotImplementedError`).
- `Naming/InclusiveLanguage`: `check_identifiers`, `check_constants`,
  `check_variables`, `check_symbols`, `check_comments` and `check_filepaths`
  (all `true`) and `check_strings` (`false`, string, heredoc, regexp and
  command text) choose what the cop reads. Its terms are RuboCop's three
  defaults.
- `Naming/PredicateMethod`: `allow_bang_methods` (`false`) leaves methods
  whose names end with `!` alone, and `mode` is `"conservative"` (the
  default), where a return value of an unknown method or `super` keeps the
  cop quiet, or `"aggressive"`. Its `allowed_methods` (`["call"]`) and
  `allowed_patterns` name methods it leaves alone.
- `Performance/Sum`: `only_sum_or_with_initial_value` (`false`) leaves
  `inject(:+)` without an initial value alone, and `safe_auto_correct`
  (`false`) lets `-a` make the cop's corrections, without those of `inject`
  without an initial value, which `-A` then leaves out too.
- `Performance/RedundantEqualityComparisonBlock`: `allow_regexp_match`
  (`true`) leaves blocks alone that compare with `=~` or `match?`.
- `Style/AccessModifierDeclarations`: `allow_modifiers_on_symbols`,
  `allow_modifiers_on_attrs` and `allow_modifiers_on_alias_method` (`true`)
  accept `private :a`, `private attr_reader :a` and `private alias_method
  :a, :b`. Without one, such a modifier is reported, and a modifier of
  symbols moves the definitions it names under a bare modifier. RuboCop's
  `inline` style is not offered.
- `Style/ArgumentsForwarding`: `use_anonymous_forwarding` (`true`) suggests
  the anonymous `*`, `**` and `&` forwarding; without it, only `...`.
- `Style/ParenthesesAroundCondition`: `allow_safe_assignment` (`true`) keeps
  the parentheses of `if (a = b)`, as does Lint/AssignmentInCondition's
  `allow_safe_assignment` while that cop is enabled, as in RuboCop;
  `allow_in_multiline_conditions` (`false`) keeps those of a condition over
  several lines, and while this cop is enabled `Style/RedundantParentheses`
  keeps those around a logical expression over several lines, as in RuboCop.
- `Style/SoleNestedConditional`: `allow_modifier` (`false`) accepts a nested
  conditional when either level is a modifier `if` or `unless`.
- `Style/StringLiterals`: `consistent_quotes_in_multiline` (`false`) checks
  a concatenation (`'a' \⏎ 'b'`) or a literal over several lines as a whole,
  and not the strings in it: "Inconsistent quote style." when its parts open
  with different quotes, or the style's message when they all have the other
  quotes and could change. Neither is corrected.
- `Style/TernaryParentheses`: `allow_safe_assignment` (`true`) accepts
  `(a = b) ? c : d`; without it, such a condition is reported in every style
  and not corrected.

### `enforced_shorthand_syntax`

The `EnforcedShorthandSyntax` of `Style/HashSyntax`: `"either"` (the default)
accepts `{ a: }` and `{ a: a }`, `"always"` omits a value that repeats its key,
`"never"` writes every value, `"consistent"` omits every value of a hash when
all of them can be omitted and writes them all otherwise, and
`"either_consistent"` only keeps a hash from mixing the two forms. As in
RuboCop, a correction that omits a value wraps the arguments of a call
without parentheses in them where the next line could otherwise continue the
call, and no value is omitted in a hash that hash rockets are enforced for.

### `min_digits` and `strict`

### `min_digits`, `strict` and `allow_if_method_is_empty`

`Style/NumericLiterals` groups the digits of a number with at least
`min_digits` characters (5); `strict = true` also rejects a short last group
(`10_000_00`), and `allowed_patterns` (regular expressions matched against
the whole integer part) exempts numbers. `Style/SingleLineMethods` reports an
empty one-line method too with `allow_if_method_is_empty = false`; while that
cop is enabled, `Style/EmptyMethod`'s `compact` style then reports nothing,
as in RuboCop.

### `enforced_hash_rocket_style`, `enforced_colon_style` and `enforced_last_argument_hash_style`

The alignment of `Layout/HashAlignment`, for pairs with `=>` and with a
colon: `"key"` (the default) aligns the keys, `"separator"` the separators
(keys right-aligned) and `"table"` keys, separators and values. Each takes one
style or a list of them, as in RuboCop: with a list, the style that the hash
breaks least is reported. `enforced_last_argument_hash_style` is
`"always_inspect"` (the default), `"always_ignore"`, `"ignore_implicit"` or
`"ignore_explicit"`: which hashes that end a call's arguments are left alone,
none, all, those without braces or those with braces.

As in RuboCop, `Layout/FirstHashElementIndentation` indents a hash whose
separators are aligned by its longest key, and `Layout/ArgumentAlignment` and
`Layout/FirstArgumentIndentation` leave the pairs of such a hash to
`Layout/HashAlignment`. When `enforced_hash_rocket_style` includes `"table"`,
enabled or not, `Layout/SpaceAroundOperators` leaves the `=>` of a hash whose
pairs are not on one line to `Layout/HashAlignment`, as RuboCop does.

### Comment and spacing allowances

`true` or `false`, the `Allow…` parameters of the same cop in RuboCop.

- `Layout/LeadingCommentSpace`, all `false` by default, accepts a comment
  without a space after `#` when it is a Doxygen `#*` comment
  (`allow_doxygen_comment_style`), a `#ruby` comment in a `Gemfile`
  (`allow_gemfile_ruby_comment`), an RBS::Inline `#:`, `#[…]` or `#|`
  annotation (`allow_rbs_inline_annotation`), a Steep `#$` or `#:`
  annotation (`allow_steep_annotation`), or a YARD `#-` block separator
  (`allow_yard_comment_block_separator`).
- `Layout/ExtraSpacing` accepts extra spaces that align a token with the line
  above or below with `allow_for_alignment` (`true` by default), and extra
  spaces before a trailing comment with `allow_before_trailing_comments`
  (`false` by default). Its `ForceEqualSignAlignment` stays `false`.
- `Layout/TrailingWhitespace` accepts trailing blanks inside heredoc bodies
  with `allow_in_heredoc` (`false` by default).

### The accessors of `Style/TrivialAccessors`

`true` or `false`, the parameters of the same name in RuboCop:
`exact_name_match` (on by default) reports only an accessor named after its
instance variable, `allow_predicates` (on) accepts a reader ending in `?`,
`allow_dsl_writers` (on) accepts a writer whose name does not end in `=`, and
`ignore_class_methods` (off) accepts singleton methods. An accessor that one
of these lets through is reported without a correction when it has no
`attr_` form.

### `preferred_delimiters`

The `PreferredDelimiters` of `Style/PercentLiteralDelimiters`: a table from a
kind of percent literal (`"%"`, `"%i"`, `"%I"`, `"%q"`, `"%Q"`, `"%r"`,
`"%s"`, `"%w"`, `"%W"`, `"%x"`) or `"default"` to two ASCII characters, the
opening and closing delimiter. As a `.rubocop.yml` does, it is laid over
RuboCop's default table: a kind without an entry keeps `[]` (word and symbol
arrays) or `{}` (regexps), and any other kind takes `default`, which is `()`
unless the table names it.

```toml
[cops."Style/PercentLiteralDelimiters"]
preferred_delimiters = { default = "[]", "%r" = "!!" }
```

The cops that write a percent literal use these delimiters, enabled or not,
as in RuboCop: `Style/RegexpLiteral` for `%r`, `Style/CommandLiteral` for
`%x`, `Style/WordArray` for `%w` and `%W`, and `Style/SymbolArray` for `%i`
and `%I`.

### Lists of names

A list of strings, the same parameter of the cop in RuboCop.

- `Naming/PredicatePrefix`: `name_prefix` (the prefixes of predicate names,
  `["is_", "has_", "have_", "does_"]`), `forbidden_prefixes` (those a
  predicate drops, the same four; each must also be in `name_prefix`),
  `allowed_methods` (`["is_a?"]`) and `method_definition_macros`
  (`["define_method", "define_singleton_method"]`, the calls whose symbol
  names a method). `use_sorbet_sigs = true` checks only methods whose Sorbet
  `sig` returns `T::Boolean`.
- `Lint/SafeNavigationChain`: `allowed_methods` (`present? blank? presence try
  try! in?`), methods that may follow `&.` like those `nil` answers.
- `Style/SymbolProc`: `allowed_methods` (`["define_method"]`) and
  `allowed_patterns` (regular expressions), the methods whose blocks are left
  alone, also `super` and `lambda`; `allow_methods_with_arguments` and
  `allow_comments` (both `false`) leave a block alone when its method has
  arguments, or when it holds a comment.
- `Lint/AmbiguousBlockAssociation`: `allowed_methods` and `allowed_patterns`
  (both empty): an inner call with one of these names, or whose source one of
  the regular expressions matches (`change`, `data.map`), is left alone.
- `Style/BlockDelimiters`: `allowed_methods` (`["lambda", "proc", "it"]`)
  and `allowed_patterns` (none): the blocks of these methods are left alone.
  A `->` literal is `lambda` and a `super` call is `super`, as in RuboCop, so
  without `"lambda"` in the list a multi-line `-> { }` is reported too.
- `Style/FormatStringToken`: `allowed_methods` and `allowed_patterns` (both
  empty): the strings inside a call of these methods (the nearest one around
  the string) are left alone. Its other settings are `enforced_style`
  (`"annotated"`, the default, `"template"` or `"unannotated"`),
  `max_unannotated_placeholders_allowed` (1, a whole number from 0) and
  `mode` (`"aggressive"`, the default, or `"conservative"`, which checks
  only the format strings of `format`, `sprintf`, `printf` and `%`).
- `Naming/MethodParameterName`: `allowed_names` (`as at by cc db id if in io
  ip of on os pp to`) and `forbidden_names` (none), with `min_name_length`
  (3, a whole number) and `allow_names_ending_in_numbers` (`true`).
- `Style/CommentAnnotation`: `keywords` (`TODO FIXME OPTIMIZE HACK REVIEW
  NOTE`), the annotation keywords, which `Style/Documentation` and
  `Style/DocumentationMethod` also do not count as documentation, as in
  RuboCop. `require_colon = false` wants `# TODO note` instead of
  `# TODO: note`.
- `Style/GlobalVars`: `allowed_variables` (none), globals allowed besides
  Ruby's own, written with their `$`.
- `Style/OptionalBooleanParameter`: `allowed_methods`
  (`["respond_to_missing?"]`).
- `Style/ReturnNilInPredicateMethodDefinition`: `allowed_methods` and
  `allowed_patterns` (regular expressions), both none.
- `Style/MethodCallWithArgsParentheses`, in its fixed `require_parentheses`
  style: `allowed_methods` and `allowed_patterns` (none), the calls that may
  omit parentheses; `ignore_macros` (`true`) leaves macros alone, except
  `included_macros` and those matching `included_macro_patterns`.
- `Naming/ClassAndModuleCamelCase`: `allowed_names` (`["module_parent"]`),
  joined into one regular expression as in RuboCop and removed from a name
  before it is checked for underscores.
- `Naming/MethodName`: `allowed_patterns` (none), names never reported;
  `forbidden_identifiers` (`__id__ __send__`) and `forbidden_patterns` (none),
  names reported as forbidden.
- `Naming/VariableNumber`: `enforced_style` (`"normalcase"`, `"snake_case"`
  or `"non_integer"`), `check_method_names` and `check_symbols` (`true`),
  `allowed_identifiers` (RuboCop's nine) and `allowed_patterns` (none).
- `Lint/UnusedMethodArgument`: `not_implemented_exceptions`
  (`["NotImplementedError"]`), the exceptions whose `raise` marks a method as
  not implemented.
- `Lint/UselessAccessModifier`: `context_creating_methods` (none), methods
  whose block opens a new visibility scope, such as `concerning`, and
  `method_creating_methods` (none), methods that define a method, such as
  `delegate`.
- `Lint/UselessDefaultValueArgument`: `allowed_receivers` (none), such as
  `"Rails.cache"`, named as RuboCop names them: up to the first constant
  receiver.

### Tables of methods

A table from strings to strings, or to `false` for RuboCop's `nil` (no
entry), laid over the cop's default table as a `.rubocop.yml` is: an entry
replaces the default one of the same key, and the rest stay. A symbol keeps
its colon, as RuboCop tells `:any?` from `"any?"`; `--import-rubocop-config`
writes the entries as `.rubocop.yml` spells them.

```toml
[cops."Style/CollectionMethods"]
enabled = true
preferred_methods = { "reduce" = "inject" }
```

- `Style/CollectionMethods`: `preferred_methods` (`collect` → `map`,
  `collect!` → `map!`, `collect_concat` → `flat_map`, `inject` → `reduce`,
  `detect` → `find`, `find_all` → `select`, `member?` → `include?`). As in
  RuboCop, a method that an entry prefers is no longer replaced itself
  (`"reduce" = "inject"` keeps `inject`). Its `methods_accepting_symbol`
  (`["inject", "reduce"]`) are checked with a final symbol argument, too.
  `Style/MapIntoArray` writes the `map` entry, enabled or not, instead of
  `map`, and `Performance/Detect` the `detect` entry (`find` by default;
  `detect` when the entry is removed) instead of `detect`.
- `Style/InverseMethods`: `inverse_methods` (`:any?` ↔ `:none?`, `:even?` ↔
  `:odd?`, `:==` ↔ `:!=`, `:=~` ↔ `:!~`, `:<` ↔ `:>=`, `:>` ↔ `:<=`) and
  `inverse_blocks` (`:select` ↔ `:reject`, `:select!` ↔ `:reject!`). Each
  entry works both ways, as RuboCop merges a table with its inversion.
- `Style/InvertibleUnlessCondition`: `inverse_methods` (`:!=` → `:==`, `:>` →
  `:<=`, `:<=` → `:>`, `:<` → `:>=`, `:>=` → `:<`, `:!~` → `:=~`, `:zero?` ↔
  `:nonzero?`, `:any?` ↔ `:none?`, `:even?` ↔ `:odd?`).

In these two cops only a symbol key names a method, as in RuboCop, and an
entry without a value (`false`, other than one that drops a default entry)
is left out.

```toml
[cops."Style/InvertibleUnlessCondition"]
enabled = true
inverse_methods = { ":==" = ":!=", ":zero?" = false }
```

### `debugger_methods` and `debugger_requires`

The `DebuggerMethods` and `DebuggerRequires` of `Lint/Debugger`: tables of
groups, each a list of entries (a single string is one), laid over RuboCop's
default groups (`Kernel`, `Byebug`, `Capybara`, `debug.rb`, `Pry`, `Rails`,
`RubyJard`, `WebConsole`; and `debug.rb` with `debug/open` and
`debug/start`). A group set to `false` is dropped; a plain list replaces all
groups. A method entry is a call's dotted chain, `binding.pry` or
`Kernel.binding.pry`; a require entry is the string given to `require`.

```toml
[cops."Lint/Debugger"]
debugger_methods = { SystemHelpers = ["pause_test"], Capybara = false }
```

### `word_regex`

The `WordRegex` of `Style/WordArray`: one regular expression that every
string of a bracketed array must match to be a word. Its default is
`\A(?:\w|\w-\w|\n|\t)+\z`, RuboCop's with Ruby's `\p{Word}` as `\w`; that
default keeps Ruby's own word characters. `--import-rubocop-config` spells
`\p{Word}` as `\w`.

### `allowed_patterns`

`Naming/HeredocDelimiterNaming`'s `forbidden_delimiters` is a list of regular
expressions too: a heredoc label that one of them matches, or that has no
word character, is reported. Without the key, RuboCop's
`/(^|\s)(EO[A-Z]{1}|END)(\s|$)/i` applies, with Ruby's ASCII `\s`.

The `AllowedPatterns` of `Layout/LineLength`: a list of regular expressions,
and a line longer than `max` is accepted when one of them matches it. The
syntax is that of Rust's [`regex`](https://docs.rs/regex/latest/regex/#syntax)
crate, which has no lookaround and no backreferences; a pattern that it cannot
read is an error. `\d`, `\w` and `\s` also match non-ASCII characters, which
they do not in Ruby. As in RuboCop, `Style/IfUnlessModifier` accepts a long
modifier line that one of them matches.

## Cop selection

Precedence, highest first:

1. `--except`
2. a cop named in `--only`, which runs even when it is off
3. per-cop `enabled`
4. department `enabled = false`
5. the cop's default

As in RuboCop, a department only narrows: `enabled = false` on a department
turns its cops off, but `enabled = true` turns on none of the cops that
RuboCop has off by default, and a department in `--only` selects those of its
cops that are on. Such a cop runs only through its own name: its own
`enabled = true`, or the cop named in `--only`. Unknown selectors are errors
with a did-you-mean suggestion where possible, in a run with a file to inspect.
As in RuboCop, a cop may be named without its department, or with another one
(`--only LineLength`): rustocop warns and takes the cop of that name, unless
two departments have one.

The opt-in cops, those that RuboCop leaves off by default, are listed in the
[migration guide](migrating-from-rubocop.md#opt-in-cops).

Cops with a fixed path policy (for example `Style/FrozenStringLiteralComment`
skipping `*.arb` files) keep it even under `--only`, and the policy applies to
`--stdin PATH` as well.

### New cops

```toml
new_cops = "enable"
```

`new_cops` is RuboCop's `AllCops: NewCops`, for the 163 cops that RuboCop
1.92 has `pending`, new cops that it runs only when a config asks for them:

- `"enable"`: they run like any other cop.
- `"disable"`, `"pending"` or no `new_cops`: as in RuboCop, a pending cop runs only when its
  own table says `enabled = true` or `--only` names it. Its department's
  `enabled = true` and a department in `--only` do not enable it, and a
  `# rubocop:disable` comment for it is never reported as unnecessary.

## Ruby version

```toml
ruby_version = "4.0"
```

`ruby_version` names the Ruby version that the code runs on, as
`TargetRubyVersion` does: one that RuboCop knows, from `"2.0"` to `"4.1"`.
Gemspec/RequiredRubyVersion compares with it as given; the rest of rustocop
checks `"3.4"` and `"4.0"`, as below.

Without `ruby_version`, or with a `.rubocop.yml`, the version is the target
that RuboCop finds:

1. `RUBOCOP_TARGET_RUBY_VERSION`;
2. `AllCops: TargetRubyVersion` of a `.rubocop.yml`;
3. the `required_ruby_version` of the project's gemspec: the only `*.gemspec`
   in the first folder that has exactly one, from the config's folder
   (without one, the current directory) up to the project root, the outermost folder
   above the current directory with a `Gemfile` or `gems.rb`;
4. `.ruby-version`, `mise.toml`, `.tool-versions`, then the `RUBY VERSION` of
   `Gemfile.lock` or `gems.locked`, each looked for from the same folder up to
   the root of the file system.

A `.rubocop.yml` that is found must name a version that RuboCop knows, as
RuboCop requires. A version older than 3.4 counts as 3.4, and 3.5 or a version
newer than 4.0 counts as 4.0. When nothing names a version, the version is 3.4.
A version that RuboCop's parser does not read, such as 4.2 or 5.0 in
`.ruby-version`, ends the run with RuboCop's error when a Ruby file is to be
read, with a `rustocop.toml` without `ruby_version` too.

`rustocop --show-ruby-version` prints the version of the run and where it
comes from, and lints nothing:

```console
$ rustocop --show-ruby-version
Ruby 4.0 (4.0 in `.ruby-version`)
```

The version selects three things:

- **The grammar.** With `"4.0"`, a line can start with `&&` or `||`, and
  `private def name = command argument` is valid. With `"3.4"`, both are
  syntax errors, as in Ruby 3.4.
- **The cops that apply.** `Style/ReverseFind` runs only with `"4.0"`, and
  `Lint/RedundantRequireStatement` then also reports `require 'pathname'`.
  `Security/YAMLLoad`, `Lint/ItWithoutArgumentsInBlock`,
  `Lint/UselessElseWithoutRescue` and `Lint/NonDeterministicRequireOrder`
  apply only to Ruby versions older than 3.4, so they report nothing unless
  a directive in the source switches them on.
- **The check of corrected code.** Corrections are validated with the same
  grammar.

## Inline directives

```ruby
binding.pry # rubocop:disable Lint/Debugger -- this line only

# rubocop:disable-next Lint/Debugger
binding.pry # next statement, including all of its lines and heredocs

# rubocop:disable Lint/Debugger
binding.pry
# rubocop:enable Lint/Debugger
```

Both `rubocop:` and `rustocop:` prefixes work. Targets may be full cop names,
names without the department (`Debugger` or `debugger`), departments or `all`.
A name without the department that several cops have, such as
`SelfAssignment`, stops the run, as in RuboCop. `todo` is an alias for
`disable` and `todo-next` for `disable-next`.

- `enable-next Cop` suspends an open disable for the next statement.
- `next -Cop +Other` disables one cop and enables another for the next
  statement.
- `push [+Cop -Other]` saves the open disable state and `pop` restores it.
  Pushes nest; an unmatched `pop` does nothing.

Source `enable` and `enable-next` directives can switch on cops that are off,
within their scope, whatever the target Ruby version. They need the cop's full
name; `enable-next` also takes a department, and `push` and `next` take any of
the names above but `all`. `--only`, `--except`, path policies and exclusions
still take precedence. A multi-line offense is suppressed if any of its
highlighted lines is disabled.

A directive inside a `=begin` comment counts like one at the end of a line of
code: `disable` covers only its own line.
