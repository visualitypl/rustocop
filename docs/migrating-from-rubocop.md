# Migrating from RuboCop

- [Four steps](#four-steps)
- [Importing .rubocop.yml](#importing-rubocopyml)
- [Writing a baseline](#writing-a-baseline)
- [Differences from RuboCop](#differences-from-rubocop)

## Four steps

The output below is from RuboCop's own source, which has a `.rubocop.yml`.

1. See which cops report the most. rustocop reads `.rubocop.yml` as RuboCop
   does, and says which of its settings it does not support yet:

   ```console
   $ rustocop --format offenses
   Warning: rustocop does not support Style/DisableCopsWithinSourceCodeDirective: AllowedCops (in .rubocop.yml); it is ignored.
   Warning: rustocop does not support Naming/InclusiveLanguage: FlaggedTerms (in .rubocop.yml); it is ignored.
   380  Style/DisableCopsWithinSourceCodeDirective
   104  Style/ArgumentsForwarding
   101  Style/RedundantFreeze
   ...

   1778 files inspected, 910 offenses detected
   ```

2. Apply the safe corrections:

   ```console
   $ rustocop -a
   ...
   1778 files inspected, 1134 corrections applied, 630 offenses remaining
   ```

3. A baseline lives in `rustocop.toml`, which takes the place of
   `.rubocop.yml` for rustocop, so import the settings first:

   ```console
   $ rustocop --import-rubocop-config
   Wrote rustocop.toml from .rubocop_todo.yml and .rubocop.yml.
   Not carried over; rustocop has no setting for these:
     plugins
     AllCops: SuggestExtensions, UseProjectIndex
     ...
   ```

4. Write a baseline for the rest:

   ```console
   $ rustocop --write-baseline
   Updated /home/me/rubocop/rustocop.toml: 629 offenses silenced, 7 cops switched off, 31 cops with skipped files.
   ```

A run with the baseline reports nothing, and each entry that you delete from
it brings its offenses back for you to fix.

Without a `.rubocop.yml`, step 1 lints with RuboCop's defaults. On the same
code without a config, rustocop reports 6,083 offenses, about half of them
`Metrics/BlockLength` in the specs; `-a` applies 596 corrections and leaves
5,757 offenses.

## Importing .rubocop.yml

rustocop reads `.rubocop.yml` itself (see
[Configuration](configuration.md#rubocopyml)); the import is for a project
that moves to `rustocop.toml`, for example to keep a
[baseline](#writing-a-baseline). `rustocop --import-rubocop-config` reads the
`.rubocop.yml` in the current directory, or the file that `--config` names,
and the local files that it names in `inherit_from`, such as
`.rubocop_todo.yml`. It writes a `rustocop.toml` next to it and lists the
settings that it does not carry over. A `rustocop.toml` says less than a
`.rubocop.yml`, so the import is not exact: a cop's `Exclude` adds to the
paths RuboCop's defaults skip instead of replacing them, and a cop that the
config makes `pending` is written as switched off.

The import carries over:

- `AllCops: Exclude`, as the top-level `exclude`, which adds to the built-in
  excludes where RuboCop's replaces its defaults;
- `AllCops: TargetRubyVersion`, as `ruby_version`, when RuboCop knows it (2.0
  to 4.1);
- `AllCops: NewCops` when it is `enable`, `disable` or `pending`, as
  [`new_cops`](configuration.md#new-cops);
- `Enabled: true` and `Enabled: false` of a cop or a department, and
  `Enabled: pending` of a cop, which follows `NewCops`;
- `AutoCorrect` of a cop, as `autocorrect = false` when it is `false` or
  `disabled`;
- `Exclude` of a cop;
- `Include` of a cop, when every entry is a relative glob;
- every parameter of a cop that rustocop has as a
  [setting](configuration.md#settings), under its name in snake case
  (`EnforcedStyle` is `enforced_style`), when the value is one the setting
  takes: a style or list of styles, a number, `true` or `false`, a list of
  names, a table, or regexps. Rust's `regex` crate reads a Ruby regexp too
  unless it uses lookaround, an atomic group or a backreference; the import
  lists the patterns it cannot read.

A setting that the config leaves out keeps RuboCop's default, which is
rustocop's too.

It lists everything else: parameters that rustocop has no setting for, cops
that rustocop does not have, `require`, `plugins`, `inherit_gem`, an
`inherit_from` URL, and `Exclude` entries that are absolute paths or regexps.
A setting in `.rubocop.yml` replaces the same setting of an inherited file,
as in RuboCop; `inherit_mode` with `merge: [Exclude]` at the top of a file
joins the `Exclude` lists.

The import never changes an existing config: when a `rustocop.toml` already
exists, it stops with an error.

## Writing a baseline

`rustocop --write-baseline` lints the given paths, or the current directory,
and writes a `rustocop.toml` with one entry per cop that has offenses. A cop
with offenses in at most 15 files gets an `exclude` list of those files, so it
still checks every other file and every new one. A cop with offenses in more
files is switched off with `enabled = false`.

When a `rustocop.toml` already exists, the run uses it and the baseline is
added to it: a cop that has a table there is switched off or gets more
`exclude` paths in that table, and any other cop gets a new table at the end
of the file. Everything else in the file stays as it is, comments included.
A run that reads a `.rubocop.yml`, also the one of a folder such as `spec/`,
stops with an error instead: the `rustocop.toml` it would write takes the
place of the `.rubocop.yml`, so [import](#importing-rubocopyml) the settings
first. The `.rubocop.yml` of a folder that the run does not lint is not read,
and it loses its place to the `rustocop.toml` too.

Syntax errors and file errors are listed and remain, because no config
silences them: the exit code is 1 after a syntax error and 2 after a file that
cannot be read. The option cannot be combined with `-a`, `-A`,
`--stdin`, `--only`, `--except` or `--show-ruby-version`.

## Differences from RuboCop

With the same settings, every cop reports the offenses of its RuboCop 1.92.0
counterpart and makes the same corrections. The
[oracle](../tools/oracle/README.md) checks this against RuboCop's own spec
examples, and [`tools/oracle/baseline.txt`](../tools/oracle/baseline.txt)
lists the known deviations with reasons.

### Configuration

rustocop reads `.rubocop.yml` as RuboCop does, or its own `rustocop.toml`. It
supports a subset of RuboCop's parameters, listed in
[Configuration](configuration.md#settings); every other parameter is fixed at
RuboCop's default, and a `.rubocop.yml` that sets one gets a warning. The
[`.rubocop.yml` section](configuration.md#rubocopyml) lists what else it
leaves out.

### Defaults

rustocop uses RuboCop's defaults: the cops that RuboCop has `pending` run only
with [`new_cops = "enable"`](configuration.md#new-cops), and those that it
ships disabled are opt-in.

### Opt-in cops

56 cops are off unless enabled, as in RuboCop.

<details>
<summary>All opt-in cops</summary>

| Department | Cops |
| --- | --- |
| Bundler | `GemComment`, `GemVersion` |
| Gemspec | `DependencyVersion` |
| Layout | `ClassStructure`, `EmptyLineAfterMultilineCondition`, `FirstArrayElementLineBreak`, `FirstHashElementLineBreak`, `FirstMethodArgumentLineBreak`, `FirstMethodParameterLineBreak`, `HeredocArgumentClosingParenthesis`, `MultilineArrayLineBreaks`, `MultilineAssignmentLayout`, `MultilineHashKeyLineBreaks`, `MultilineMethodArgumentLineBreaks`, `MultilineMethodParameterLineBreaks`, `RedundantLineBreak`, `SingleLineBlockChain` |
| Lint | `ConstantResolution`, `HeredocMethodCallPosition`, `NumberConversion`, `ShadowingOuterLocalVariable`, `UnusedPrivateMethod` |
| Naming | `InclusiveLanguage` |
| Style | `ArrayCoercion`, `ArrayFirstLast`, `AsciiComments`, `AutoResourceCleanup`, `ClassMethodsDefinitions`, `CollectionMethods`, `ConstantVisibility`, `Copyright`, `DateTime`, `DisableCopsWithinSourceCodeDirective`, `DocumentationMethod`, `HashLookupMethod`, `ImplicitRuntimeError`, `InlineComment`, `InvertibleUnlessCondition`, `IpAddresses`, `MethodCallWithArgsParentheses`, `MethodCalledOnDoEndBlock`, `MissingElse`, `MultilineMethodSignature`, `OptionHash`, `RedundantStructKeywordInit`, `RequireOrder`, `ReturnNil`, `Send`, `SingleLineBlockParams`, `StaticClass`, `StringHashKeys`, `StringMethods`, `TopLevelMethodDefinition`, `TrailingCommaInBlockArgs`, `UnlessLogicalOperators`, `YodaExpression` |

</details>

See [cop selection](configuration.md#cop-selection) for how to switch them
on.

### Ruby versions

Source is parsed with Ruby 3.4 grammar by default, or with Ruby 4.0 grammar
when the project declares Ruby 4.0. Older target versions are checked as Ruby
3.4, so cops that apply only to older Rubies report nothing. See
[Ruby version](configuration.md#ruby-version).

### Scope

- **File-local analysis.** Every file is linted on its own and in parallel.
  Checks that look across files in RuboCop work within one file.
- **RuboCop's cops, and rubocop-performance's as they are ported.** A
  config that loads rubocop-performance (`plugins` or `require`) runs the
  Performance cops rustocop has; directives may name the others. The cops of
  other extension gems, such as rubocop-rails and rubocop-rspec, do not run.
- **No server mode or result cache.** Every run is a full lint.
- **JSON output** follows RuboCop's schema with a few
  [differences](usage.md#output-formats).
- **Unsafe corrections** (`-A`) are being ported cop by cop; a cop without
  one reports its offense and leaves the code as it is.
- **Corrections that break the file** are not written. Where RuboCop's
  correction produces invalid Ruby, rustocop applies the other cops'
  corrections and reports the cop whose edits it left out (see
  [Autocorrection](usage.md#autocorrection)).
