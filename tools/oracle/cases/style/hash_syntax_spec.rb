# frozen_string_literal: true

# The corrections of EnforcedShorthandSyntax, whose own examples are tagged
# for Ruby 3.1 and so compare no correction here.
RSpec.describe RuboCop::Cop::Style::HashSyntax, :config do
  context 'with always' do
    let(:cop_config) { { 'EnforcedStyle' => 'ruby19', 'EnforcedShorthandSyntax' => 'always' } }

    it 'omits a value that repeats its key' do
      expect_offense(<<~RUBY)
        {foo: foo, bar: bar, baz: qux}
              ^^^ Omit the hash value.
                        ^^^ Omit the hash value.
      RUBY

      expect_correction(<<~RUBY)
        {foo:, bar:, baz: qux}
      RUBY
    end

    it 'wraps the arguments of a call that an expression follows' do
      expect_offense(<<~RUBY)
        foo baz: baz, qux: qux
                           ^^^ Omit the hash value.
                 ^^^ Omit the hash value.
        baz
      RUBY

      expect_correction(<<~RUBY)
        foo(baz:, qux:)
        baz
      RUBY
    end

    it 'wraps the arguments of a call in an `if` condition' do
      expect_offense(<<~RUBY)
        if foo bar: bar
                    ^^^ Omit the hash value.
          baz
        end
      RUBY

      expect_correction(<<~RUBY)
        if foo(bar:)
          baz
        end
      RUBY
    end

    it 'wraps the arguments of a call that is the only statement of an `if`' do
      expect_offense(<<~RUBY)
        if condition
          foo bar: bar
                   ^^^ Omit the hash value.
        end
      RUBY

      expect_correction(<<~RUBY)
        if condition
          foo(bar:)
        end
      RUBY
    end

    it 'wraps the arguments of a call with a block' do
      expect_offense(<<~RUBY)
        foo bar: bar do
                 ^^^ Omit the hash value.
          baz
        end
      RUBY

      expect_correction(<<~RUBY)
        foo(bar:) do
          baz
        end
      RUBY
    end

    it 'leaves a call alone that ends its body' do
      expect_offense(<<~RUBY)
        def m
          x = 1
          foo bar: bar
                   ^^^ Omit the hash value.
        end
      RUBY

      expect_correction(<<~RUBY)
        def m
          x = 1
          foo bar:
        end
      RUBY
    end

    it 'wraps the arguments of an assigned call that an expression follows' do
      expect_offense(<<~RUBY)
        var = foo value: value
                         ^^^^^ Omit the hash value.
        foo(arg)
      RUBY

      expect_correction(<<~RUBY)
        var = foo(value:)
        foo(arg)
      RUBY
    end

    it 'does not wrap when the last pair keeps its value' do
      expect_offense(<<~RUBY)
        buz foo: foo, bar: 'bar'
                 ^^^ Omit the hash value.
        pass
      RUBY

      expect_correction(<<~RUBY)
        buz foo:, bar: 'bar'
        pass
      RUBY
    end

    it 'keeps a value in a modifier form' do
      expect_no_offenses(<<~RUBY)
        baz if foo bar: bar
      RUBY
    end
  end

  context 'with never' do
    let(:cop_config) { { 'EnforcedStyle' => 'ruby19', 'EnforcedShorthandSyntax' => 'never' } }

    it 'writes an omitted value' do
      expect_offense(<<~RUBY)
        def m(if:, bar:)
          {if:, bar:}
                ^^^ Include the hash value.
        end
      RUBY

      expect_correction(<<~RUBY)
        def m(if:, bar:)
          {if:, bar: bar}
        end
      RUBY
    end
  end

  context 'with consistent' do
    let(:cop_config) { { 'EnforcedStyle' => 'ruby19', 'EnforcedShorthandSyntax' => 'consistent' } }

    it 'omits every value when all can be omitted' do
      expect_offense(<<~RUBY)
        {foo:, bar: bar}
                    ^^^ Do not mix explicit and implicit hash values. Omit the hash value.
      RUBY

      expect_correction(<<~RUBY)
        {foo:, bar:}
      RUBY
    end

    it 'writes every value when one cannot be omitted' do
      expect_offense(<<~RUBY)
        {foo:, bar: baz}
         ^^^ Do not mix explicit and implicit hash values. Include the hash value.
      RUBY

      expect_correction(<<~RUBY)
        {foo: foo, bar: baz}
      RUBY
    end

    it 'omits values that all repeat their keys' do
      expect_offense(<<~RUBY)
        {foo: foo, bar: bar}
              ^^^ Omit the hash value.
                        ^^^ Omit the hash value.
      RUBY

      expect_correction(<<~RUBY)
        {foo:, bar:}
      RUBY
    end
  end

  context 'with either_consistent' do
    let(:cop_config) { { 'EnforcedStyle' => 'ruby19', 'EnforcedShorthandSyntax' => 'either_consistent' } }

    it 'accepts values that all repeat their keys' do
      expect_no_offenses(<<~RUBY)
        {foo: foo, bar: bar}
      RUBY
    end

    it 'omits every value when some are omitted' do
      expect_offense(<<~RUBY)
        {foo:, bar: bar}
                    ^^^ Do not mix explicit and implicit hash values. Omit the hash value.
      RUBY

      expect_correction(<<~RUBY)
        {foo:, bar:}
      RUBY
    end
  end
end
