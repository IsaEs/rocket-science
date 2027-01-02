//! Narrow Jira read adapter over the already resolved Radar transport.
//!
//! It does not resolve settings, credentials, profile, cache or a new client.
//! This scope deliberately exposes no generic HTTP method, URL getter or
//! mutation, and remains internal to the Jira module until ownership of a
//! reusable configured context has been reviewed.
use crate::client::RadarHttp;
use crate::path_segment::path_segment;
#[cfg(any(test, feature = "configured-read"))]
use crate::read_control::ReadControl;
use anyhow::Result;
use radar_core::jira::{
    IssueReadRequest, SearchPager, SearchReadFailure, SearchReadRequest, SearchResult,
};
use serde_json::Value;
use zeroize::Zeroizing;

pub(super) struct JiraReadClient<'a> {
    http: &'a RadarHttp,
    api_base: &'a str,
    token: &'a Zeroizing<String>,
}

impl<'a> JiraReadClient<'a> {
    // Borrow the existing normalized base and resolved secret; never construct
    // a second source of configuration, cache, or HTTP policy.
    pub(super) fn new(
        http: &'a RadarHttp,
        api_base: &'a str,
        token: &'a Zeroizing<String>,
    ) -> Self {
        Self {
            http,
            api_base,
            token,
        }
    }

    pub(super) async fn issue(&self, issue: &IssueReadRequest<'_>) -> Result<Value> {
        let endpoint = format!("{}/issue/{}", self.api_base, path_segment(issue.key()));
        let req = self
            .http
            .get(&endpoint)
            .bearer_auth(self.token.as_str())
            .query(&[("fields", issue.fields())]);
        self.http.send_json(req, "Jira").await
    }

    pub(super) async fn search(
        &self,
        search: &SearchReadRequest<'_>,
        pager: SearchPager,
    ) -> Result<SearchResult, SearchReadFailure<anyhow::Error>> {
        let endpoint = format!("{}/search", self.api_base);
        pager
            .read_with(
                |page_request| {
                    let req = self
                        .http
                        .get(&endpoint)
                        .bearer_auth(self.token.as_str())
                        .query(&search.query_for_page(page_request));
                    self.http.send_json(req, "Jira")
                },
                |error| format!("{error:#}"),
            )
            .await
    }

    #[cfg(feature = "configured-read")]
    #[allow(
        dead_code,
        reason = "configured library, not the feature-unified binary"
    )]
    pub(super) async fn issue_bounded(
        &self,
        issue: &IssueReadRequest<'_>,
        budget: &mut radar_core::budget::ReadBudget,
        control: &ReadControl,
    ) -> Result<Value> {
        let endpoint = format!("{}/issue/{}", self.api_base, path_segment(issue.key()));
        let req = self
            .http
            .get(&endpoint)
            .bearer_auth(self.token.as_str())
            .query(&[("fields", issue.fields())]);
        let (value, bytes) = self
            .http
            .send_bounded_fresh_json_until(req, "Jira", budget.next_input_limit()?, Some(control))
            .await?;
        budget.charge_input(bytes)?;
        if value["key"].as_str() != Some(issue.key()) || !value["fields"].is_object() {
            return Err(InvalidJiraReadResponse.into());
        }
        budget.check_pretty_output(&value)?;
        Ok(value)
    }

    /// Bounded direct lane. Legacy JiraClient still uses search().
    #[cfg(any(test, feature = "configured-read"))]
    #[allow(dead_code, reason = "configured library and executable fixtures only")]
    pub(super) async fn search_bounded(
        &self,
        search: &SearchReadRequest<'_>,
        pager: SearchPager,
        budget: &mut radar_core::budget::ReadBudget,
        control: Option<&ReadControl>,
    ) -> Result<SearchResult, radar_core::jira::BoundedSearchFailure<anyhow::Error>> {
        let endpoint = format!("{}/search", self.api_base);
        pager
            .read_bounded_with(
                budget,
                |page_request, remaining| {
                    let req = self
                        .http
                        .get(&endpoint)
                        .bearer_auth(self.token.as_str())
                        .query(&search.query_for_page(page_request));
                    async move {
                        let (value, bytes) = self
                            .http
                            .send_bounded_fresh_json_until(req, "Jira", remaining, control)
                            .await?;
                        // Strict direct lane follows TED's fixture validation;
                        // malformed pages cannot be mistaken for complete empty lists.
                        if !value["issues"].is_array()
                            || !value["error"].is_null()
                            || (!value["total"].is_null() && !value["total"].is_u64())
                        {
                            return Err(InvalidJiraReadResponse.into());
                        }
                        Ok((value, bytes))
                    }
                },
                |error| format!("{error:#}"),
            )
            .await
    }
}

