//! Test-only direct read pilot. It shares TED's request/response checks, but
//! deliberately has no constructor for a real transport, client or profile.
//! A synthetic transport is supplied explicitly by each fixture.

use super::{RadarBridge, ReadRequest};
use crate::config::RadarConfig;
use radar_core::budget::{ReadBudget, ReadBudgetError};
use radar_core::jira::{
    IssueReadRequest, SearchPageRequest, SearchPager, SearchReadFailure, SearchReadRequest,
    SearchResult,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Instant,
};

#[derive(Debug)]
enum PilotResult {
    Issue(Value),
    Search(SearchResult),
}

impl PilotResult {
    fn into_wire(self) -> Value {
        match self {
            Self::Issue(issue) => issue,
            Self::Search(search) => {
                serde_json::to_value(search).expect("fixture wire serialization")
            }
        }
    }
}

#[derive(Debug)]
enum PilotError {
    Unsupported,
    InvalidRequest,
    InvalidIssueResponse,
    FirstPage(&'static str),
    Budget(ReadBudgetError),
    // Retain diagnostic evidence, but never return an errored partial as Ok.
    Partial(SearchResult),
}

#[derive(Debug)]
enum FixtureError {
    Message(&'static str),
    Budget(ReadBudgetError),
}

impl From<ReadBudgetError> for FixtureError {
    fn from(error: ReadBudgetError) -> Self {
        Self::Budget(error)
    }
}

impl std::fmt::Display for FixtureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Message(message) => f.write_str(message),
            Self::Budget(error) => std::fmt::Display::fmt(error, f),
        }
    }
}

type BoundedResponse = Result<(Value, usize), FixtureError>;

fn map_first_error(error: FixtureError) -> PilotError {
    match error {
        FixtureError::Message(message) => PilotError::FirstPage(message),
        FixtureError::Budget(error) => PilotError::Budget(error),
    }
}

