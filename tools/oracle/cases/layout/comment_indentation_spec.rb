# frozen_string_literal: true

# Layout/AccessModifierIndentation's EnforcedStyle, which the cop reads
# through `for_cop`: with `outdent`, a bare access modifier is less indented.
RSpec.describe RuboCop::Cop::Layout::CommentIndentation, :config do
  context 'when Layout/AccessModifierIndentation is outdent' do
    let(:other_cops) do
      { 'Layout/AccessModifierIndentation' => { 'EnforcedStyle' => 'outdent' } }
    end

    it 'indents a comment above a bare modifier with a comment of its own' do
      expect_offense(<<~RUBY)
        class A
        # Explains what follows.
        ^^^^^^^^^^^^^^^^^^^^^^^^ Incorrect indentation detected (column 0 instead of 2).
        private # helpers

          def bar
          end
        end
      RUBY

      expect_correction(<<~RUBY)
        class A
          # Explains what follows.
        private # helpers

          def bar
          end
        end
      RUBY
    end

    it 'accepts a comment above a call that only starts with a modifier name' do
      expect_no_offenses(<<~RUBY)
        class A
        # Explains what follows.
        private_constant :B
        end
      RUBY
    end
  end

  context 'when Layout/AccessModifierIndentation is outdent but disabled' do
    let(:other_cops) do
      { 'Layout/AccessModifierIndentation' => { 'Enabled' => false, 'EnforcedStyle' => 'outdent' } }
    end

    it 'still indents a comment above a bare modifier' do
      expect_offense(<<~RUBY)
        class A
        # Explains what follows.
        ^^^^^^^^^^^^^^^^^^^^^^^^ Incorrect indentation detected (column 0 instead of 2).
        protected
        end
      RUBY

      expect_correction(<<~RUBY)
        class A
          # Explains what follows.
        protected
        end
      RUBY
    end
  end
end
