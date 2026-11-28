# frozen_string_literal: true

# Shared reference-tool policy: rustocop's fixed settings for RuboCop's
# reference cops. Reference facts come from tools/oracle/*_reference.json;
# the implemented set comes from the live Rust registry.
require "json"
require "open3"

module FixedPolicy
  ROOT = File.expand_path("..", __dir__)
  INVENTORY = JSON.parse(File.read(File.join(ROOT, "tools/oracle/style_reference.json")))
  STYLE = INVENTORY.fetch("cops").to_h { |record| [record.fetch("name"), record] }.freeze
  # Reference facts only, never an admission list: consult these Lint defaults
  # only for names the live registry implements.
  LINT = JSON.parse(File.read(File.join(ROOT, "tools/oracle/lint_reference.json")))
             .fetch("cops").to_h { |record| [record.fetch("name"), record] }.freeze
  LINT_DEFAULTS = LINT.transform_values { |record| record.fetch("upstream_defaults") }.freeze
  TARGET_RUBY = INVENTORY.fetch("fixed_target_ruby").to_f
  # The versions `ruby_version` in rustocop.toml accepts; TARGET_RUBY is the default.
  SUPPORTED_RUBY = [TARGET_RUBY, 4.0].freeze
  # These two unchanged upstream defaults are also explicit existing choices.
  EXISTING_KEYS = %w[AllowMultipleReturnValues AllowAsExpressionSeparator].freeze
  OPTIONS = STYLE.to_h do |name, record|
    defaults = record.fetch("upstream_defaults").select { |key, _| EXISTING_KEYS.include?(key) }
    [name, defaults.merge(record.fetch("fixed_option_overrides"))]
  end.freeze

  # A setting that a cop declares in the Rust registry (`Cop::settings`):
  # its key in rustocop.toml and its kind, which is `count`, `size`,
  # `choice` (one of `choices`), `choices` (one or a list of them), `flag`,
  # `strings`, `delimiters`, `table`, `groups` or `patterns`.
  Declared = Struct.new(:key, :kind, :choices) do
    # `value`, from a RuboCop config, as the value of this setting in a
    # rustocop.toml; nil when the setting cannot say it.
    def toml_value(value)
      # Cops read a choice with `to_sym`; a spec may give the Symbol.
      value = value.to_s if value.is_a?(Symbol) && %w[choice choices].include?(kind)
      case kind
      when "count" then value if value.is_a?(Integer) && value.positive?
      when "size" then value if value.is_a?(Integer) && !value.negative?
      # A cop reads a style with `to_sym`, so a spec may give a symbol.
      when "choice" then value.to_s if (value.is_a?(String) || value.is_a?(Symbol)) && choices.include?(value.to_s)
      when "choices"
        value if Array(value).any? && Array(value).all? { |entry| choices.include?(entry) }
      # Cops test these for truthiness: an unset key is off.
      when "flag" then value ? true : false
      # A spec's map replaces RuboCop's default one, and a `default` entry
      # serves every type it leaves out: name each type.
      when "delimiters"
        return unless value.is_a?(Hash) && value.all? { |k, v| choices.include?(k) && v.is_a?(String) && v.ascii_only? && v.size == 2 }

        types = choices - ["default"]
        value.key?("default") ? types.to_h { |type| [type, value[type] || value["default"]] } : value
      when "strings" then value if value.is_a?(Array) && value.all?(String)
      # A symbol keeps its colon; `nil` is `false`.
      when "table"
        name = ->(v) { v.is_a?(Symbol) ? ":#{v}" : v }
        return unless value.is_a?(Hash) && value.all? { |k, v| [String, Symbol].include?(k.class) && [String, Symbol, NilClass].include?(v.class) }

        value.to_h { |k, v| [name.(k), v.nil? ? false : name.(v)] }
      # A plain list replaces the default groups; a group's nil is `false`.
      when "groups"
        if value.is_a?(Array)
          value if value.all?(String)
        # A group of `false` is empty, as `nil` is.
        elsif value.is_a?(Hash) && value.all? { |k, v| k.is_a?(String) && (v.nil? || v == false || v.is_a?(String) || (v.is_a?(Array) && v.all?(String))) }
          value.transform_values { |v| v || false }
        end
      when "patterns"
        patterns = Array(value).map { |pattern| rust_regex(pattern) }
        patterns unless patterns.include?(nil)
      when "pattern" then rust_regex(value) if value.is_a?(Regexp) || value.is_a?(String)
      end
    end

    private

    # A Ruby regexp, or the source of one, in the syntax of Rust's `regex`
    # crate, as `rust_regex` in src/import.rs gives it.
    # Rejects only lookaround, atomic groups and backreferences;
    # add to the list when a spec has another construct the crate cannot read.
    def rust_regex(pattern)
      source, flags = pattern.is_a?(Regexp) ? [pattern.source, pattern.options] : [pattern.to_s, 0]
      return if source.match?(/\(\?<?[=!]|\(\?>|\\[1-9]|\\k</)

      prefix = { Regexp::IGNORECASE => "(?i)", Regexp::EXTENDED => "(?x)", Regexp::MULTILINE => "(?s)" }
      # Ruby's `\p{Word}` is the `regex` crate's Unicode `\w`.
      source = source.gsub(/\\([pP])\{[Ww]ord\}/) { $1 == 'p' ? '\\w' : '\\W' }
      prefix.select { |flag, _| flags.anybits?(flag) }.values.join + source
    end
  end

  class << self
    # The settings the cops of the live Rust registry declare, by cop name,
    # from the `list_cops` example.
    def declared_settings
      @declared_settings ||= begin
        output, status = Open3.capture2e("cargo", "run", "--quiet", "--offline", "--example", "list_cops",
                                         "--", "--settings", chdir: ROOT)
        raise "fixed_policy: cargo run --example list_cops -- --settings failed:\n#{output}" unless status.success?

        rows = output.lines(chomp: true).reject(&:empty?).map { |line| line.split("\t") }
        rows.group_by(&:first).transform_values do |settings|
          settings.map { |_, key, kind, choices| Declared.new(key, kind, choices.to_s.split(",")) }
        end.freeze
      end
    end

    # The setting that `cop` declares for `key`, a parameter in RuboCop's
    # spelling (`EnforcedStyle` for `enforced_style`).
    def declared_setting(cop, key)
      declared_settings.fetch(cop, []).find { |setting| setting.key.delete("_") == key.downcase }
    end

    # The cops the live Rust registry implements, one name per line from the
    # `list_cops` example.
    def implemented_cops
      @implemented_cops ||= begin
        output, status = Open3.capture2e("cargo", "run", "--quiet", "--offline", "--example", "list_cops", chdir: ROOT)
        raise "fixed_policy: cargo run --example list_cops failed:\n#{output}" unless status.success?

        output.lines.map(&:strip).reject(&:empty?).freeze
      end
    end

    def default_enabled(name)
      return false if name == "Naming/InclusiveLanguage"
      # rustocop's own opt-ins; keep aligned with OPT_IN in src/cops/policy.rs.
      return false if name == "Style/Documentation" || name.start_with?("Metrics/")

      defaults = live_lint_defaults(name)
      return defaults.fetch("Enabled") != false if defaults

      record = STYLE[name]
      !record || (record.fetch("upstream_enabled") != false && name != "Style/FrozenStringLiteralComment")
    end

    def reference_config(implemented)
      implemented.filter_map do |name|
        if STYLE.key?(name)
          [name, OPTIONS.fetch(name).merge("Enabled" => default_enabled(name))]
        elsif live_lint_defaults(name)
          [name, { "Enabled" => default_enabled(name) }]
        end
      end.to_h
    end

    # A fixed-version-inactive cop remains selectable in rustocop, but must not
    # be compared to offenses expected under an unsupported, newer API contract.
    # The Ruby version rustocop runs an example at: the spec's own version
    # when rustocop supports it, otherwise the default.
    def run_ruby(spec_version)
      SUPPORTED_RUBY.include?(spec_version.to_f) ? spec_version.to_f : TARGET_RUBY
    end

    def ruby_mismatch(name, spec_version)
      record = STYLE[name]
      if record
        min = record.fetch("minimum_target_ruby")
        max = record.fetch("maximum_target_ruby")
      elsif %w[Lint/ItWithoutArgumentsInBlock Lint/UselessElseWithoutRescue Lint/NonDeterministicRequireOrder Lint/EmptyInPattern Lint/RedundantDirGlobSort Lint/RefinementImportMethods Lint/SafeNavigationChain].include?(name) && live_lint_defaults(name)
        # Version-gated Lint cops only.
        record = LINT.fetch(name)
        min = record.fetch("minimum_ruby")
        max = record.fetch("maximum_ruby")
      else
        return
      end
      run = run_ruby(spec_version)
      unless supports?(run, min, max)
        bounds = [min && "requires Ruby >= #{min}", max && "requires Ruby <= #{max}"].compact.join(", ")
        return "Ruby applicability: #{name} #{bounds}; rustocop runs this example at #{run}"
      end
      return if supports?(spec_version, min, max)

      "Ruby applicability: spec Ruby #{spec_version} is outside #{name}'s fixed-version applicability"
    end

    def path_allowed?(name, path)
      defaults = if name == 'Bundler/GemFilename' && implemented_cops.include?(name)
                   { 'Include' => %w[**/Gemfile **/gems.rb **/Gemfile.lock **/gems.locked] }
                 elsif %w[Gemspec/AttributeAssignment Gemspec/DuplicatedAssignment Gemspec/OrderedDependencies Gemspec/AddRuntimeDependency Gemspec/DependencyVersion Gemspec/DeprecatedAttributeAssignment Gemspec/RequireMFA Gemspec/RequiredRubyVersion Gemspec/RubyVersionGlobalsUsage].include?(name) && implemented_cops.include?(name)
                   { 'Include' => ['**/*.gemspec'] }
                 elsif name == 'Gemspec/DevelopmentDependencies' && implemented_cops.include?(name)
                   { 'Include' => %w[**/*.gemspec **/Gemfile **/gems.rb] }
                 elsif %w[Bundler/DuplicatedGem Bundler/DuplicatedGroup Bundler/GemComment Bundler/GemVersion Bundler/InsecureProtocolSource Bundler/OrderedGems].include?(name) && implemented_cops.include?(name)
                   { 'Include' => %w[**/*.gemfile **/Gemfile **/gems.rb] }
                 else
                   live_lint_defaults(name) || STYLE.fetch(name, {}).fetch("upstream_defaults", {})
                 end
      includes = defaults.fetch("Include", [])
      # Naming/FileName uses a config-root filename, not a recursive basename glob.
      excludes = name == "Naming/FileName" ? ["Rakefile.rb"] : defaults.fetch("Exclude", [])
      path = path.to_s.sub(%r{\A(?:\./)+}, "")
      match = ->(pattern) { File.fnmatch?(pattern, path, File::FNM_PATHNAME | File::FNM_DOTMATCH) }
      (includes.empty? || includes.any?(&match)) && excludes.none?(&match)
    end

    private

    def live_lint_defaults(name)
      return unless name.start_with?("Lint/") && implemented_cops.include?(name)

      LINT_DEFAULTS.fetch(name)
    end

    def supports?(version, min, max)
      parts = ->(value) { value.to_s.split(".").map(&:to_i) }
      (!min || (parts.call(version) <=> parts.call(min)) >= 0) &&
        (!max || (parts.call(version) <=> parts.call(max)) <= 0)
    end
  end
end
