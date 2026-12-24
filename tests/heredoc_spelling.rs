//! CLI, main-parse ownership and controlled string observations.
use crate::support::cli::project;
use rustocop::cops::{
    Cop,
    style::{EmptyHeredoc, RedundantHeredocDelimiterQuotes, RedundantStringEscape},
};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};
const E: &str = "Style/RedundantStringEscape";
const Q: &str = "Style/RedundantHeredocDelimiterQuotes";
const H: &str = "Style/EmptyHeredoc";
const ALL: &str =
    "Style/RedundantStringEscape,Style/RedundantHeredocDelimiterQuotes,Style/EmptyHeredoc";
const CASES: [(&str, &str, &str); 3] = [
    (E, "p \"\\#hi\"\n", "p \"#hi\"\n"),
    (Q, "p <<~'EOS'\n  hi\nEOS\n", "p <<~EOS\n  hi\nEOS\n"),
    (H, "p <<~EOS\nEOS\n", "p \"\"\n"),
];
fn cli(dir: &Path, args: &[&str], status: i32) -> Output {
    let out = crate::support::cli::command()
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(status), "{args:?}: {out:?}");
    out
}
fn unchanged(dir: &Path, name: &str, source: &[u8], status: i32) {
    let path = dir.join("a.rb");
    fs::write(&path, source).unwrap();
    let mtime = fs::metadata(&path).unwrap().modified().unwrap();
    cli(dir, &["--only", name, "--fix", "a.rb"], status);
    assert_eq!(fs::read(&path).unwrap(), source);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), mtime);
}
fn fixed(cop: &dyn Cop, source: &str) -> Vec<u8> {
    let dir = project();
    fs::write(dir.path().join("a.rb"), source).unwrap();
    let out = crate::support::cli::command()
        .current_dir(dir.path())
        .args(["--only", cop.name(), "--fix", "a.rb"])
        .output()
        .unwrap();
    assert_ne!(out.status.code(), Some(2), "{out:?}");
    fs::read(dir.path().join("a.rb")).unwrap()
}
fn ruby(dir: &Path) -> Output {
    Command::new("ruby")
        .current_dir(dir)
        .arg("a.rb")
        .output()
        .unwrap()
}
fn has_ruby() -> bool {
    Command::new("ruby").arg("--version").output().is_ok()
}