#[cfg(any(test, feature = "configured-read"))]
#[derive(Debug)]
pub(super) struct InvalidJiraReadResponse;

#[cfg(any(test, feature = "configured-read"))]
impl std::fmt::Display for InvalidJiraReadResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Invalid Jira read response")
    }
}

#[cfg(any(test, feature = "configured-read"))]
impl std::error::Error for InvalidJiraReadResponse {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::HttpStatusError;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    const BASE: &str = "https://jira.invalid/rest/api/2";
    const TOKEN: &str = "synthetic-token";

    #[cfg(feature = "configured-read")]
    #[tokio::test]
    async fn legacy_and_bounded_issue_adapters_send_exact_same_wire_request() {
        use crate::read_control::ReadControl;
        use radar_core::budget::ReadBudget;
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = calls.clone();
        let http = RadarHttp::with_mock(Arc::new(move |request| {
            assert_eq!(request.headers()["authorization"], "Bearer synthetic-token");
            seen.lock().unwrap().push((
                request.method().clone(),
                request.url().path().to_owned(),
                request.url().query().unwrap().to_owned(),
            ));
            (200, r#"{"key":"DEMO-1","fields":{}}"#.into())
        }))
        .fresh_copy();
        let token = Zeroizing::new(TOKEN.to_owned());
        let reader = JiraReadClient::new(&http, BASE, &token);
        for extra in [None, Some("customfield_10000,customfield_10001")] {
            let issue = IssueReadRequest::new("DEMO-1", extra).unwrap();
            let legacy = reader.issue(&issue).await.unwrap();
            let bounded = reader
                .issue_bounded(
                    &issue,
                    &mut ReadBudget::new(4096, 4096).unwrap(),
                    &ReadControl::new(
                        tokio::time::Instant::now() + std::time::Duration::from_secs(3),
                    ),
                )
                .await
                .unwrap();
            assert_eq!(legacy, bounded);
        }
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[0], calls[1]);
        assert_eq!(calls[2], calls[3]);
        assert_eq!(calls[0].0, reqwest::Method::GET);
        assert_eq!(calls[0].1, "/rest/api/2/issue/DEMO-1");
        assert!(calls[2]
            .2
            .ends_with("%2Ccustomfield_10000%2Ccustomfield_10001"));
    }