trait FixtureTransport {
    fn issue(&mut self, request: &IssueReadRequest<'_>, cap: usize) -> BoundedResponse;
    fn search(
        &mut self,
        request: &SearchReadRequest<'_>,
        page: SearchPageRequest,
        cap: usize,
    ) -> BoundedResponse;
}

fn accept_fixture_reply(
    pager: SearchPager,
    budget: &mut ReadBudget,
    response: BoundedResponse,
) -> Result<SearchPager, PilotError> {
    let before = pager.pages_read();
    let pager = pager
        .accept_bounded_reply(budget, response, |error| error.to_string())
        .map_err(|failure| match failure {
            SearchReadFailure::FirstPage(error) => map_first_error(error),
            SearchReadFailure::Partial { result, .. } => PilotError::Partial(result),
        })?;
    // Keep the fixture tripwire from its original direct accept_page call.
    // Radar's production driver retains its legacy acceptance behavior.
    assert_eq!(
        pager.pages_read(),
        before + 1,
        "fixture pager advanced unexpectedly"
    );
    Ok(pager)
}

const FIXTURE_LIMIT: usize = 1024 * 1024;

fn read(
    transport: &mut impl FixtureTransport,
    request: ReadRequest<'_>,
) -> Result<PilotResult, PilotError> {
    let mut budget =
        ReadBudget::new(FIXTURE_LIMIT, FIXTURE_LIMIT).expect("positive fixture limits");
    read_with_budget(transport, request, &mut budget)
}

fn read_with_budget(
    transport: &mut impl FixtureTransport,
    request: ReadRequest<'_>,
    budget: &mut ReadBudget,
) -> Result<PilotResult, PilotError> {
    // Keep a narrower contract than ReadRequest itself. Never dispatch Raw,
    // writes, arbitrary URLs, other tools or implicit production fallback.
    if !matches!(
        request,
        ReadRequest::JiraIssue { .. }
            | ReadRequest::JiraIssueFields { .. }
            | ReadRequest::JiraSearch { .. }
    ) {
        return Err(PilotError::Unsupported);
    }
    request.validate().map_err(|_| PilotError::InvalidRequest)?;
    match &request {
        ReadRequest::JiraIssue { key } | ReadRequest::JiraIssueFields { key, .. } => {
            let extra = match &request {
                ReadRequest::JiraIssueFields { extra_fields, .. } => Some(extra_fields.join(",")),
                _ => None,
            };
            let descriptor = IssueReadRequest::new(key, extra.as_deref())
                .map_err(|_| PilotError::InvalidRequest)?;
            let cap = budget.next_input_limit().map_err(PilotError::Budget)?;
            let (issue, bytes) = transport.issue(&descriptor, cap).map_err(map_first_error)?;
            budget.charge_input(bytes).map_err(PilotError::Budget)?;
            request
                .validate_response(&issue)
                .map_err(|_| PilotError::InvalidIssueResponse)?;
            budget
                .check_pretty_output(&issue)
                .map_err(PilotError::Budget)?;
            Ok(PilotResult::Issue(issue))
        }
        ReadRequest::JiraSearch { jql, fields, limit } => {
            let descriptor = SearchReadRequest::new(jql, Some(fields));
            // TED's existing bounded JiraSearch carries neither start nor all.
            let mut pager = SearchPager::new(0, *limit, false);
            while let Some(page) = pager.next_page() {
                let response = match budget.next_input_limit() {
                    Ok(cap) => {
                        transport
                            .search(&descriptor, page, cap)
                            .and_then(|(value, bytes)| {
                                // A malformed fixture is an explicit error, not an empty search.
                                if !value["issues"].is_array()
                                    || !value["error"].is_null()
                                    || (!value["total"].is_null() && !value["total"].is_u64())
                                {
                                    return Err(FixtureError::Message("invalid fixture page"));
                                }
                                Ok((value, bytes))
                            })
                    }
                    Err(error) => Err(FixtureError::Budget(error)),
                };
                pager = accept_fixture_reply(pager, budget, response)?;
            }
            Ok(PilotResult::Search(
                pager.finish_bounded(budget).map_err(PilotError::Budget)?,
            ))
        }
        _ => Err(PilotError::Unsupported),
    }
}

#[derive(Debug)]
enum Expected {
    Issue {
        key: &'static str,
        fields: &'static str,
    },
    Search {
        start: &'static str,
        limit: &'static str,
    },
}

const KEY: &str = "DEMO-7";
const JQL: &str = "project = DEMO AND text ~ \"x&y\"";
const FIELDS: &str = "summary,status";
const ISSUE_FIELDS: &str = "summary,status,assignee,reporter,priority,description,comment,subtasks,issuelinks,created,updated,labels,parent";
const EXTRA_ISSUE_FIELDS: &str = "summary,status,assignee,reporter,priority,description,comment,subtasks,issuelinks,created,updated,labels,parent,customfield_10000,labels";

type Response = Result<Value, &'static str>;

/// Explicit synthetic bytes. Materialized test Values use their compact
/// JSON byte length; a raw fixture uses its actual UTF-8 byte length and is
/// checked before parsing. Neither represents real HTTP input.
enum FixtureBody<'a> {
    Materialized(Value, usize),
    Raw(&'a str),
}

impl FixtureBody<'_> {
    fn read(self, cap: usize) -> BoundedResponse {
        let bytes = match &self {
            Self::Materialized(_, bytes) => *bytes,
            Self::Raw(raw) => raw.len(),
        };
        if bytes > cap {
            return Err(FixtureError::Budget(ReadBudgetError::InputExceeded {
                remaining: cap,
                decoded: bytes,
            }));
        }
        let value = match self {
            Self::Materialized(value, _) => value,
            Self::Raw(raw) => serde_json::from_str(raw)
                .map_err(|_| FixtureError::Message("invalid fixture JSON"))?,
        };
        Ok((value, bytes))
    }
}

/// All data is injected. No I/O, config resolution or environment lookup.
struct ScriptedTransport<'a>(VecDeque<(Expected, Result<FixtureBody<'a>, FixtureError>)>);

impl<'a> ScriptedTransport<'a> {
    fn new(entries: impl IntoIterator<Item = (Expected, Response)>) -> Self {
        Self(
            entries
                .into_iter()
                .map(|(expected, response)| {
                    let response = response
                        .map(|value| {
                            let bytes = value.to_string().len();
                            FixtureBody::Materialized(value, bytes)
                        })
                        .map_err(FixtureError::Message);
                    (expected, response)
                })
                .collect(),
        )
    }

    fn raw(expected: Expected, raw: &'a str) -> Self {
        Self(VecDeque::from([(expected, Ok(FixtureBody::Raw(raw)))]))
    }

