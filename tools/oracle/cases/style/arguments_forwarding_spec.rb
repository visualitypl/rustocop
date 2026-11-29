# frozen_string_literal: true

# Naming/BlockForwarding's EnforcedStyle, which the cop reads through
# `for_enabled_cop`: `explicit` keeps a block argument named.
RSpec.describe RuboCop::Cop::Style::ArgumentsForwarding, :config do
  context 'when Naming/BlockForwarding is explicit' do
    let(:other_cops) do
      { 'Naming/BlockForwarding' => { 'Enabled' => true, 'EnforcedStyle' => 'explicit' } }
    end

    it 'accepts forwarding only the block' do
      expect_no_offenses(<<~RUBY)
        def foo(&block)
          bar(&block)
        end
      RUBY
    end

    it 'makes the rest anonymous and keeps the block named' do
      expect_offense(<<~RUBY)
        def foo(*args, &block)
                ^^^^^ Use anonymous positional arguments forwarding (`*`).
          bar(*args, &block)
              ^^^^^ Use anonymous positional arguments forwarding (`*`).
        end
      RUBY

      expect_correction(<<~RUBY)
        def foo(*, &block)
          bar(*, &block)
        end
      RUBY
    end

    it 'makes the rest of a command anonymous' do
      expect_offense(<<~RUBY)
        def foo *args, &block
                ^^^^^ Use anonymous positional arguments forwarding (`*`).
          bar *args, &block if baz
              ^^^^^ Use anonymous positional arguments forwarding (`*`).
        end
      RUBY

      expect_correction(<<~RUBY)
        def foo(*, &block)
          bar(*, &block) if baz
        end
      RUBY
    end

    it 'still forwards everything with `...`' do
      expect_offense(<<~RUBY)
        def foo(*args, **kwargs, &block)
                ^^^^^^^^^^^^^^^^^^^^^^^ Use shorthand syntax `...` for arguments forwarding.
          bar(*args, **kwargs, &block)
              ^^^^^^^^^^^^^^^^^^^^^^^ Use shorthand syntax `...` for arguments forwarding.
        end
      RUBY

      expect_correction(<<~RUBY)
        def foo(...)
          bar(...)
        end
      RUBY
    end
  end

  context 'when Naming/BlockForwarding is explicit and pending' do
    let(:other_cops) do
      { 'Naming/BlockForwarding' => { 'Enabled' => 'pending', 'EnforcedStyle' => 'explicit' } }
    end

    it 'keeps the block named' do
      expect_no_offenses(<<~RUBY)
        def foo(&block)
          bar(&block)
        end
      RUBY
    end
  end

  context 'when Naming/BlockForwarding is explicit and disabled' do
    let(:other_cops) do
      { 'Naming/BlockForwarding' => { 'Enabled' => false, 'EnforcedStyle' => 'explicit' } }
    end

    it 'makes the block anonymous' do
      expect_offense(<<~RUBY)
        def foo(&block)
                ^^^^^^ Use anonymous block arguments forwarding (`&`).
          bar(&block)
              ^^^^^^ Use anonymous block arguments forwarding (`&`).
        end
      RUBY

      expect_correction(<<~RUBY)
        def foo(&)
          bar(&)
        end
      RUBY
    end
  end
end