#[test]
fn registry_default_policy_lint_only_and_stdin_never_write() {
    let dir = project();
    let registry = rustocop::cops::Registry::new();
    for (name, before, _) in CASES {
        let cop = registry.cops().iter().find(|c| c.name() == name).unwrap();
        assert!(cop.default_enabled() && cop.safe_fixes());
        assert_eq!(cop.ruby_versions(), Default::default());
        assert!(cop.path_policy().is_none());
        fs::write(dir.path().join("a.rb"), before).unwrap();
        let time = fs::metadata(dir.path().join("a.rb"))
            .unwrap()
            .modified()
            .unwrap();
        let out = cli(dir.path(), &["a.rb"], 1);
        assert!(String::from_utf8_lossy(&out.stdout).contains(name));
        cli(dir.path(), &["--only", name, "a.rb"], 1);
        let mut child = crate::support::cli::command()
            .current_dir(dir.path())
            .args(["--only", name, "--stdin", "a.rb"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(before.as_bytes())
            .unwrap();
        assert_eq!(child.wait_with_output().unwrap().status.code(), Some(1));
        assert_eq!(fs::read_to_string(dir.path().join("a.rb")).unwrap(), before);
        assert_eq!(
            fs::metadata(dir.path().join("a.rb"))
                .unwrap()
                .modified()
                .unwrap(),
            time
        );
    }
}
#[test]
fn selectors_config_and_single_pass_canonicals() {
    let dir = project();
    let path = dir.path().join("a.rb");
    for (name, before, after) in CASES {
        for config in [
            // Style/StringLiterals stays on: disabled, it means single quotes.
            "[cops.Style]\nenabled = false\n[cops.\"Style/StringLiterals\"]\nenabled = true\n"
                .to_string(),
            CASES
                .iter()
                .map(|(c, _, _)| format!("[cops.\"{c}\"]\nenabled = false\n"))
                .collect(),
        ] {
            fs::write(
                dir.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(config),
            )
            .unwrap();
            fs::write(&path, before).unwrap();
            cli(
                dir.path(),
                &["--only", ALL, "--except", name, "--fix", "a.rb"],
                0,
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), before);
            cli(dir.path(), &["--only", name, "--fix", "a.rb"], 0);
            assert_eq!(fs::read_to_string(&path).unwrap(), after);
            let time = fs::metadata(&path).unwrap().modified().unwrap();
            cli(dir.path(), &["--only", name, "--fix", "a.rb"], 0);
            assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), time);
        }
        fs::write(
            dir.path().join("rustocop.toml"),
            // This test isolates per-Style enabling, not the heredoc delimiter cops' new default
            // meaningful-label finding for its historical EOS fixture.
            crate::support::cli::with_test_config(format!("[cops.Style]\nenabled = false\n[cops.\"Style/StringLiterals\"]\nenabled = true\n[cops.Naming]\nenabled = false\n[cops.\"{name}\"]\nenabled = true\n")),
        )
        .unwrap();
        fs::write(&path, before).unwrap();
        cli(dir.path(), &["--fix", "a.rb"], 0);
        assert_eq!(fs::read_to_string(&path).unwrap(), after);
    }
}
#[test]
fn both_directive_prefixes_and_excludes_preserve_bytes_and_mtime() {
    let dir = project();
    for (name, before, _) in CASES {
        for prefix in ["rustocop", "rubocop"] {
            for target in [name, name.strip_prefix("Style/").unwrap(), "Style", "all"] {
                for source in [
                    format!("# {prefix}:disable {target}\n{before}"),
                    format!("# {prefix}:disable-next {target}\n{before}"),
                    before.replacen('\n', &format!(" # {prefix}:disable {target}\n"), 1),
                ] {
                    unchanged(dir.path(), name, source.as_bytes(), 0);
                }
            }
        }
        for config in [
            "exclude = [\"a.rb\"]\n".to_string(),
            format!("[cops.\"{name}\"]\nexclude = [\"a.rb\"]\n"),
        ] {
            fs::write(
                dir.path().join("rustocop.toml"),
                crate::support::cli::with_test_config(config),
            )
            .unwrap();
            unchanged(dir.path(), name, before.as_bytes(), 0);
        }
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::TEST_CONFIG,
        )
        .unwrap();
    }
}
#[test]
fn atomic_envelopes_keep_header_tails_comments_queued_and_nested_owners() {
    for (source, expected) in [
        ("p <<~EOS, arg # tail\nEOS\n", "p \"\", arg # tail\n"),
        ("p <<~EOS\n  EOS\n", "p \"\"\n"),
        ("p <<~EOS\nEOS", "p \"\"\n"),
        ("p <<~A, <<~B\nA\ntext\nB\n", "p \"\", <<~B\ntext\nB\n"),
        ("p <<~A, <<~B\ntext\nA\nB\n", "p <<~A, \"\"\ntext\nA\n"),
        ("p <<~OUT\n#{<<~IN}\nIN\nOUT\n", "p <<~OUT\n#{\"\"}\nOUT\n"),
        (
            "p <<~OUT\n#{\n<<~IN\nIN\n}\nOUT\n",
            "p <<~OUT\n#{\n\"\"\n}\nOUT\n",
        ),
    ] {
        assert_eq!(
            String::from_utf8(fixed(&EmptyHeredoc::default(), source)).unwrap(),
            expected,
            "{source}"
        );
    }
    for source in [
        "p <<~'EOS'\n  hi\nEOS\n",
        "p <<~\"EOS\"\n#{<<~IN}\ntext\nIN\nEOS\n",
        "p <<~OUT\n#{<<~'IN'}\ntext\nIN\nOUT\n",
    ] {
        let result = fixed(&RedundantHeredocDelimiterQuotes, source);
        assert_ne!(result, source.as_bytes(), "{source}");
        assert_eq!(ruby_prism::parse_ruby_3_4(&result).errors().count(), 0);
    }
}
#[test]
fn source_only_commands_are_never_converted_or_executed() {
    let dir = project();
    unchanged(dir.path(), ALL, b"p <<~`SH`\nSH\n[%x(\\#), `\\#`]\n", 0);
    // Real string children in command interpolation still participate.
    let source = "p <<~`SH`\n#{\"\\#\"}\nSH\n";
    let after = fixed(&RedundantStringEscape, source);
    assert_eq!(after, b"p <<~`SH`\n#{\"#\"}\nSH\n");
    for bytes in [source.as_bytes(), after.as_slice()] {
        let parse = ruby_prism::parse_ruby_3_4(bytes);
        assert_eq!(parse.errors().count(), 0);
        let arg = parse
            .node()
            .as_program_node()
            .unwrap()
            .statements()
            .body()
            .iter()
            .next()
            .unwrap()
            .as_call_node()
            .unwrap()
            .arguments()
            .unwrap()
            .arguments()
            .iter()
            .next()
            .unwrap();
        assert!(arg.as_interpolated_x_string_node().is_some());
    }
}
#[test]
fn legacy_character_boundaries_and_ascii_only_edits() {
    let dir = project();
    for (cop, before, expected) in [
        (
            E,
            b"# coding: Windows-31J\np \"\x83\x5c\\#\"\n".as_slice(),
            b"# coding: Windows-31J\np \"\x83\x5c#\"\n".as_slice(),
        ),
        (
            Q,
            b"# coding: Windows-31J\np <<~'EOS'\n\x83\x5c\nEOS\n".as_slice(),
            b"# coding: Windows-31J\np <<~EOS\n\x83\x5c\nEOS\n".as_slice(),
        ),
        (
            E,
            b"# coding: ISO-8859-1\np \"caf\xe9\\#\"\n".as_slice(),
            b"# coding: ISO-8859-1\np \"caf\xe9#\"\n".as_slice(),
        ),
    ] {
        fs::write(dir.path().join("a.rb"), before).unwrap();
        let original = has_ruby().then(|| ruby(dir.path()));
        cli(dir.path(), &["--only", cop, "--fix", "a.rb"], 0);
        assert_eq!(fs::read(dir.path().join("a.rb")).unwrap(), expected);
        if let Some(original) = original {
            let after = ruby(dir.path());
            assert!(original.status.success());
            assert_eq!(original.stdout, after.stdout);
            assert_eq!(original.stderr, after.stderr);
        }
    }
    unchanged(
        dir.path(),
        Q,
        b"# coding: Windows-31J\np <<~'EOS'\n\x83\x5c\\n\nEOS\n",
        0,
    );
    unchanged(dir.path(), E, b"# coding: ISO-8859-1\np \"\\\xe9\"\n", 0);
}
// Encoded source bytes are deliberate: a UTF-8 String cannot reproduce trail
// bytes 0x5c/0x7d inside CP932 identifiers.
type EncodedCharacterCases = (
    &'static str,
    &'static [u8],
    &'static [u8],
    &'static [u8],
    &'static [u8],
);
const ESCAPE_ENCODINGS: [EncodedCharacterCases; 10] = [
    (
        "Windows-31J",
        b"\x83\x5c",
        b"\x81\x41",
        b"\x81\x99",
        b"\x82\x50",
    ),
    ("EUC-JP", b"\xa4\xa2", b"\xa1\xa2", b"\xa1\xf9", b"\xa3\xb1"),
    ("Big5", b"\xa4\xa4", b"\xa1\x42", b"\xa1\xb8", b"\xa2\xb0"),
    ("GBK", b"\xd6\xd0", b"\xa1\xa2", b"\xa1\xee", b"\xa3\xb1"),
    ("GB2312", b"\xd6\xd0", b"\xa1\xa2", b"\xa1\xee", b"\xa3\xb1"),
    (
        "Big5-HKSCS",
        b"\xa4\xa4",
        b"\xa1\x42",
        b"\xa1\xb8",
        b"\xa2\xb0",
    ),
    ("EUC-KR", b"\xb0\xa1", b"\xa1\xa2", b"\xa1\xd9", b"\xa3\xb1"),
    ("CP949", b"\xb0\xa1", b"\xa1\xa2", b"\xa1\xd9", b"\xa3\xb1"),
    (
        "GB18030",
        b"\xd6\xd0",
        b"\xa1\xa2",
        b"\xa1\xee",
        b"\xa3\xb1",
    ),
    (
        "UTF-8",
        "ソ".as_bytes(),
        "、".as_bytes(),
        "☆".as_bytes(),
        "１".as_bytes(),
    ),
];