    fn done(&self) {
        assert!(self.0.is_empty(), "fixture has unconsumed responses");
    }
}

impl FixtureTransport for ScriptedTransport<'_> {
    fn issue(&mut self, request: &IssueReadRequest<'_>, cap: usize) -> BoundedResponse {
        let (expected, response) = self.0.pop_front().expect("unexpected fixture read");
        match expected {
            Expected::Issue { key, fields } => {
                assert_eq!(request.key(), key);
                assert_eq!(request.fields(), fields);
            }
            Expected::Search { .. } => panic!("unexpected issue descriptor"),
        }
        response.and_then(|body| body.read(cap))
    }

    fn search(
        &mut self,
        request: &SearchReadRequest<'_>,
        page: SearchPageRequest,
        cap: usize,
    ) -> BoundedResponse {
        let (expected, response) = self.0.pop_front().expect("unexpected fixture read");
        match expected {
            Expected::Search { start, limit } => {
                let query = request.query_for_page(page);
                for ((key, value), (expected_key, expected_value)) in query.into_iter().zip([
                    ("jql", JQL),
                    ("startAt", start),
                    ("maxResults", limit),
                    ("fields", FIELDS),
                ]) {
                    assert_eq!(key, expected_key);
                    assert_eq!(value, expected_value);
                }
            }
            Expected::Issue { .. } => panic!("unexpected search descriptor"),
        }
        response.and_then(|body| body.read(cap))
    }
}

fn issue_request() -> ReadRequest<'static> {
    ReadRequest::JiraIssue { key: KEY }
}

fn search_request(limit: u32) -> ReadRequest<'static> {
    ReadRequest::JiraSearch {
        jql: JQL,
        fields: FIELDS,
        limit,
    }
}

fn fixture_issue() -> Value {
    json!({"key": KEY, "fields": {"summary":"Synthetic issue", "status":{"name":"Open"}}})
}

fn fixture_page(total: Option<u64>, first: u32, count: u32) -> Value {
    let issues: Vec<_> = (first..first + count)
        .map(|i| json!({"key":format!("DEMO-{i}"), "fields":{"summary":format!("Synthetic {i}")}}))
        .collect();
    json!({"total": total, "issues":issues})
}

#[test]
fn read_issue_and_extra_fields_use_ted_validation_and_core_descriptor() {
    let mut transport = ScriptedTransport::new([
        (
            Expected::Issue {
                key: KEY,
                fields: ISSUE_FIELDS,
            },
            Ok(fixture_issue()),
        ),
        (
            Expected::Issue {
                key: KEY,
                fields: EXTRA_ISSUE_FIELDS,
            },
            Ok(fixture_issue()),
        ),
        (
            Expected::Issue {
                key: KEY,
                fields: ISSUE_FIELDS,
            },
            Ok(json!({"key":"OTHER-1","fields":{}})),
        ),
    ]);
    assert_eq!(
        read(&mut transport, issue_request()).unwrap().into_wire(),
        fixture_issue()
    );
    assert_eq!(
        read(
            &mut transport,
            ReadRequest::JiraIssueFields {
                key: KEY,
                extra_fields: &["customfield_10000".to_owned(), "labels".to_owned()]
            }
        )
        .unwrap()
        .into_wire(),
        fixture_issue()
    );
    assert!(matches!(
        read(&mut transport, issue_request()),
        Err(PilotError::InvalidIssueResponse)
    ));
    transport.done();
}

