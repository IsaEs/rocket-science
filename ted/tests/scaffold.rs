use ted::{config::TedConfig, radar_bridge::MockRadar, workflow::Workflow};

const WORKFLOW: &str = include_str!("../workflows/pr-review.example.toml");

#[test]
fn example_files_validate() {
    TedConfig::parse(include_str!("../ted.example.toml"))
        .unwrap()
        .validate()
        .unwrap();
    Workflow::parse(WORKFLOW).unwrap().validate().unwrap();
}

#[test]
fn workflow_rejects_bad_dependencies_and_duplicate_ids() {
    let workflow = WORKFLOW.replace("\r\n", "\n");
    let unknown = workflow.replace("needs = [\"diff\", \"jira\"]", "needs = [\"missing\"]");
    assert!(Workflow::parse(&unknown).unwrap().validate().is_err());
    let cycle = workflow.replace(
        "id = \"diff\"\naction",
        "id = \"diff\"\nneeds = [\"draft\"]\naction",
    );
    assert!(Workflow::parse(&cycle).unwrap().validate().is_err());
    let duplicate = workflow.replace("id = \"jira\"", "id = \"diff\"");
    assert!(Workflow::parse(&duplicate).unwrap().validate().is_err());
}

#[test]
fn rejects_unknown_fields_and_versions() {
    let workflow = WORKFLOW.replace("\r\n", "\n");
    assert!(
        Workflow::parse(&workflow.replace("version = 1", "version = 2"))
            .unwrap()
            .validate()
            .is_err()
    );
    assert!(
        Workflow::parse(&workflow.replace(
            "id = \"diff\"\naction",
            "id = \"diff\"\nunexpected = true\naction"
        ))
        .is_err()
    );
}

#[test]
fn mock_returns_fixture_without_starting_a_process() {
    let bridge = MockRadar::from_json(r#"{"value":42}"#).unwrap();
    assert_eq!(
        bridge.execute(&["bb".into(), "diff".into()]).unwrap()["value"],
        42
    );
    assert!(bridge.execute(&[]).is_err());
    assert!(MockRadar::from_json("{").is_err());
}