#[test]
fn escaped_legacy_posix_letters_digits_and_punctuation_match_the_pin() {
    let dir = project();
    for (encoding, letter, comma, star, digit) in ESCAPE_ENCODINGS {
        for (character, status) in [(letter, 0), (digit, 0), (comma, 1), (star, 1)] {
            let mut source = format!("# encoding: {encoding}\np \"\\").into_bytes();
            source.extend_from_slice(character);
            source.extend_from_slice(b"\"\n");
            fs::write(dir.path().join("a.rb"), &source).unwrap();
            let out = cli(dir.path(), &["--only", E, "a.rb"], status);
            if status == 1 {
                let text = String::from_utf8_lossy(&out.stdout);
                assert!(text.contains("a.rb:2:4:"), "{encoding}: {text}");
                assert!(
                    text.contains(&format!(
                        "Redundant escape of {} inside string literal.",
                        String::from_utf8_lossy(character)
                    )),
                    "{text}"
                );
            }
        }
    }
}

#[test]
fn recovery_four_byte_gb18030_and_cp949_extension_keep_punctuation_visible() {
    let dir = project();
    for (encoding, character, status) in [
        ("CP949", b"\x81\x41".as_slice(), 0), // 갂, outside EUC-KR
        ("GB18030", b"\x82\x37\xcf\x35".as_slice(), 0), // 가
        ("GB18030", b"\x90\x30\xeb\x34".as_slice(), 0), // 𐐨
        ("GB18030", b"\x95\x32\x82\x36".as_slice(), 0), // 𠀀
        ("GB18030", b"\x94\x33\xec\x37".as_slice(), 0), // 𝟙 (decimal)
        ("GB18030", b"\x81\x30\x85\x35".as_slice(), 1), // ² (not decimal)
        ("GB18030", b"\x94\x39\xfc\x36".as_slice(), 1), // 😀
    ] {
        // Static, interpolated fragments, word arrays and physical heredoc bodies.
        for (left, right, line, col) in [
            ("p \"", "\"\n", 2, 4),
            ("p \"#{1}", "\"\n", 2, 8),
            ("p %W[", "]\n", 2, 6),
            ("p <<~EOS\n  ", "\nEOS\n", 3, 3),
        ] {
            let mut source = format!("# encoding: {encoding}\n{left}\\").into_bytes();
            source.extend_from_slice(character);
            source.extend_from_slice(right.as_bytes());
            fs::write(dir.path().join("a.rb"), &source).unwrap();
            let out = cli(dir.path(), &["--only", E, "a.rb"], status);
            if status == 1 {
                let text = String::from_utf8_lossy(&out.stdout);
                assert!(text.contains(&format!("a.rb:{line}:{col}:")), "{text}");
                assert!(
                    text.contains(&format!(
                        "Redundant escape of {} inside string literal.",
                        String::from_utf8_lossy(character)
                    )),
                    "{text}"
                );
            }
        }
    }
}

