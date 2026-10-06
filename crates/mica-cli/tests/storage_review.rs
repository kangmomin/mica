//! Regressions from the independent storage review, using pinned O2 fixtures.
#[test]
fn short_records_match_sqlite() {
    fixture("short-records");
}

#[test]
fn missing_index_entry_aborts_statement() {
    fixture("missing-index");
}

#[test]
fn misordered_index_entries_match_sqlite() {
    fixture("misordered-index");
}

#[test]
fn update_index_entries_match_sqlite() {
    fixture("update-index-entries");
}

#[test]
fn drop_clears_statistics_atomically() {
    fixture("statistics");
}

#[test]
fn quote_mode_reals_match_sqlite_shell() {
    fixture("shell-quote");
}

#[test]
fn recovery_counts_pages_with_the_recovered_page_size() {
    fixture("recovery-page-size");
}

fn fixture(case: &str) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = std::process::Command::new("python3")
        .arg(root.join("tests/fixtures/storage_review.py"))
        .args(["--mica", env!("CARGO_BIN_EXE_mica"), case])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn recovery_short_sector_matches_sqlite() {
    fixture("recovery-short-sector");
}

#[test]
fn recovery_empty_super_matches_sqlite() {
    fixture("recovery-empty-super");
}

#[test]
fn recovery_non_hot_matches_sqlite() {
    fixture("recovery-non-hot");
}

#[test]
fn recovery_non_utf8_super_matches_sqlite() {
    fixture("recovery-non-utf8-super");
}

#[test]
fn recovery_delete_super_matches_sqlite() {
    fixture("recovery-delete-super");
}

#[test]
fn recovery_partial_page_matches_sqlite() {
    fixture("recovery-partial-page");
}
