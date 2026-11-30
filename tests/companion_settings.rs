//! A cop's setting that other cops read reaches them from rustocop.toml,
//! through the actual CLI. Sources and messages follow RuboCop's specs and
//! the oracle cases checked against it (MIT, Copyright (c) 2012-26 Bozhidar
//! Batsov).
use crate::support::cli::{project, run};
use std::{fs, path::Path};

/// The `(line, column, message)` of `cop`'s offenses on `source`, linted
/// with `toml` as the config; `only` selects just that cop.
fn offenses(
    root: &Path,
    toml: &str,
    cop: &str,
    source: &str,
    only: bool,
) -> Vec<(u64, u64, String)> {
    fs::write(
        root.join("rustocop.toml"),
        crate::support::cli::with_test_config(toml),
    )
    .unwrap();
    fs::write(root.join("example.rb"), source).unwrap();
    let mut args = vec!["--format", "json", "example.rb"];
    if only {
        args.extend(["--only", cop]);
    }
    let out = run(root, &args);
    assert!(out.status.code().unwrap() < 2, "{toml}{source}: {out:?}");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    report["files"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|file| file["offenses"].as_array().unwrap())
        .filter(|o| o["cop_name"] == cop)
        .map(|o| {
            (
                o["location"]["line"].as_u64().unwrap(),
                o["location"]["column"].as_u64().unwrap(),
                o["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// `example.rb` after `rustocop --only cop -a` with `toml` as the config.
fn corrected(root: &Path, toml: &str, cop: &str, source: &str) -> String {
    fs::write(
        root.join("rustocop.toml"),
        crate::support::cli::with_test_config(toml),
    )
    .unwrap();
    fs::write(root.join("example.rb"), source).unwrap();
    let out = run(root, &["--only", cop, "-a", "example.rb"]);
    assert!(out.status.code().unwrap() < 2, "{toml}{source}: {out:?}");
    fs::read_to_string(root.join("example.rb")).unwrap()
}

fn one(line: u64, column: u64, message: &str) -> Vec<(u64, u64, String)> {
    vec![(line, column, message.to_owned())]
}

#[test]
fn access_modifier_indentation_outdent_reaches_comment_indentation() {
    let d = project();
    let cop = "Layout/CommentIndentation";
    let source = "class A\n# a\nprivate\nend\n";
    assert_eq!(offenses(d.path(), "", cop, source, true), []);
    let outdent = "[cops.\"Layout/AccessModifierIndentation\"]\nenforced_style = \"outdent\"\n";
    let found = one(
        2,
        1,
        "Incorrect indentation detected (column 0 instead of 2).",
    );
    assert_eq!(offenses(d.path(), outdent, cop, source, true), found);
    // Read whether that cop is enabled or not, as RuboCop's `for_cop` does.
    let disabled = format!("{outdent}enabled = false\n");
    assert_eq!(offenses(d.path(), &disabled, cop, source, true), found);
}

#[test]
fn begin_end_alignment_reaches_rescue_ensure_alignment() {
    let d = project();
    let cop = "Layout/RescueEnsureAlignment";
    let source = "x = 1; def foo\n  1\nrescue\nend\n";
    // `start_of_line`, the default: the start of the line opening the body.
    assert_eq!(offenses(d.path(), "", cop, source, true), []);
    let found = one(
        3,
        1,
        "`rescue` at 3, 0 is not aligned with `def foo` at 1, 7.",
    );
    for toml in [
        "[cops.\"Layout/BeginEndAlignment\"]\nenforced_style_align_with = \"begin\"\n",
        "[cops.\"Layout/BeginEndAlignment\"]\nenabled = false\n",
    ] {
        assert_eq!(offenses(d.path(), toml, cop, source, true), found, "{toml}");
    }
    // A disabled department disables Layout/BeginEndAlignment for RuboCop's
    // `for_cop`, while the cop's own `enabled` still runs RescueEnsureAlignment.
    let department =
        format!("[cops.Layout]\nenabled = false\n\n[cops.\"{cop}\"]\nenabled = true\n");
    assert_eq!(offenses(d.path(), &department, cop, source, false), found);
}

#[test]
fn disabled_empty_lines_around_block_body_reaches_access_modifier_spacing() {
    let d = project();
    let cop = "Layout/EmptyLinesAroundAccessModifier";
    let source = "Module.new do\n  private\nend\n";
    let found = one(2, 3, "Keep a blank line after `private`.");
    // Enabled with `no_empty_lines`, the default: reported, not corrected.
    assert_eq!(offenses(d.path(), "", cop, source, true), found);
    assert_eq!(corrected(d.path(), "", cop, source), source);
    let disabled = "[cops.\"Layout/EmptyLinesAroundBlockBody\"]\nenabled = false\n";
    assert_eq!(offenses(d.path(), disabled, cop, source, true), found);
    assert_eq!(
        corrected(d.path(), disabled, cop, source),
        "Module.new do\n  private\n\nend\n"
    );
}

#[test]
fn space_inside_block_braces_no_space_reaches_the_semicolon_cops() {
    let d = project();
    let no_space = "[cops.\"Layout/SpaceInsideBlockBraces\"]\nenforced_style = \"no_space\"\n";
    let before = "Layout/SpaceBeforeSemicolon";
    assert_eq!(offenses(d.path(), "", before, "-> { ; }\n", true), []);
    assert_eq!(
        offenses(d.path(), no_space, before, "-> { ; }\n", true),
        one(1, 5, "Space found before semicolon.")
    );
    let after = "Layout/SpaceAfterSemicolon";
    assert_eq!(
        offenses(d.path(), "", after, "-> { x;}\n", true),
        one(1, 7, "Space missing after semicolon.")
    );
    assert_eq!(offenses(d.path(), no_space, after, "-> { x;}\n", true), []);
}

#[test]
fn space_before_block_braces_no_space_reaches_space_around_keyword() {
    let d = project();
    let cop = "Layout/SpaceAroundKeyword";
    let source = "def each\n  super{ _1 }\nend\n";
    let found = one(2, 3, "Space after keyword `super` is missing.");
    assert_eq!(offenses(d.path(), "", cop, source, true), found);
    let no_space = "[cops.\"Layout/SpaceBeforeBlockBraces\"]\nenforced_style = \"no_space\"\n";
    assert_eq!(offenses(d.path(), no_space, cop, source, true), []);
    // Read only while that cop is enabled.
    let disabled = format!("{no_space}enabled = false\n");
    assert_eq!(offenses(d.path(), &disabled, cop, source, true), found);
}

#[test]
fn hash_alignment_table_rockets_reach_space_around_operators() {
    let d = project();
    let cop = "Layout/SpaceAroundOperators";
    let source = "{\n  1=>2,\n  3=>4\n}\n";
    let message = "Surrounding space missing for operator `=>`.";
    assert_eq!(
        offenses(d.path(), "", cop, source, true),
        [(2, 4, message.to_owned()), (3, 4, message.to_owned())]
    );
    let table = "[cops.\"Layout/HashAlignment\"]\nenforced_hash_rocket_style = \"table\"\n";
    assert_eq!(offenses(d.path(), table, cop, source, true), []);
}