#[test]
fn issue_fixture_charges_raw_input_and_checks_pretty_output_after_identity() {
    let issue = fixture_issue();
    let raw = format!("  {}\n", issue);
    let input = raw.len();
    let output = fixture_pretty_wire(&issue).len();
    for (input_limit, output_limit) in [(input, output), (input - 1, output), (input, output - 1)] {
        let mut transport = ScriptedTransport::raw(
            Expected::Issue {
                key: KEY,
                fields: ISSUE_FIELDS,
            },
            &raw,
        );
        let mut budget = ReadBudget::new(input_limit, output_limit).unwrap();
        let result = read_with_budget(&mut transport, issue_request(), &mut budget);
        if input_limit < input {
            assert!(
                matches!(result, Err(PilotError::Budget(ReadBudgetError::InputExceeded { remaining, decoded })) if remaining == input_limit && decoded == input)
            );
        } else if output_limit < output {
            assert!(
                matches!(result, Err(PilotError::Budget(ReadBudgetError::OutputExceeded { limit })) if limit == output_limit)
            );
        } else {
            assert_eq!(result.unwrap().into_wire(), issue);
            assert_eq!(
                budget.next_input_limit(),
                Err(ReadBudgetError::InputExhausted)
            );
        }
        transport.done();
    }
    // Identity failure remains explicit, even if output would also be too large.
    let mut transport = ScriptedTransport::new([(
        Expected::Issue {
            key: KEY,
            fields: ISSUE_FIELDS,
        },
        Ok(json!({"key":"OTHER-1","fields":{}})),
    )]);
    let mut budget = ReadBudget::new(FIXTURE_LIMIT, 1).unwrap();
    assert!(matches!(
        read_with_budget(&mut transport, issue_request(), &mut budget),
        Err(PilotError::InvalidIssueResponse)
    ));
    transport.done();

    let mut empty = ScriptedTransport::new([]);
    let mut budget = ReadBudget::new(1, 1).unwrap();
    budget.charge_input(1).unwrap();
    assert!(matches!(
        read_with_budget(&mut empty, issue_request(), &mut budget),
        Err(PilotError::Budget(ReadBudgetError::InputExhausted))
    ));
    empty.done();
}

#[test]
fn unsupported_and_invalid_requests_never_touch_transport() {
    let mut empty = ScriptedTransport::new([]);
    assert!(matches!(
        read(
            &mut empty,
            ReadRequest::Raw {
                argv: &["jira".into(), "view".into(), KEY.into()]
            }
        ),
        Err(PilotError::Unsupported)
    ));
    assert!(matches!(
        read(&mut empty, ReadRequest::JiraIssue { key: "../other" }),
        Err(PilotError::InvalidRequest)
    ));
    assert!(matches!(
        read(
            &mut empty,
            ReadRequest::JiraIssueFields {
                key: KEY,
                extra_fields: &["x-y".into()]
            }
        ),
        Err(PilotError::InvalidRequest)
    ));
    assert!(matches!(
        read(&mut empty, search_request(101)),
        Err(PilotError::InvalidRequest)
    ));
    for (jql, fields) in [("", "summary"), ("x\ny", "summary"), (JQL, "x-y")] {
        assert!(matches!(
            read(
                &mut empty,
                ReadRequest::JiraSearch {
                    jql,
                    fields,
                    limit: 10
                }
            ),
            Err(PilotError::InvalidRequest)
        ));
    }
    empty.done();
}

#[test]
fn search_preserves_complete_capped_and_unknown_total_evidence() {
    for (total, count, complete, next) in [
        (Some(2), 2, true, None),
        (Some(9), 3, false, Some(3)),
        (None, 1, false, Some(1)),
        (None, 0, false, Some(0)),
    ] {
        let mut transport = ScriptedTransport::new([(
            Expected::Search {
                start: "0",
                limit: "3",
            },
            Ok(fixture_page(total, 1, count)),
        )]);
        let PilotResult::Search(result) = read(&mut transport, search_request(3)).unwrap() else {
            panic!("not a search")
        };
        assert_eq!(result.total, total);
        assert_eq!(result.returned, count as usize);
        assert_eq!(result.complete, complete);
        assert_eq!(result.next_start, next);
        assert_eq!(result.error, None);
        transport.done();
    }
    // Known total, short first page: continue using the actual result count.
    let mut transport = ScriptedTransport::new([
        (
            Expected::Search {
                start: "0",
                limit: "3",
            },
            Ok(fixture_page(Some(3), 1, 1)),
        ),
        (
            Expected::Search {
                start: "1",
                limit: "2",
            },
            Ok(fixture_page(None, 2, 2)),
        ),
    ]);
    let PilotResult::Search(result) = read(&mut transport, search_request(3)).unwrap() else {
        panic!("not a search")
    };
    assert_eq!(
        (result.pages, result.returned, result.total, result.complete),
        (2, 3, Some(3), true)
    );
    transport.done();
}

