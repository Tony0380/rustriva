use std::{path::Path, process::Command};

#[test]
fn output_contains_counts_only() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    for (mode, file, expected) in [
        (
            "favorites",
            "favorites.html",
            "folders=3 favorites=4 skipped_links=1",
        ),
        (
            "session",
            "session-v1.json",
            "windows=2 labeled_windows=1 groups=1 tabs=4 pinned=1",
        ),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_rustriva-inspect"))
            .arg(mode)
            .arg(fixtures.join(file))
            .output()
            .unwrap();
        assert!(result.status.success());
        assert_eq!(String::from_utf8(result.stdout).unwrap().trim(), expected);
        assert!(result.stderr.is_empty());
    }
}

#[test]
fn invalid_input_fails_without_exposing_file_or_contents() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/favorites.html");
    let result = Command::new(env!("CARGO_BIN_EXE_rustriva-inspect"))
        .arg("session")
        .arg(file)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert_eq!(
        String::from_utf8(result.stderr).unwrap().trim(),
        "Expected a valid Rustriva session file."
    );
}

#[test]
fn help_describes_both_input_formats() {
    for flag in ["--help", "-h"] {
        let result = Command::new(env!("CARGO_BIN_EXE_rustriva-inspect"))
            .arg(flag)
            .output()
            .unwrap();
        assert!(result.status.success());
        let help = String::from_utf8(result.stdout).unwrap();
        assert!(help.contains("Netscape HTML"));
        assert!(help.contains("Rustriva v1 JSON"));
        assert!(result.stderr.is_empty());
    }
}

#[test]
fn file_errors_do_not_echo_the_path() {
    let result = Command::new(env!("CARGO_BIN_EXE_rustriva-inspect"))
        .args(["favorites", "nonexistent-directory/private-export.html"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert_eq!(
        String::from_utf8(result.stderr).unwrap().trim(),
        "Could not open the input file."
    );
}