#[test]
fn continuation_utf8_family_letters_and_unicode_boundaries_match_the_pin() {
    let dir = project();
    // Includes all six rejected fixtures, every sibling profile and the aliases
    // resolved by Prism (identity is deliberately NOT ordinary UTF-8).
    for encoding in [
        "UTF-8",
        "CP65001",
        "UTF8-MAC",
        "UTF-8-HFS",
        "UTF8-DoCoMo",
        "UTF8-KDDI",
        "UTF8-SoftBank",
        "CESU-8",
        "utf8-docomo",
        "UTF-8-UNIX",
    ] {
        for (character, status) in [
            ('中', 0),
            ('\u{a7ca}', 0),
            ('１', 0),
            ('Ⅰ', 0),
            ('、', 1),
            ('☆', 1),
            ('²', 1),
            ('\u{1c89}', 1),
            ('\u{a7cb}', 1),
        ] {
            for (left, right, line, col) in [
                ("p \"", "\"\n", 2, 4),
                ("p \"#{1}", "\"\n", 2, 8),
                ("p %W[", "]\n", 2, 6),
                ("p <<~EOS\n  ", "\nEOS\n", 3, 3),
            ] {
                let source = format!("# encoding: {encoding}\n{left}\\{character}{right}");
                fs::write(dir.path().join("a.rb"), &source).unwrap();
                let out = cli(dir.path(), &["--only", E, "a.rb"], status);
                if status == 1 {
                    let text = String::from_utf8_lossy(&out.stdout);
                    assert!(text.contains(&format!("a.rb:{line}:{col}:")), "{text}");
                    assert!(
                        text.contains(&format!(
                            "Redundant escape of {character} inside string literal."
                        )),
                        "{text}"
                    );
                }
            }
        }
    }
}