#[test]
fn search_fixture_cumulative_budget_stops_before_transport_and_preserves_partial() {
    let first = fixture_page(Some(3), 1, 1);
    let second = fixture_page(Some(3), 2, 2);
    let first_bytes = first.to_string().len();
    let second_bytes = second.to_string().len();
    // A depleted first page must fail before asking the empty script for
    // another response, retaining the typed partial error evidence.
    let mut transport = ScriptedTransport::new([(
        Expected::Search {
            start: "0",
            limit: "3",
        },
        Ok(first.clone()),
    )]);
    let mut budget = ReadBudget::new(first_bytes, FIXTURE_LIMIT).unwrap();
    let Err(PilotError::Partial(result)) =
        read_with_budget(&mut transport, search_request(3), &mut budget)
    else {
        panic!("depleted input must not produce a successful partial");
    };
    assert_eq!(result.returned, 1);
    assert_eq!(result.next_start, Some(1));
    assert!(!result.complete);
    assert_eq!(
        result.error.as_deref(),
        Some(ReadBudgetError::InputExhausted.to_string().as_str())
    );
    transport.done();

    let mut legacy = SearchPager::new(0, 3, false);
    assert!(legacy.accept_page(first.clone()));
    assert!(legacy.accept_page(second.clone()));
    let expected = serde_json::to_value(legacy.finish(None)).unwrap();
    let output = fixture_pretty_wire(&expected).len();
    for cap in [output, output - 1] {
        let mut transport = ScriptedTransport::new([
            (
                Expected::Search {
                    start: "0",
                    limit: "3",
                },
                Ok(first.clone()),
            ),
            (
                Expected::Search {
                    start: "1",
                    limit: "2",
                },
                Ok(second.clone()),
            ),
        ]);
        let mut budget = ReadBudget::new(first_bytes + second_bytes, cap).unwrap();
        let result = read_with_budget(&mut transport, search_request(3), &mut budget);
        if cap == output {
            assert_eq!(result.unwrap().into_wire(), expected);
        } else {
            assert!(
                matches!(result, Err(PilotError::Budget(ReadBudgetError::OutputExceeded { limit })) if limit == cap)
            );
        }
        assert_eq!(
            budget.next_input_limit(),
            Err(ReadBudgetError::InputExhausted)
        );
        transport.done();
    }
}

#[test]
#[should_panic(expected = "fixture pager advanced unexpectedly")]
fn fixture_reply_after_completed_pager_fails_the_advancement_tripwire() {
    let mut pager = SearchPager::new(0, 1, false);
    assert!(pager.accept_page(fixture_page(Some(1), 1, 1)));
    assert!(pager.next_page().is_none());
    let mut budget = ReadBudget::new(FIXTURE_LIMIT, FIXTURE_LIMIT).unwrap();
    let value = fixture_page(Some(1), 1, 1);
    let bytes = value.to_string().len();
    let _ = accept_fixture_reply(pager, &mut budget, Ok((value, bytes)));
}

#[test]
fn malformed_or_failed_page_never_becomes_successful_empty_or_partial() {
    for first in [
        Err("fixture unavailable"),
        Ok(json!({"total":0})),
        Ok(json!({"total":0,"issues":[],"error":"failed"})),
        Ok(json!({"total":"0","issues":[]})),
    ] {
        let expected = first
            .as_ref()
            .err()
            .copied()
            .unwrap_or("invalid fixture page");
        let mut transport = ScriptedTransport::new([(
            Expected::Search {
                start: "0",
                limit: "3",
            },
            first,
        )]);
        assert!(
            matches!(read(&mut transport,search_request(3)),Err(PilotError::FirstPage(message)) if message == expected)
        );
        transport.done();
    }
    for second in [
        Err("fixture unavailable"),
        Ok(json!({"total":0,"issues":null})),
    ] {
        let expected = second
            .as_ref()
            .err()
            .copied()
            .unwrap_or("invalid fixture page");
        let mut transport = ScriptedTransport::new([
            (
                Expected::Search {
                    start: "0",
                    limit: "3",
                },
                Ok(fixture_page(Some(3), 1, 1)),
            ),
            (
                Expected::Search {
                    start: "1",
                    limit: "2",
                },
                second,
            ),
        ]);
        let Err(PilotError::Partial(result)) = read(&mut transport, search_request(3)) else {
            panic!("errored partial returned as success")
        };
        assert!(!result.complete);
        assert_eq!(result.returned, 1);
        assert_eq!(result.next_start, Some(1));
        assert_eq!(result.error.as_deref(), Some(expected));
        transport.done();
    }
}

