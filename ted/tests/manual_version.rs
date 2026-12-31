//! Release and PR cargo test gates must catch documentation version drift.
#[test]
fn user_manual_matches_ted_package_version() {
    let manual = include_str!("../docs/KULLANIM.md");
    let prefix = "**Kılavuz kapsamı: TED ";
    let expected = format!("{prefix}{}.**", env!("CARGO_PKG_VERSION"));
    let matches: Vec<_> = manual
        .lines()
        .filter(|line| line.starts_with(prefix))
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "TED manual must have a unique coverage header"
    );
    assert!(
        matches[0].starts_with(&expected),
        "TED manual coverage is stale: update the documented version and verify the authority table"
    );
}