    #[tokio::test]
    async fn typed_issue_uses_one_encoded_segment_and_exact_fields() {
        let calls = Arc::new(Mutex::new(0));
        let seen = calls.clone();
        let http = RadarHttp::with_mock(Arc::new(move |request| {
            *seen.lock().unwrap() += 1;
            assert_eq!(request.method(), reqwest::Method::GET);
            assert_eq!(request.url().path(), "/rest/api/2/issue/opaque%2Fkey");
            assert_eq!(
                request.headers()["authorization"].to_str().unwrap(),
                "Bearer synthetic-token"
            );
            assert_eq!(
                request.url().query_pairs().collect::<Vec<_>>(),
                [(
                    "fields".into(),
                    "summary,status,assignee,reporter,priority,description,comment,subtasks,issuelinks,created,updated,labels,parent,customfield_10000".into()
                )]
            );
            (
                200,
                json!({"key":"opaque/key","fields":{"summary":"fixture"}}).to_string(),
            )
        }));
        let token = Zeroizing::new(TOKEN.to_owned());
        let reader = JiraReadClient::new(&http, BASE, &token);
        let issue = IssueReadRequest::new("opaque/key", Some("customfield_10000")).unwrap();
        assert_eq!(reader.issue(&issue).await.unwrap()["key"], "opaque/key");
        assert_eq!(*calls.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn fixture_typed_search_uses_actual_decoded_page_bytes_and_wire_limit() {
        use radar_core::{
            budget::{ReadBudget, ReadBudgetError},
            jira::BoundedSearchFailure,
        };

        let first = json!({"total":3,"issues":[{"key":"DEMO-1","fields":{"summary":"Türkçe"}}]});
        let second = json!({"total":3,"issues":[{"key":"DEMO-2"},{"key":"DEMO-3"}]});
        let first_body = first.to_string();
        let second_body = serde_json::to_string_pretty(&second).unwrap(); // real whitespace must be charged
        let first_bytes = first_body.len();
        let second_bytes = second_body.len();
        let mut expected = SearchPager::new(0, 3, false);
        expected.accept_page(first);
        expected.accept_page(second);
        let expected = expected.finish(None);
        let wire_limit = serde_json::to_string_pretty(&serde_json::to_value(&expected).unwrap())
            .unwrap()
            .len()
            + 1;
        for (input, output, expected_calls) in [
            (first_bytes + second_bytes, wire_limit, 2),
            (first_bytes, wire_limit, 1),
            (first_bytes + second_bytes, wire_limit - 1, 2),
        ] {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let calls = seen.clone();
            let first_body = first_body.clone();
            let second_body = second_body.clone();
            let http = RadarHttp::with_mock(Arc::new(move |request| {
                assert_eq!(request.method(), reqwest::Method::GET);
                assert_eq!(request.url().path(), "/rest/api/2/search");
                let start = request
                    .url()
                    .query_pairs()
                    .find(|(k, _)| k == "startAt")
                    .unwrap()
                    .1
                    .parse::<u64>()
                    .unwrap();
                calls.lock().unwrap().push(start);
                match start {
                    0 => (200, first_body.clone()),
                    1 => (200, second_body.clone()),
                    _ => panic!("unexpected request"),
                }
            }))
            .fresh_copy();
            let token = Zeroizing::new(TOKEN.to_owned());
            let reader = JiraReadClient::new(&http, BASE, &token);
            let mut budget = ReadBudget::new(input, output).unwrap();
            let outcome = reader
                .search_bounded(
                    &SearchReadRequest::new("project = DEMO", Some("summary")),
                    SearchPager::new(0, 3, false),
                    &mut budget,
                    None,
                )
                .await;
            assert_eq!(seen.lock().unwrap().len(), expected_calls);
            if input == first_bytes {
                let Err(BoundedSearchFailure::Read(SearchReadFailure::Partial { source, result })) =
                    outcome
                else {
                    panic!("expected partial budget failure");
                };
                assert_eq!(
                    source.downcast_ref::<ReadBudgetError>(),
                    Some(&ReadBudgetError::InputExhausted)
                );
                assert_eq!(result.returned, 1);
                assert!(!result.complete);
            } else if output < wire_limit {
                assert!(
                    matches!(outcome, Err(BoundedSearchFailure::Output(ReadBudgetError::OutputExceeded { limit })) if limit == output)
                );
            } else {
                assert_eq!(outcome.unwrap(), expected);
            }
        }
    }

    #[tokio::test]
    async fn typed_search_preserves_first_and_late_http_errors_and_stops_fetching() {
        for first_error in [true, false] {
            let calls = Arc::new(Mutex::new(Vec::new()));
            let seen = calls.clone();
            let http = RadarHttp::with_mock(Arc::new(move |request| {
                assert_eq!(request.method(), reqwest::Method::GET);
                assert_eq!(request.url().path(), "/rest/api/2/search");
                assert_eq!(
                    request.headers()["authorization"].to_str().unwrap(),
                    "Bearer synthetic-token"
                );
                let query = request.url().query().unwrap().to_owned();
                let mut calls = seen.lock().unwrap();
                calls.push(query);
                if first_error || calls.len() == 2 {
                    (403, "synthetic refusal".into())
                } else {
                    (
                        200,
                        json!({
                            "total": 101,
                            "issues": vec![json!({"key":"DEMO-1","fields":{}});100]
                        })
                        .to_string(),
                    )
                }
            }));
            let token = Zeroizing::new(TOKEN.to_owned());
            let reader = JiraReadClient::new(&http, BASE, &token);
            let search =
                SearchReadRequest::new("project = DEMO AND text ~ \"x&y\"", Some("summary,status"));
            let failure = reader
                .search(&search, SearchPager::new(0, 101, false))
                .await
                .unwrap_err();
            match (first_error, failure) {
                (true, SearchReadFailure::FirstPage(error)) => {
                    assert_eq!(error.downcast_ref::<HttpStatusError>().unwrap().status, 403);
                }
                (false, SearchReadFailure::Partial { source, result }) => {
                    assert_eq!(
                        source.downcast_ref::<HttpStatusError>().unwrap().status,
                        403
                    );
                    assert_eq!(result.pages, 1);
                    assert_eq!(result.returned, 100);
                    assert!(!result.complete);
                    assert_eq!(result.next_start, Some(100));
                    assert_eq!(
                        result.error.as_deref(),
                        Some("Jira HTTP 403: synthetic refusal")
                    );
                }
                _ => panic!("wrong first/late failure disposition"),
            }
            let calls = calls.lock().unwrap();
            assert_eq!(calls[0], "jql=project+%3D+DEMO+AND+text+%7E+%22x%26y%22&startAt=0&maxResults=100&fields=summary%2Cstatus");
            assert_eq!(calls.len(), if first_error { 1 } else { 2 });
            if !first_error {
                assert_eq!(calls[1], "jql=project+%3D+DEMO+AND+text+%7E+%22x%26y%22&startAt=100&maxResults=1&fields=summary%2Cstatus");
            }
        }
    }
}