// A synthetic *process boundary* comparison, not a claim about actual Radar,
// daemon, TLS, auth, HTTP, caching or a user's VDI. Both lanes must agree on
// fixture output and outcome before timing. No actual Radar executable is used.
fn fixture_binary() -> PathBuf {
    static BIN: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    BIN.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir
            .path()
            .join(format!("radar-read-pilot{}", std::env::consts::EXE_SUFFIX));
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/radar-read-pilot.rs");
        let status = crate::background_process::tool_command("rustc")
            .args(["--edition=2021", "-O"])
            .arg(source)
            .arg("-o")
            .arg(&bin)
            .status()
            .unwrap();
        assert!(status.success());
        (dir, bin)
    })
    .1
    .clone()
}

fn baseline_config() -> RadarConfig {
    RadarConfig {
        executable: fixture_binary(),
        timeout_seconds: 5,
        max_output_bytes: FIXTURE_LIMIT,
        no_daemon: true,
    }
}

fn fixture_pretty_wire(value: &Value) -> String {
    format!("{}\n", serde_json::to_string_pretty(value).unwrap())
}

fn scenario_page() -> Value {
    fixture_page(Some(200), 1, 100)
}

fn scenario_wire() -> Value {
    let page = scenario_page();
    // Independent golden result: the fixed synthetic CLI-style wire envelope.
    json!({"startAt":0,"maxResults":100,"total":200,"issues":page["issues"],"returned":100,"pages":1,
        "complete":false,"next_start":100,"error":null})
}

fn measure_direct(page: &str) -> Value {
    let mut transport = ScriptedTransport::raw(
        Expected::Search {
            start: "0",
            limit: "100",
        },
        page,
    );
    let result = read(&mut transport, search_request(100))
        .unwrap()
        .into_wire();
    transport.done();
    result
}

#[tokio::test]
async fn fixture_boundary_matches_success_and_nonzero_partial_rejection() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = baseline_config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    std::fs::write(
        cwd.path().join("fixture-result.json"),
        fixture_pretty_wire(&scenario_wire()),
    )
    .unwrap();
    let actual = bridge.read(search_request(100)).await.unwrap();
    assert_eq!(actual, measure_direct(&scenario_page().to_string()));
    assert_eq!(actual, scenario_wire());
    std::fs::write(
        cwd.path().join("fixture-result.json"),
        fixture_pretty_wire(&fixture_issue()),
    )
    .unwrap();
    assert_eq!(bridge.read(issue_request()).await.unwrap(), fixture_issue());

    let mut transport = ScriptedTransport::new([
        (
            Expected::Search {
                start: "0",
                limit: "100",
            },
            Ok(fixture_page(Some(200), 1, 1)),
        ),
        (
            Expected::Search {
                start: "1",
                limit: "99",
            },
            Err("fixture page failed"),
        ),
    ]);
    let Err(PilotError::Partial(partial)) = read(&mut transport, search_request(100)) else {
        panic!("partial must be rejected")
    };
    transport.done();
    std::fs::write(
        cwd.path().join("fixture-result.json"),
        fixture_pretty_wire(&serde_json::to_value(&partial).unwrap()),
    )
    .unwrap();
    std::fs::write(cwd.path().join("fixture-error"), "").unwrap();
    assert!(
        bridge.read(search_request(100)).await.is_err(),
        "a nonzero CLI partial is not success"
    );
}

fn assert_process_output_limit(result: anyhow::Result<Value>, limit: usize) {
    let error = result.expect_err("over-budget process output must be rejected");
    assert_eq!(error.to_string(), "Failed to read radar output");
    let expected = format!("Radar output exceeded {limit} bytes");
    assert!(
        error.chain().any(|cause| {
            cause.downcast_ref::<std::io::Error>().is_some_and(|io| {
                io.kind() == std::io::ErrorKind::Other && io.to_string() == expected
            })
        }),
        "expected the read_limited error, not timeout/start/parse/exit failure: {error:#}"
    );
}

