//! `Style/HashTransformValues` — unsafe hash transformation advice.
use crate::{
    cops::{Cop, NodeContext},
    offense::Offense,
    source::SourceFile,
};
use ruby_prism::Node;
pub struct HashTransformValues;
impl Cop for HashTransformValues {
    fn name(&self) -> &'static str {
        "Style/HashTransformValues"
    }
    fn unsafe_fixes(&self) -> bool {
        true
    }
    fn check_node<'pr>(
        &self,
        node: &Node<'pr>,
        cx: &NodeContext<'_, 'pr>,
        file: &SourceFile,
        out: &mut Vec<Offense>,
    ) {
        super::hash_transform::check(self, false, node, cx, file, out);
    }
}

#[cfg(test)]
mod tests {
    //! RuboCop hash_transform_values_spec.rb (MIT, (c) 2012-26 Bozhidar Batsov).
    use crate::pipeline::lint_str;
    #[test]
    fn exact_locations_messages_and_keyword_hash_values() {
        for (s, desc, line, col, end) in [
            (
                "# comment\n  {}&.each_with_object({}) do |(k,v),h|\n    h[k] = foo(v)\n  end",
                "each_with_object",
                2,
                3,
                4,
            ),
            (
                "wrap do\n  {}.map { |k,v| [k,v.to_s] }.to_h do\n    effect\n  end\nend",
                "map {...}.to_h",
                2,
                3,
                2,
            ),
            (
                "  Hash[{}.collect { |k,v| [k,v.to_s] }]",
                "Hash[_.map {...}]",
                1,
                3,
                1,
            ),
            ("{}.to_h { |k,v| [k, value: v] }", "to_h {...}", 1, 1, 1),
            ("{}.to_h { |k,v| [k, {value: v}] }", "to_h {...}", 1, 1, 1),
        ] {
            let o: Vec<_> = lint_str(s)
                .into_iter()
                .filter(|o| o.cop == "Style/HashTransformValues")
                .collect();
            assert_eq!(o.len(), 1, "{s}");
            assert_eq!(
                (o[0].line, o[0].col, o[0].end_line),
                (line, col, end),
                "{s}"
            );
            assert_eq!(
                o[0].message,
                format!("Prefer `transform_values` over `{desc}`.")
            );
        }
    }

    #[test]
    fn rubocop_corrections() {
        for (source, corrected) in [
            (
                "{a: 1}.each_with_object({}) { |(k, v), h| h[k] = foo(v) }",
                "{a: 1}.transform_values { |v| foo(v) }",
            ),
            (
                "Hash[{a: 1}.map { |k, v| [k, v.to_s] }]",
                "{a: 1}.transform_values { |v| v.to_s }",
            ),
            (
                "{a: 1}.map { |k, v| [k, v.to_s] }.to_h { |a, b| [b, a] }",
                "{a: 1}.transform_values { |v| v.to_s }.to_h { |a, b| [b, a] }",
            ),
            (
                "{a: 1}.map { |k, v| [k, v.to_s] }\n  &.to_h()",
                "{a: 1}.transform_values { |v| v.to_s }",
            ),
            (
                "{a: 1}.to_h { |k, v| [k, a: v] }",
                "{a: 1}.transform_values { |v| { a: v } }",
            ),
            (
                "{a: 1}.to_h { |k, v| [k, <<~X] }\n  #{v}\nX\n",
                "{a: 1}.transform_values { |v| <<~X }\n  #{v}\nX\n",
            ),
        ] {
            crate::cops::testing::assert_correction(&super::HashTransformValues, source, corrected);
        }
    }
}