#[test]
fn continuation_cesu8_supplementary_classes_use_bounded_pair_projection() {
    let dir = project();
    for (bytes, status) in [
        (b"\xed\xa0\x81\xed\xb0\xa8".as_slice(), 0), // Deseret letter
        (b"\xed\xa0\xb5\xed\xbf\x99".as_slice(), 0), // decimal
        (b"\xed\xa0\x98\xed\xb4\x80".as_slice(), 1), // post-Unicode15
        (b"\xed\xa0\xbd\xed\xb8\x80".as_slice(), 1), // emoji
    ] {
        let mut source = b"# coding: CESU-8\np \"\\".to_vec();
        source.extend_from_slice(bytes);
        source.extend_from_slice(b"\"\n");
        fs::write(dir.path().join("a.rb"), &source).unwrap();
        cli(dir.path(), &["--only", E, "a.rb"], status);
    }
}

#[test]
fn controlled_runtime_preserves_bytes_encoding_identity_flags_and_effect_order() {
    if !has_ruby() {
        return;
    }
    let dir = project();
    for frozen in ["true", "false"] {
        let source = format!(
            r#"# frozen_string_literal: {frozen}
$events = []
def mark(x)
  $events << x
  x
end
def literal
  <<~EMPTY
EMPTY
end
values = ["\#foo", "\'", %Q(\"), %Q(\#\{{text}}), %W[\#one \#two], <<~'A', <<~"B", <<~C]
  café
A
  \#a #{{mark(1)}} #{{mark(2)}}
B
C
values << <<~OUT
  prefix #{{<<~INNER}} suffix
INNER
  #{{
    <<~'OTHER'
OTHER
  }}
OUT
values.each {{ |v| p(v.is_a?(String) ? [v.bytes, v.encoding.name, v.frozen?] : v.map {{ |s| [s.bytes, s.encoding.name, s.frozen?] }}) }}
p [literal.equal?(literal), literal.frozen?, $events]
"#
        );
        for cop in [E, Q, H, ALL] {
            fs::write(dir.path().join("a.rb"), &source).unwrap();
            let before = ruby(dir.path());
            assert!(before.status.success(), "{before:?}");
            let out = crate::support::cli::command()
                .current_dir(dir.path())
                .args(["--only", cop, "--fix", "a.rb"])
                .output()
                .unwrap();
            assert_ne!(out.status.code(), Some(2), "{out:?}");
            assert_ne!(
                fs::read_to_string(dir.path().join("a.rb")).unwrap(),
                source,
                "{cop}"
            );
            let after = ruby(dir.path());
            assert_eq!(before.status, after.status);
            assert_eq!(before.stdout, after.stdout, "{cop}");
            assert_eq!(before.stderr, after.stderr, "{cop}");
        }
    }
}