#[tokio::test]
async fn fixture_process_and_direct_pretty_output_agree_at_exact_byte_boundary() {
    let cwd = tempfile::tempdir().unwrap();
    let raw = scenario_page().to_string();
    let golden = scenario_wire();
    let wire = fixture_pretty_wire(&golden);
    std::fs::write(cwd.path().join("fixture-result.json"), &wire).unwrap();
    for output in [wire.len(), wire.len() - 1] {
        let mut cfg = baseline_config();
        cfg.max_output_bytes = output;
        let bridge = RadarBridge::new(&cfg, cwd.path());
        let actual = bridge.read(search_request(100)).await;
        let mut transport = ScriptedTransport::raw(
            Expected::Search {
                start: "0",
                limit: "100",
            },
            &raw,
        );
        let mut budget = ReadBudget::new(raw.len(), output).unwrap();
        let direct = read_with_budget(&mut transport, search_request(100), &mut budget);
        if output == wire.len() {
            assert_eq!(actual.unwrap(), golden);
            assert_eq!(direct.unwrap().into_wire(), golden);
        } else {
            assert_process_output_limit(actual, output);
            assert!(
                matches!(direct, Err(PilotError::Budget(ReadBudgetError::OutputExceeded { limit })) if limit == output)
            );
        }
        transport.done();
    }
}

#[tokio::test]
async fn fixture_process_and_direct_issue_output_agree_at_exact_byte_boundary() {
    let cwd = tempfile::tempdir().unwrap();
    let golden = fixture_issue();
    let raw = golden.to_string();
    let wire = fixture_pretty_wire(&golden);
    std::fs::write(cwd.path().join("fixture-result.json"), &wire).unwrap();
    for output in [wire.len(), wire.len() - 1] {
        let mut cfg = baseline_config();
        cfg.max_output_bytes = output;
        let bridge = RadarBridge::new(&cfg, cwd.path());
        let actual = bridge.read(issue_request()).await;
        let mut transport = ScriptedTransport::raw(
            Expected::Issue {
                key: KEY,
                fields: ISSUE_FIELDS,
            },
            &raw,
        );
        let mut budget = ReadBudget::new(raw.len(), output).unwrap();
        let direct = read_with_budget(&mut transport, issue_request(), &mut budget);
        if output == wire.len() {
            assert_eq!(actual.unwrap(), golden);
            assert_eq!(direct.unwrap().into_wire(), golden);
        } else {
            assert_process_output_limit(actual, output);
            assert!(
                matches!(direct, Err(PilotError::Budget(ReadBudgetError::OutputExceeded { limit })) if limit == output)
            );
        }
        transport.done();
    }
}

fn stats(mut samples: Vec<f64>) -> Value {
    samples.sort_by(f64::total_cmp);
    let pick =
        |p: f64| samples[((samples.len() as f64 * p).ceil() as usize).clamp(1, samples.len()) - 1];
    json!({"samples":samples.len(),"p50_ms":pick(0.5),"p95_ms":pick(0.95)})
}

/// Report-only, never a timing gate. Build the synthetic child before timing,
/// warm both paths, then alternate ABBA with equal samples (32 per lane).
#[tokio::test]
#[ignore = "report-only synthetic process-boundary timing; execute explicitly on benchmark day"]
async fn benchmark_fixture_boundary_abba() {
    let cwd = tempfile::tempdir().unwrap();
    let cfg = baseline_config();
    let bridge = RadarBridge::new(&cfg, cwd.path());
    let page = scenario_page().to_string();
    let golden = scenario_wire();
    std::fs::write(
        cwd.path().join("fixture-result.json"),
        fixture_pretty_wire(&golden),
    )
    .unwrap();
    assert_eq!(measure_direct(&page), golden);
    assert_eq!(bridge.read(search_request(100)).await.unwrap(), golden);
    let mut baseline = Vec::new();
    let mut direct = Vec::new();
    for _ in 0..16 {
        for process in [true, false, false, true] {
            let start = Instant::now();
            let result = if process {
                bridge.read(search_request(100)).await.unwrap()
            } else {
                measure_direct(&page)
            };
            let elapsed = start.elapsed().as_secs_f64() * 1000.;
            assert_eq!(result, golden);
            if process {
                baseline.push(elapsed)
            } else {
                direct.push(elapsed)
            }
        }
    }
    println!(
        "{}",
        json!({
            "scope":"synthetic process boundary only; no real Radar, HTTP, daemon or credentials",
            "fixture":"100 returned, 200 total, complete=false",
            "sequence":"ABBA after one warm call per lane",
            "subprocess_stub":stats(baseline),
            "direct_typed_fixture":stats(direct),
            "cpu":null,"rss":null,
            "resource_note":"CPU and RSS require separate OS process-tree sampling; not comparable from parent-only snapshots"
        })
    );
}
