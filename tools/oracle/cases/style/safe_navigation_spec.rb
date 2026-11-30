# frozen_string_literal: true

# The `send` ancestors that `unsafe_method_used?` scans, in parser's tree
# (`emit_index` off): compound assignments and multiple-assignment targets
# hold one, a regexp match with named captures does not.
RSpec.describe RuboCop::Cop::Style::SafeNavigation, :config do
  shared_examples 'sends of compound assignments' do
    it 'accepts a check inside the index of an index compound assignment' do
      expect_no_offenses(<<~RUBY)
        h[(x && x.foo)] ||= 1
        h[(x && x.foo)] &&= 1
        h[(x && x.foo)] += 1
        h[(x.foo if x)] ||= 1
      RUBY
    end

    it 'accepts a check inside an index target' do
      expect_no_offenses(<<~RUBY)
        h[(x && x.foo)], b = 1, 2
      RUBY
    end

    it 'registers an offense for a check in the value of a compound assignment' do
      expect_offense(<<~RUBY)
        h[k] ||= (x && x.foo)
                  ^^^^^^^^^^ Use safe navigation (`&.`) instead of checking if an object exists before calling the method.
      RUBY

      expect_correction(<<~RUBY)
        h[k] ||= (x&.foo)
      RUBY
    end

    it 'registers an offense for a check matched against a regexp with named captures' do
      expect_offense(<<~RUBY)
        /(?<n>.)/ =~ (x && x.foo)
                      ^^^^^^^^^^ Use safe navigation (`&.`) instead of checking if an object exists before calling the method.
      RUBY

      expect_correction(<<~RUBY)
        /(?<n>.)/ =~ (x&.foo)
      RUBY
    end

    it 'registers an offense for a modifier `if` matched against a regexp with named captures' do
      expect_offense(<<~RUBY)
        /(?<n>.)/ =~ (x.foo if x)
                      ^^^^^^^^^^ Use safe navigation (`&.`) instead of checking if an object exists before calling the method.
      RUBY

      expect_correction(<<~RUBY)
        /(?<n>.)/ =~ (x&.foo)
      RUBY
    end
  end

  context 'with Lint/SafeNavigationChain enabled' do
    it_behaves_like 'sends of compound assignments'

    it 'registers an offense for a check in the receiver of a compound assignment' do
      expect_offense(<<~RUBY)
        (x && x.foo).bar ||= 1
         ^^^^^^^^^^ Use safe navigation (`&.`) instead of checking if an object exists before calling the method.
      RUBY

      expect_correction(<<~RUBY)
        (x&.foo).bar ||= 1
      RUBY
    end

    it 'registers an offense for a check in the receiver of an attribute target' do
      expect_offense(<<~RUBY)
        (x && x.foo).bar, c = 1, 2
         ^^^^^^^^^^ Use safe navigation (`&.`) instead of checking if an object exists before calling the method.
      RUBY

      expect_correction(<<~RUBY)
        (x&.foo).bar, c = 1, 2
      RUBY
    end
  end

  context 'with Lint/SafeNavigationChain disabled' do
    let(:other_cops) { { 'Lint/SafeNavigationChain' => { 'Enabled' => false } } }

    it_behaves_like 'sends of compound assignments'

    it 'accepts a check in the receiver of a compound assignment or an attribute target' do
      expect_no_offenses(<<~RUBY)
        (x && x.foo).bar ||= 1
        (x && x.foo).bar += 1
        (x && x.foo).bar, c = 1, 2
      RUBY
    end
  end
end
