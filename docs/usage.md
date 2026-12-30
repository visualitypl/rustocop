# Usage

- [Commands](#commands)
- [Files](#files)
- [Exit codes and severities](#exit-codes-and-severities)
- [Output formats](#output-formats)
- [Continuous integration](#continuous-integration)
- [Editors](#editors)
- [Autocorrection](#autocorrection)

## Commands

```sh
rustocop                           # lint the current directory
rustocop app lib                   # lint specific paths
rustocop --only Lint               # one department or cop (comma-separated)
rustocop --only Style/IpAddresses  # force-enable an opt-in cop
rustocop --except Lint/Debugger
rustocop --format github           # GitHub Actions annotations
rustocop --format offenses         # the number of offenses per cop
rustocop --format json             # RuboCop's JSON, for editor plugins
rustocop -f progress -f json -o rubocop.json  # RuboCop's formats, one to a file
rustocop --fail-level warning      # fail only on warnings and worse
rustocop -L                        # list the files that would be inspected
rustocop -a app lib                # apply safe corrections in place
rustocop -A app lib                # apply unsafe corrections too
rustocop -a --fix-passes 1 app     # apply a single correction pass
cat file.rb | rustocop --stdin file.rb
rustocop --show-ruby-version       # the Ruby version of the run and its source
rustocop -c config/rubocop.yml     # use this config instead of the one found
rustocop --write-baseline          # silence today's offenses in rustocop.toml
rustocop --import-rubocop-config   # write a rustocop.toml from .rubocop.yml
```

As in RuboCop, the options in a file `.rubocop` in the current directory come
first, then those in the environment variable `RUBOCOP_OPTS`, then those on
the command line; both are split into words as a shell does. When an option is
given more than once, the last one counts, also for `--only` and `--except`;
`--format` and `--out` add up. A long option may be cut short while only one
option starts so: `--autocorrect-a` is `--autocorrect-all`.

`rustocop --help` lists every option. These are RuboCop's, and do what they do
in RuboCop: `-f`/`--format` (repeatable), `-o`/`--out`, `--fail-level`,
`--display-only-fail-level-offenses`, `--display-only-correctable`,
`--display-only-safe-correctable`, `-D`/`--[no-]display-cop-names`,
`-E`/`--extra-details`, `-S`/`--display-style-guide`, `-L`/`--list-target-files`,
`-l`/`--lint`, `-x`/`--fix-layout`, `--safe`, `-F`/`--fail-fast`,
`--enable-pending-cops`, `--disable-pending-cops`, `--display-only-failed`,
`--stderr`, `--display-time`, `--editor-mode`, `--no-parallel` and
`-v`/`--version`, which prints rustocop's own. Unlike RuboCop, rustocop
reads `DisplayCopNames`, `ExtraDetails`, `DisplayStyleGuide` and `AutoCorrect`
(for `[Correctable]`) from the run's config rather than each file's. `-P`/`--parallel`, `-C`/`--cache`,
`--cache-root`, `--color`, `--no-color`, `-d`/`--debug`, `--server`,
`--no-server`, `--raise-cop-error`, `--no-exclude-limit` and
`--[no-]auto-gen-enforced-style` are accepted and change nothing; the
deprecated `--auto-correct`, `--safe-auto-correct` and `--auto-correct-all`
work with RuboCop's notice; `-r`/`--require` and `--plugin` are accepted with a warning that
they are not loaded (a config's `plugins` is). `--only` and `--except` are described in
[cop selection](configuration.md#cop-selection); `--write-baseline` and
`--import-rubocop-config` in the
[migration guide](migrating-from-rubocop.md). RuboCop's other options, such as
`--auto-gen-config`, `--show-cops`, `--disable-uncorrectable`, `--diff`,
`--ignore-disable-comments` and `--force-default-config`, are an error.

## Files

Directories are searched for the files of RuboCop's default `AllCops: Include`:
`.rb`, `.rake`, `.ru`, `.gemspec`, `.jbuilder` and the other Ruby extensions,
`Gemfile`, `Rakefile` and the other Ruby file names, or of the config's
`AllCops: Include`, and for the files without an extension whose first line is
a Ruby shebang, such as `bin/setup`. The search skips the config's excludes: by default
RuboCop's, `node_modules/**/*`, `tmp/**/*`, `vendor/**/*` and `.git/**/*`,
relative to the current directory. A directory named runs with its own
`.rubocop.yml` when it has one, and with RuboCop's defaults when no config
applies to it. As in RuboCop, files come in the order they are named, each
directory's sorted by path, a path with a `*` that the shell has not expanded
(`rustocop 'lib/**/*.rb'`) is expanded as Ruby's `Dir[]` does, and a symlinked
file counts as a file. A symlinked directory is entered, unless an exclude
ending in `/**/*` covers the directory it leads to or it leads back to one
that it is in; a file reached under two paths is linted under both, and
corrected under one after the other. Hidden files, and the files of hidden
directories, are taken when `AllCops: Include` matches them: `**/.irbrc`
matches `.irbrc`, and `**/*.rb` matches `lib/.a.rb` but not `.a.rb` or
`.a/b.rb`. A hidden directory that is searched itself, such as `rustocop
.config`, or `rustocop` run in one, yields every Ruby file in it, and of the
excludes only those ending in `/**/*` apply. `.gitignore` plays no part. In
all of this rustocop does as RuboCop does, but that it:

- lints a `Gemfile.lock` or `gems.locked` that is named with the Bundler cops
  that read lock files only, where RuboCop lints it as Ruby;
- reads a Ruby shebang by RuboCop's default `RubyInterpreters` (`ruby`, `rake`
  and `jruby`), not the config's.

A file named on the command line or given to `--stdin` is linted even when the
config excludes it. With `--force-exclusion`, a file named is linted only when
it is a Ruby file, by the extensions and names of `AllCops: Include`, a Ruby
shebang or a match of `AllCops: Include`, and the config of the current
directory does not exclude it; `--stdin` is linted unless excluded. Both are
as in RuboCop. A cop's own excludes always apply.

A file named that does not exist ends the run, as in RuboCop: the files named
before it are linted, and corrected with `-a`, those after it are not, and the
exit code is 2. RuboCop's parallel workers may still correct some of the files
after it, without listing them.

A directive comment with a cop's name that needs its department, such as
`# rubocop:disable SelfAssignment` (Lint or Style), ends the run at its file in
the same way. With `--except Lint` or `--except
Lint/RedundantCopDisableDirective`, as in RuboCop, the run goes on, reports
nothing of that file but the error, and exits with 1.

## Exit codes and severities

| Code | Meaning |
| ---: | --- |
| 0 | No offenses |
| 1 | Offenses remain, of the fail level or above; a syntax error is an offense |
| 2 | Errors: configuration, missing or unreadable files, files that cannot be written, internal cop errors, output that cannot be written |

Other files continue after a file error, and other cops continue after a cop
crash. As in RuboCop, a file with syntax errors gets only those, as offenses of
`Lint/Syntax` with the severity `fatal` (`F`). Severities are RuboCop's defaults: Lint and Security offenses, and
those of the few other cops RuboCop marks so, are warnings (`W`); Metrics
offenses are refactors (`R`); the rest are conventions (`C`). A
`.rubocop.yml` may set a cop's or a department's `Severity` (`info`,
`refactor`, `convention`, `warning`, `error` or `fatal`) and the fail level,
`AllCops: FailLevel`: an offense below it, such as an `info` one by default,
does not make the exit code 1.

When a correction clashes with another one of its cop, as in code nested in code
that the cop corrects, the cop fails there as in RuboCop: the offense waits for
the next pass, a warning on stderr names the cop, and the run exits with 1.

## Output formats

| `--format` | Output |
| --- | --- |
| `text` (default) | One line per offense, as RuboCop prints them |
| `github` | GitHub Actions workflow commands, shown as inline annotations |
| `offenses` | The number of offenses per cop, most first |
| `json` | The schema of RuboCop's `--format json` |
| `progress`, `clang`, `simple`, `quiet`, `emacs`, `files`, `tap`, `worst`, `markdown`, `junit` | RuboCop's formats of these names |

The formats take RuboCop's short names too (`p`, `s`, `j`, `ju` and so on).
Without `--format`, the `AllCops: DefaultFormatter` of a `.rubocop.yml` that
sets it is used.
`text`, `github` and `offenses` are rustocop's own, and differ from RuboCop's
formats of the last two names. `--format` may be given more than once, and
`--out FILE` writes the format before it to a file. RuboCop's `html`, `sarif`,
`fuubar`, `pacman` and `autogenconf` formats are an error.

Every format shows a file's path as RuboCop does: relative to the current
directory when the file is in it, else absolute. RuboCop's formats list the
offenses that `-a` and `-A` corrected, marked `[Corrected]`, as RuboCop does.
More than one format on stdout prints each in full in turn, where RuboCop
interleaves them.
`progress`, `clang` and `tap` show each offense's line with a `^` under it,
which marks one character: an offense records where it starts but not where it
ends, unless it goes on to a later line, when the mark goes to the end of the
line, as in RuboCop. RuboCop's formats, `json` aside, have no place for a file
that could not be read or written, so the error goes to stderr.

The JSON output differs from RuboCop's in these ways:

- An offense records where it starts and not where it ends. Each `location`
  is the one character at the start, so an editor marks that character and
  not the whole expression.
- An offense has no `correction`, where RuboCop lists the edits of a
  correction.
- `metadata` holds `rustocop_version` only, and the summary has an
  `error_count` when there are errors.
- A syntax error is an offense of `Lint/Syntax` with the severity `fatal`, as
  in RuboCop. Read errors and internal errors are strings in the `errors` of
  their file.

## Continuous integration

In GitHub Actions, `--format github` turns every offense into an inline
annotation:

```yaml
- run: rustocop --format github
```

## Editors

With `--format json`, an editor plugin written for RuboCop can run rustocop
when you name it as the executable. It takes the `--force-exclusion` option
that those plugins pass, so a file that the config excludes gets no offenses,
and accepts `--server`, which changes nothing: there is no server. With
`--editor-mode` the cops whose `AutoCorrect` is `contextual`, such as
`Lint/UselessAssignment`, do not correct, and syntax errors do not name the
Ruby version of the parser, as in RuboCop.

```lua
-- Neovim, nvim-lint
require("lint").linters.rubocop.cmd = "rustocop"
```

```vim
" Vim, ALE
let g:ale_ruby_rubocop_executable = 'rustocop'
```

Fix-on-save integrations that run `rubocop -a --stdin` work too. `-a --stdin
PATH` and `-A --stdin PATH` write no file: as in RuboCop, they print the
report, a line of 20 `=` and the corrected source. With `--stderr`, only the
source goes to stdout. With `json` or `junit` as the last `--format`,
only the report is printed.

## Autocorrection

`-a` (also `--fix` or `--autocorrect`) applies the corrections that
`rubocop -a` applies, the ones RuboCop marks safe. `-A` (`--autocorrect-all`)
also applies the ones RuboCop marks unsafe, as `rubocop -A` does. Without one
of these options, files are never written.

```console
$ rustocop -a app
...
1 file inspected, 1 correction applied, 4 offenses remaining
```

As in RuboCop, a correction is applied even where the program could observe
it, for example when it moves a line before a `__LINE__` or changes the bytes
a program reads from its own `DATA` section.

**Passes.** Corrections are applied in passes. Each pass applies its edits to
the source, then lints the result again, so the next pass sees accurate
positions and any corrections the last one made possible. In a pass, the cops
correct in the order of RuboCop's registry. A cop makes all of its corrections
or none: it waits for the next pass when one of its edits clashes with those of
a cop before it, or when it is incompatible with a cop that corrected. The
passes repeat in memory until one changes nothing, and the file is written
once. `--fix-passes N` stops after N passes; `--fix-passes 1` applies exactly
one.

**Guards.** Three guards stop a file whose corrections do not settle: a pass
that restores an earlier version of the file, corrections that nest the code
too deeply to lint, and a limit of 200 passes. Each is reported as an error for
that file, which keeps the last validated version.

**Encodings.** A file with another `encoding` comment than UTF-8 keeps its
encoding when it is corrected. RuboCop writes such a file as UTF-8 without
changing the comment, which changes its strings. A correction that has to
write bytes that are not UTF-8 is left out.

**Writing.** Corrected source is parsed again, then written as RuboCop writes
it: into a new file in the same folder, which replaces the old one. The file
keeps its permissions, a symlink is written through, and a hard link keeps the
old text. Where the folder does not allow a new file, the old one is
overwritten. The correction of `Lint/ScriptPermission` is `chmod +x`,
but not through a symlink; the offense is still reported in that run, as
RuboCop reports it. A file the user may not write is reported as an error and
left as it is. If a pass fails validation, the corrections of the cops that
broke it are left out of that pass, and the next pass tries them again. When
they still break the file at the end, the error names those cops, and the
other cops' corrections still apply. RuboCop writes such corrections even when
they break the file, for example `Style/PerlBackrefs` in `alias $MATCH $&`.
Path exclusions and files with syntax errors are never rewritten. An offense
on a line where its cop is disabled is not corrected, but, as in RuboCop, an
enabled offense's correction applies in full even where it reaches such a
line. As in RuboCop too, `Style/BisectedAttrAccessor` combines a pair of
accessors even where its offense is disabled, and does not mark its offenses
as correctable.
