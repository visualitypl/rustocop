//! Controlled Ruby programs only; no application/corpus execution.
use crate::support::cli::project;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
const SYMBOL: &str = "Style/SymbolArray";
const SAMPLE: &str = "Style/Sample";
fn cli(dir: &Path, args: &[&str], code: i32) -> Output {
    let o = Command::new(env!("CARGO_BIN_EXE_rustocop"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(code), "{args:?}: {o:?}");
    assert!(o.stderr.is_empty() || code == 2, "{o:?}");
    o
}
fn unchanged(dir: &Path, s: &[u8], args: &[&str], code: i32) -> Output {
    let p = dir.join("a.rb");
    fs::write(&p, s).unwrap();
    let time = fs::metadata(&p).unwrap().modified().unwrap();
    let o = cli(dir, args, code);
    assert_eq!(fs::read(&p).unwrap(), s);
    assert_eq!(fs::metadata(&p).unwrap().modified().unwrap(), time);
    o
}
fn fixed_bytes(s: &[u8], only: &str) -> Vec<u8> {
    let d = project();
    fs::write(d.path().join("a.rb"), s).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_rustocop"));
    command.current_dir(d.path());
    if !only.is_empty() {
        command.args(["--only", only]);
    }
    let o = command.args(["--fix", "a.rb"]).output().unwrap();
    assert!(matches!(o.status.code(), Some(0 | 1)), "{o:?}");
    assert!(o.stderr.is_empty(), "{o:?}");
    fs::read(d.path().join("a.rb")).unwrap()
}
fn fixed(s: &str, only: &str) -> String {
    String::from_utf8(fixed_bytes(s.as_bytes(), only)).unwrap()
}
#[test]
fn defaults_capabilities_and_fixed_ruby_api_gate() {
    use rustocop::cops::{
        Registry,
        policy::{DEFAULT_RUBY_VERSION, RubyVersion},
    };
    let r = Registry::new();
    assert_eq!(DEFAULT_RUBY_VERSION, RubyVersion(3, 4));
    for name in [SYMBOL, SAMPLE] {
        let c = r.cops().iter().find(|c| c.name() == name).unwrap();
        assert!(c.default_enabled());
        assert!(c.safe_fixes());
        assert!(c.path_policy().is_none());
        assert_eq!(
            c.ruby_versions().minimum,
            if name == SYMBOL {
                Some(RubyVersion(2, 0))
            } else {
                None
            }
        );
        assert_eq!(c.ruby_versions().maximum, None);
    }
}
#[test]
fn selectors_config_excludes_and_no_write_contract() {
    let d = project();
    for (cop, s) in [(SYMBOL, "[:one, :two]\n"), (SAMPLE, "[42].shuffle.first\n")] {
        let o = unchanged(d.path(), s.as_bytes(), &["a.rb"], 1);
        assert!(String::from_utf8_lossy(&o.stdout).contains(cop));
        unchanged(d.path(), s.as_bytes(), &["--only", cop, "a.rb"], 1);
        unchanged(
            d.path(),
            s.as_bytes(),
            &["--only", cop, "--except", cop, "--fix", "a.rb"],
            0,
        );
        for config in [
            "[cops.Style]\nenabled = false\n".into(),
            format!("[cops.\"{cop}\"]\nenabled = false\n"),
        ] {
            fs::write(
                d.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(config),
            )
            .unwrap();
            unchanged(d.path(), s.as_bytes(), &["--fix", "a.rb"], 0);
            unchanged(d.path(), s.as_bytes(), &["--only", cop, "a.rb"], 1);
        }
        fs::write(
            d.path().join("rustocop.toml"),
            crate::support::cli::with_test_config(format!(
                "[cops.Style]\nenabled = false\n[cops.\"{cop}\"]\nenabled = true\n"
            )),
        )
        .unwrap();
        unchanged(d.path(), s.as_bytes(), &["a.rb"], 1);
        for config in [
            "exclude = [\"a.rb\"]\n".into(),
            format!("[cops.\"{cop}\"]\nexclude = [\"a.rb\"]\n"),
        ] {
            fs::write(
                d.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(config),
            )
            .unwrap();
            unchanged(d.path(), s.as_bytes(), &["--only", cop, "--fix", "a.rb"], 0);
        }
        fs::write(
            d.path().join("rustocop.toml"),
            crate::support::cli::with_test_config(format!(
                "[cops.\"{cop}\"]\nEnforcedStyle = \"brackets\"\n"
            )),
        )
        .unwrap();
        unchanged(d.path(), s.as_bytes(), &["--fix", "a.rb"], 2);
        fs::write(
            d.path().join("rustocop.toml"),
            crate::support::cli::TEST_CONFIG,
        )
        .unwrap();
    }
}
#[test]
fn directives_all_scopes_reenable_clean_and_error_no_write() {
    let d = project();
    for (cop, s) in [(SYMBOL, "[:one, :two]"), (SAMPLE, "[42].shuffle.first")] {
        for prefix in ["rustocop", "rubocop"] {
            for target in [cop, cop.strip_prefix("Style/").unwrap(), "Style", "all"] {
                for source in [
                    format!("# {prefix}:disable {target}\n{s}\n"),
                    format!("# {prefix}:disable-next {target}\n{s}\n"),
                    format!("{s} # {prefix}:disable {target}\n"),
                ] {
                    unchanged(
                        d.path(),
                        source.as_bytes(),
                        &["--only", cop, "--fix", "a.rb"],
                        0,
                    );
                }
            }
            let source = format!("# {prefix}:disable {cop}\n{s}\n# {prefix}:enable {cop}\n{s}\n");
            let o = unchanged(d.path(), source.as_bytes(), &["--only", cop, "a.rb"], 1);
            assert_eq!(
                String::from_utf8_lossy(&o.stdout)
                    .matches(&format!("({cop})"))
                    .count(),
                1
            );
        }
        for (s, code) in [("[]\n", 0), ("(\n", 2)] {
            unchanged(
                d.path(),
                s.as_bytes(),
                &["--only", cop, "--fix", "a.rb"],
                code,
            );
        }
    }
}
#[test]
fn stdin_does_not_write_display_file() {
    use std::{io::Write, process::Stdio};
    let d = project();
    fs::write(d.path().join("a.rb"), "unchanged\n").unwrap();
    for (cop, s) in [(SYMBOL, "[:one,:two]\n"), (SAMPLE, "[].shuffle.first\n")] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rustocop"))
            .current_dir(d.path())
            .args(["--only", cop, "--stdin", "a.rb"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
        let o = child.wait_with_output().unwrap();
        assert_eq!(o.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&o.stdout).contains(cop));
        assert_eq!(
            fs::read_to_string(d.path().join("a.rb")).unwrap(),
            "unchanged\n"
        );
    }
}
#[test]
fn unicode_escapes_become_characters_and_do_not_reach_sibling_arrays() {
    let source = "x = [:\"[\\u4e2d]\", :two]\ny = [:three, :four]\n";
    // As upstream: no encoding to keep in a UTF-8 file.
    let expected = "x = %i[[\u{4e2d}] two]\ny = %i[three four]\n";
    let d = project();
    fs::write(d.path().join("a.rb"), source).unwrap();
    let o = cli(d.path(), &["--only", SYMBOL, "--fix", "a.rb"], 0);
    assert!(String::from_utf8_lossy(&o.stdout).contains("2 corrections"));
    assert_eq!(fs::read_to_string(d.path().join("a.rb")).unwrap(), expected);
    unchanged(
        d.path(),
        expected.as_bytes(),
        &["--only", SYMBOL, "--fix", "a.rb"],
        0,
    );
}
const SERIALIZATION_CASES: [&str; 10] = [
    r#"[:"([)",:two]"#,
    r#"[:"(])",:two]"#,
    r#"[:"([[)",:two]"#,
    r#"[:"(][)",:two]"#,
    r#"[:"([x)",:two]"#,
    r#"[:"\u{e9 f1}",:two]"#,
    r#"[:"A\u4e2d\u6587",:two]"#,
    r#"[:"[\u4e2d\u6587]",:two]"#,
    r#"[:"([\u4e2d\u6587)",:two]"#,
    r#"[:"[]\u4e2d\u6587[]",:two]"#,
];
#[test]
fn cross_delimiter_and_multiglyph_edits_commit_independent_lf_crlf_siblings() {
    for encoding in [
        "UTF-8",
        "US-ASCII",
        "binary",
        "Windows-31J",
        "EUC-JP",
        "ISO-8859-1",
    ] {
        for nl in ["\n", "\r\n"] {
            for literal in SERIALIZATION_CASES {
                let source =
                    format!("# encoding: {encoding}{nl}x={literal}{nl}y=[:three,:four]{nl}");
                let d = project();
                fs::write(d.path().join("a.rb"), &source).unwrap();
                // RuboCop's `(][)` edit does not parse: no correction of the
                // cop is written, and the run reports it.
                if literal == r#"[:"(][)",:two]"# {
                    let o = cli(d.path(), &["--only", SYMBOL, "--fix", "a.rb"], 2);
                    assert!(
                        String::from_utf8_lossy(&o.stdout).contains("failed validation"),
                        "{o:?}"
                    );
                    assert_eq!(fs::read(d.path().join("a.rb")).unwrap(), source.as_bytes());
                    continue;
                }
                // A name that is not ASCII is left as it is in a file of
                // another encoding, which RuboCop recodes to UTF-8 as a whole.
                let x = !literal.contains('\\') || matches!(encoding, "UTF-8" | "binary");
                let code = if x { 0 } else { 1 };
                let o = cli(d.path(), &["--only", SYMBOL, "--fix", "a.rb"], code);
                let corrections = if x { "2 corrections" } else { "1 correction" };
                assert!(
                    String::from_utf8_lossy(&o.stdout).contains(corrections),
                    "{source}: {o:?}"
                );
                let after = fs::read(d.path().join("a.rb")).unwrap();
                assert_ne!(after, source.as_bytes());
                let after_text = String::from_utf8(after.clone()).unwrap();
                assert_eq!(after_text.contains("x=%"), x, "{after_text}");
                assert!(after_text.contains("y=%i[three four]"), "{after_text}");
                assert_eq!(after_text.matches('\n').count(), 3);
                assert!(!after_text.contains('\r'));
                if encoding != "UTF-8" {
                    assert!(after.is_ascii(), "{after_text}");
                }
                unchanged(d.path(), &after, &["--only", SYMBOL, "--fix", "a.rb"], code);
            }
        }
    }
}
fn runtimes() -> Vec<String> {
    let mut out = Vec::new();
    if Command::new("ruby").arg("--version").output().is_ok() {
        out.push("ruby".into());
    }
    if let Ok(ruby) = crate::support::runtime::ruby() {
        out.push(ruby);
    }
    out
}
fn observe(ruby: &str, s: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("program.rb");
    fs::write(&p, s).unwrap();
    let o = Command::new(ruby)
        .current_dir(d.path())
        .arg("-W:deprecated")
        .arg("program.rb")
        .output()
        .unwrap();
    assert!(o.status.success(), "{ruby}: {o:?}");
    (o.stdout, o.stderr)
}
#[test]
fn encoded_symbol_delimiters_use_character_heads_and_uncertain_encoding_edits_are_withheld() {
    // Windows-31J ソ has a backslash trail; Ы has a '[' trail, Ъ a ']'.
    for (encoding, bytes) in [
        ("Windows-31J", vec![0x83, 0x5c]),
        ("Windows-31J", vec![0x84, 0x5b]),
        ("Windows-31J", vec![0x84, 0x5d]),
        ("EUC-JP", vec![0xa4, 0xa2]),
        ("ISO-8859-1", vec![0xe9]),
    ] {
        let mut s = format!("# encoding: {encoding}\nx=[:\"").into_bytes();
        s.extend(&bytes);
        s.extend(
            b"\",:two]\np x.map { |s| [s.to_s.bytes,s.encoding.name,s.equal?(s.to_s.to_sym)] }\n",
        );
        let d = project();
        let o = unchanged(d.path(), &s, &["--only", SYMBOL, "--fix", "a.rb"], 1);
        assert!(String::from_utf8_lossy(&o.stdout).contains(SYMBOL));
        assert_eq!(fixed_bytes(&s, SYMBOL), s);
        for (tail, code) in [
            (b" two|\n".as_slice(), 0),
            (b" two\\ three|\n".as_slice(), 1),
        ] {
            let mut percent = format!("# encoding: {encoding}\nx=%i|").into_bytes();
            percent.extend(&bytes);
            percent.extend(tail);
            unchanged(
                d.path(),
                &percent,
                &["--only", SYMBOL, "--fix", "a.rb"],
                code,
            );
        }
        // The optional miniruby has no loadable legacy codecs. Actual legacy
        // encoding observations use the host Ruby; native 3.4 covers UTF8/binary.
        if Command::new("ruby").arg("--version").output().is_ok() {
            assert_eq!(
                observe("ruby", &s),
                observe("ruby", &fixed_bytes(&s, SYMBOL))
            );
        }
    }
    let s = "# encoding: binary\nx=[:\"\\u4e2d\",:two]\np x.map { |s| [s.to_s.bytes,s.encoding.name] }\n";
    // As upstream, though the symbol is then binary, not UTF-8.
    assert_eq!(
        fixed(s, SYMBOL),
        s.replace(r#"[:"\u4e2d",:two]"#, r"%I[\xE4\xB8\xAD two]")
    );
}
#[test]
fn controlled_sample_corrections_preserve_default_rng_following_draws_and_identity() {
    for ruby in runtimes() {
        for magic in [
            "",
            "# frozen_string_literal: true\n",
            "# frozen_string_literal: false\n",
        ] {
            for array in ["[]", "[42]", "[:one]", "[\"value\"]", "[[42]]", "%i[one]"] {
                for tail in [
                    ".first",
                    ".last",
                    ".at(0)",
                    ".slice(-1)",
                    "[0]",
                    ".first(0)",
                    ".last(0)",
                ] {
                    let s = format!(
                        "{magic}srand(17)\nx={array}.shuffle{tail}\np [x, x.frozen?, x.equal?(\"value\"), x.equal?(:one), x.equal?([]), rand(100000),rand(100000),__LINE__]\nif x.is_a?(String) && !x.frozen?\n  x << \"!\"\n  p x\nend\n"
                    );
                    // srand is deliberately an unknown completed call to the
                    // production proof. Correct the isolated expression, then
                    // insert it into a controlled runtime harness.
                    let before = format!("{array}.shuffle{tail}");
                    let after = fixed(&before, SAMPLE);
                    assert_ne!(before, after);
                    assert_eq!(
                        observe(&ruby, s.as_bytes()),
                        observe(&ruby, s.replace(&before, &after).as_bytes()),
                        "{ruby}: {before}"
                    );
                }
            }
        }
    }
}
#[test]
fn controlled_rng_dispatch_conversion_error_and_evaluation_order_witnesses() {
    for ruby in runtimes() {
        let s = r#"def outcome
  value=yield
  [value,rand(100000),rand(100000)]
rescue => e
  [e.class.name,e.message,rand(100000)]
end
srand(17); a=outcome { [1,2].shuffle.first }
srand(17); b=outcome { [1,2].sample }
p [a,b,a==b]
srand(17); a=outcome { [1,2,3,4,5,6,7,8].shuffle.first }
srand(17); b=outcome { [1,2,3,4,5,6,7,8].sample }
p [a,b,a==b]
raise 'larger-array default RNG witness lost' if a.drop(1)==b.drop(1)
p outcome { [].shuffle.first(-1) }
p outcome { [].sample(-1) }
p outcome { [].shuffle.slice(0,-1) }
p outcome { [].sample(-1) }
class Generator
  attr_reader :trace
  def initialize; @trace=[]; end
  def rand(n); @trace << n; 0; end
end
g=Generator.new; p [[1,2,3].shuffle(random:g).first,g.trace]
g=Generator.new; p [[1,2,3].sample(random:g),g.trace]
trace=[]
a=Object.new
 a.define_singleton_method(:shuffle) { |**kw,&block| trace << [:shuffle,kw,!!block]; [9,8] }
 a.define_singleton_method(:sample) { |*args| trace << [:sample,args]; 7 }
p [a.shuffle.first,a.sample,trace]
trace=[]
p [([trace << 1,trace << 2].shuffle.first {trace << 3}),trace]
"#;
        let o = observe(&ruby, s.as_bytes());
        let text = String::from_utf8(o.0).unwrap();
        assert!(
            text.lines().next().unwrap().ends_with("false]"),
            "{ruby}: {text}"
        );
        assert!(text.contains("negative array size"));
        assert!(text.contains("negative sample number"));
        assert!(text.contains(":shuffle"));
        assert!(text.contains(":sample"));
        assert!(text.contains("[3, 2"), "{ruby}: {text}");
        assert!(text.contains("[1, [3]]"), "{ruby}: {text}");
        assert!(
            text.contains("[1, 2]"),
            "ignored literal block: {ruby}: {text}"
        );
    }
}