#[test]
fn unicode_columns_and_strict_no_options_contract() {
    let dir = project();
    for (cop, before, _) in CASES {
        fs::write(
            dir.path().join("a.rb"),
            format!("# heading\np \"é\"; {before}"),
        )
        .unwrap();
        let out = cli(dir.path(), &["--only", cop, "a.rb"], 1);
        let col = if cop == E { 11 } else { 10 };
        assert!(
            String::from_utf8_lossy(&out.stdout).contains(&format!("a.rb:2:{col}:")),
            "{out:?}"
        );
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::with_test_config(format!(
                "[cops.\"{cop}\"]\nEnforcedStyle = \"other\"\n"
            )),
        )
        .unwrap();
        let before = fs::read(dir.path().join("a.rb")).unwrap();
        cli(dir.path(), &["--only", cop, "--fix", "a.rb"], 2);
        assert_eq!(fs::read(dir.path().join("a.rb")).unwrap(), before);
        fs::write(
            dir.path().join("rustocop.toml"),
            crate::support::cli::TEST_CONFIG,
        )
        .unwrap();
    }
}

#[test]
fn ruby_34_runtime_chilled_and_explicit_flags_gate() {
    let exe = crate::support::runtime::ruby().unwrap_or_else(|_| "ruby".into());
    if !Command::new(&exe)
        .args([
            "-e",
            crate::support::runtime::script("exit(RUBY_VERSION.start_with?('3.4.') ? 0 : 1)")
                .as_str(),
        ])
        .output()
        .is_ok_and(|o| o.status.success())
    {
        eprintln!(
            "SKIP Ruby 3.4 runtime (set RUSTOCOP_RUBY34); host Ruby 3.2 and explicit Prism 3.4 checks are separate"
        );
        return;
    }
    let dir = project();
    for header in [
        "",
        "# frozen_string_literal: true\n",
        "# frozen_string_literal: false\n",
    ] {
        let source = format!(
            "{header}def literal\n  <<~EMPTY\nEMPTY\nend\nvalues = [\"\\#hi\", <<~'A', literal]\nhi\nA\nvalues.each {{ |s| p [s.bytes, s.encoding.name, s.frozen?]; begin; s << 'x'; p s.bytes; rescue FrozenError; puts 'frozen'; end }}\np literal.equal?(literal)\n"
        );
        fs::write(dir.path().join("a.rb"), &source).unwrap();
        let before = Command::new(&exe)
            .current_dir(dir.path())
            .arg("a.rb")
            .output()
            .unwrap();
        assert!(before.status.success());
        cli(dir.path(), &["--only", ALL, "--fix", "a.rb"], 0);
        let after = Command::new(&exe)
            .current_dir(dir.path())
            .arg("a.rb")
            .output()
            .unwrap();
        assert_eq!(before.status, after.status);
        assert_eq!(before.stdout, after.stdout);
        assert_eq!(before.stderr, after.stderr);
    }
}

#[test]
fn actual_default_and_selected_peer_composition_stabilizes_within_six_passes() {
    if !has_ruby() {
        return;
    }
    let dir = project();
    let source = "def f\n  return ({ :a => \"\\#hi\" });\nend\np [f, <<~'EOS', <<~'EMPTY', <<~OTHER]\n  text\nEOS\nEMPTY\nOTHER\n";
    let peers = format!(
        "{ALL},Style/StringLiterals,Style/HashSyntax,Style/RedundantReturn,Style/RedundantParentheses,Style/Semicolon,Style/SignalException,Layout"
    );
    for selected in [Some(peers.as_str()), None] {
        fs::write(dir.path().join("a.rb"), source).unwrap();
        let before = ruby(dir.path());
        assert!(before.status.success());
        let mut stable = false;
        for _ in 0..6 {
            let old = fs::read(dir.path().join("a.rb")).unwrap();
            let mut args = vec!["--fix", "a.rb"];
            if let Some(names) = selected {
                args.extend(["--only", names]);
            }
            let out = crate::support::cli::command()
                .current_dir(dir.path())
                .args(args)
                .output()
                .unwrap();
            assert_ne!(out.status.code(), Some(2), "{out:?}");
            let after = ruby(dir.path());
            assert_eq!(before.status, after.status);
            assert_eq!(before.stdout, after.stdout);
            assert_eq!(before.stderr, after.stderr);
            if fs::read(dir.path().join("a.rb")).unwrap() == old {
                stable = true;
                break;
            }
        }
        assert!(stable, "{selected:?}");
        assert_ne!(fs::read_to_string(dir.path().join("a.rb")).unwrap(), source);
    }
}
