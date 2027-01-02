//! Transport-independent Jira read descriptors, search pagination and result assembly.

use crate::budget::{ReadBudget, ReadBudgetError};
use serde::Serialize;
use serde_json::Value;
use std::{borrow::Cow, fmt, future::Future};

/// Jira page size limit (servers commonly impose a maximum of 100).
pub const SEARCH_PAGE_SIZE: u32 = 100;
/// Maximum total number of results requested by `--all` or a single search.
pub const SEARCH_ALL_CAP: u32 = 5000;

/// Next bounded page to fetch, obtainable only from SearchPager.
/// The transport owns how these parameters are sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchPageRequest {
    start_at: u64,
    max_results: u32,
}

const ISSUE_FIELDS: &str = "summary,status,assignee,reporter,priority,description,comment,subtasks,issuelinks,created,updated,labels,parent";
const SEARCH_FIELDS: &str = "summary,status,assignee,priority,updated";

/// Invalid extra field IDs on a single-issue read. This is a local input
/// error, not a transport refusal or evidence of remote authorization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidIssueFields;

impl fmt::Display for InvalidIssueFields {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Jira extra fields must be comma-separated field IDs")
    }
}

impl std::error::Error for InvalidIssueFields {}

/// A single read-only Jira issue request. The key remains opaque to preserve
/// existing Jira key/ID handling; adapters MUST encode it as one path segment,
/// never treat it as a URL or concatenate it into a multi-segment path.
/// Extra fields use Radar's existing strict comma-separated-ID validation.
pub struct IssueReadRequest<'a> {
    key: &'a str,
    fields: Cow<'static, str>,
}

impl<'a> IssueReadRequest<'a> {
    pub fn new(key: &'a str, extra_fields: Option<&str>) -> Result<Self, InvalidIssueFields> {
        let fields = match extra_fields {
            None => Cow::Borrowed(ISSUE_FIELDS),
            Some(extra) => {
                if extra.split(',').any(|field| {
                    field.is_empty()
                        || !field
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                }) {
                    return Err(InvalidIssueFields);
                }
                Cow::Owned(format!("{ISSUE_FIELDS},{extra}"))
            }
        };
        Ok(Self { key, fields })
    }

    /// Opaque key or numeric ID, not an encoded path or URL.
    pub fn key(&self) -> &'a str {
        self.key
    }

    /// Exact single-issue fields query, in existing order.
    pub fn fields(&self) -> &str {
        &self.fields
    }
}

/// The static parameters of a read-only paged Jira search. JQL and field
/// selection are opaque query values (Jira validates their syntax); adapters
/// must use query parameter encoding rather than parse/interpolate them.
pub struct SearchReadRequest<'a> {
    jql: &'a str,
    fields: &'a str,
}

impl<'a> SearchReadRequest<'a> {
    pub fn new(jql: &'a str, fields: Option<&'a str>) -> Self {
        Self {
            jql,
            fields: fields.unwrap_or(SEARCH_FIELDS),
        }
    }

    /// Bind precisely the next page produced by SearchPager. Excludes method,
    /// endpoint, auth, and all write actions from the descriptor.
    pub fn query_for_page(&self, page: SearchPageRequest) -> [(&'static str, Cow<'_, str>); 4] {
        [
            ("jql", Cow::Borrowed(self.jql)),
            ("startAt", Cow::Owned(page.start_at.to_string())),
            ("maxResults", Cow::Owned(page.max_results.to_string())),
            ("fields", Cow::Borrowed(self.fields)),
        ]
    }
}

/// Existing Radar search-result wire shape. Unknown totals stay unknown.
#[derive(Debug, Serialize, PartialEq)]
pub struct SearchResult {
    #[serde(rename = "startAt")]
    pub start_at: u32,
    #[serde(rename = "maxResults")]
    pub max_results: u32,
    pub total: Option<u64>,
    pub issues: Vec<Value>,
    pub returned: usize,
    pub pages: u32,
    pub complete: bool,
    pub next_start: Option<u64>,
    pub error: Option<String>,
}

/// A failed read is distinct from a successful (possibly incomplete) search.
#[derive(Debug)]
pub enum SearchReadFailure<E> {
    FirstPage(E),
    /// The adapter decides how to surface errored partial results, but cannot
    /// accidentally lose the transport error or accumulated page evidence.
    Partial {
        source: E,
        result: SearchResult,
    },
}

/// A bounded search never treats a transport/budget failure as success.
/// Partial read evidence is internal and must not be serialized as a
/// successful (or implicitly output-budget-checked) result.
#[derive(Debug)]
pub enum BoundedSearchFailure<E> {
    Read(SearchReadFailure<E>),
    Output(ReadBudgetError),
}

/// One search's local state. This deliberately preserves Radar's existing
/// semantics, including partial results and unknown totals.
pub struct SearchPager {
    start: u32,
    wanted: u32,
    issues: Vec<Value>,
    total: Option<u64>,
    pages: u32,
    cursor: u64,
    finished: bool,
}

impl SearchPager {
    pub fn new(start: u32, limit: u32, all: bool) -> Self {
        let wanted = if all {
            SEARCH_ALL_CAP
        } else {
            limit.clamp(1, SEARCH_ALL_CAP)
        };
        Self {
            start,
            wanted,
            issues: Vec::new(),
            total: None,
            pages: 0,
            cursor: u64::from(start),
            finished: false,
        }
    }

    pub fn next_page(&self) -> Option<SearchPageRequest> {
        if self.finished || self.issues.len() >= self.wanted as usize {
            return None;
        }
        Some(SearchPageRequest {
            start_at: self.cursor,
            max_results: (self.wanted - self.issues.len() as u32).min(SEARCH_PAGE_SIZE),
        })
    }

    pub fn pages_read(&self) -> u32 {
        self.pages
    }

    /// Consume one reply to the current page request. Returns false when no
    /// request was pending; a completed search cannot accidentally accept more pages.
    pub fn accept_page(&mut self, page: Value) -> bool {
        let Some(request) = self.next_page() else {
            return false;
        };
        self.pages += 1;
        self.total = page["total"].as_u64().or(self.total);
        let batch = page["issues"].as_array().cloned().unwrap_or_default();
        if batch.is_empty() {
            self.finished = true;
            return true;
        }
        let short = batch.len() < request.max_results as usize;
        self.cursor += batch.len() as u64;
        self.issues.extend(batch);
        // Without a total, a short page ends pagination but does not establish
        // completeness. Preserve the earlier known total if a later page omits it.
        self.finished = self.total.map_or(short, |total| self.cursor >= total);
        true
    }

    /// Apply an adapter's result for the current page. Both synchronous
    /// fixtures and asynchronous clients share the first/late error policy.
    /// Only the caller chooses the printable error representation.
    pub fn accept_reply<E>(
        mut self,
        reply: Result<Value, E>,
        format_error: impl FnOnce(&E) -> String,
    ) -> Result<Self, SearchReadFailure<E>> {
        match reply {
            Ok(page) => {
                // Only accept a response when the pager requested a page;
                // a completed pager remains unchanged.
                self.accept_page(page);
                Ok(self)
            }
            Err(source) if self.pages_read() == 0 => Err(SearchReadFailure::FirstPage(source)),
            Err(source) => {
                let message = format_error(&source);
                Err(SearchReadFailure::Partial {
                    source,
                    result: self.finish(Some(message)),
                })
            }
        }
    }

    /// Drive the exact existing pagination state machine using an injected
    /// asynchronous page reader. No URL, authentication, timeout, cache,
    /// retries or runtime are selected here. One page is awaited at a time.
    /// The adapter owns the request descriptor and sends only the typed page.
    pub async fn read_with<E, F, Fut>(
        mut self,
        mut fetch: F,
        format_error: impl Fn(&E) -> String,
    ) -> Result<SearchResult, SearchReadFailure<E>>
    where
        F: FnMut(SearchPageRequest) -> Fut,
        Fut: Future<Output = Result<Value, E>>,
    {
        while let Some(page) = self.next_page() {
            self = self.accept_reply(fetch(page).await, &format_error)?;
        }
        Ok(self.finish(None))
    }

    /// Apply one bounded reply, also usable by a synchronous transport
    /// fixture. Charge the bytes before accepting the page. The caller must
    /// obtain the remaining input limit before requesting a page.
    pub fn accept_bounded_reply<E: From<ReadBudgetError>>(
        self,
        budget: &mut ReadBudget,
        reply: Result<(Value, usize), E>,
        format_error: impl FnOnce(&E) -> String,
    ) -> Result<Self, SearchReadFailure<E>> {
        let reply = reply.and_then(|(value, bytes)| {
            budget.charge_input(bytes).map_err(E::from)?;
            Ok(value)
        });
        self.accept_reply(reply, format_error)
    }

    /// Assemble a successful bounded result only if the pretty JSON wire
    /// (including newline) fits. Shared by synchronous/async adapters.
    pub fn finish_bounded(self, budget: &ReadBudget) -> Result<SearchResult, ReadBudgetError> {
        let result = self.finish(None);
        budget.check_pretty_output(&result)?;
        Ok(result)
    }

    /// Bounded direct-read driver, separate from the legacy path. Each
    /// request gets only the remaining decoded-input cap. Charge the actual
    /// consumed bytes before admitting its page; an exhausted budget fails
    /// before another fetch. Enforce pretty+newline output size before a
    /// successful result is returned.
    pub async fn read_bounded_with<E, F, Fut>(
        mut self,
        budget: &mut ReadBudget,
        mut fetch: F,
        format_error: impl Fn(&E) -> String,
    ) -> Result<SearchResult, BoundedSearchFailure<E>>
    where
        E: From<ReadBudgetError>,
        F: FnMut(SearchPageRequest, usize) -> Fut,
        Fut: Future<Output = Result<(Value, usize), E>>,
    {
        while let Some(page) = self.next_page() {
            let reply = match budget.next_input_limit() {
                Ok(cap) => fetch(page, cap).await,
                Err(error) => Err(E::from(error)),
            };
            self = self
                .accept_bounded_reply(budget, reply, &format_error)
                .map_err(BoundedSearchFailure::Read)?;
        }
        self.finish_bounded(budget)
            .map_err(BoundedSearchFailure::Output)
    }

    /// Assemble the existing wire shape. A transport failure after a successful
    /// first page is represented by `error`; callers still return first-page
    /// errors as typed transport errors rather than constructing a result.
    pub fn finish(mut self, error: Option<String>) -> SearchResult {
        self.issues.truncate(self.wanted as usize);
        let returned = self.issues.len();
        let end = u64::from(self.start) + returned as u64;
        let remaining = self.total.map(|total| total.saturating_sub(end));
        let complete = error.is_none() && remaining == Some(0);
        SearchResult {
            start_at: self.start,
            max_results: self.wanted,
            total: self.total,
            issues: self.issues,
            returned,
            pages: self.pages,
            complete,
            next_start: (!complete).then_some(end),
            error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page(total: Option<u64>, count: usize) -> Value {
        json!({"total": total, "issues": vec![json!({"key": "EXAMPLE-1"}); count]})
    }

    fn poll_ready<T>(future: impl Future<Output = T>) -> T {
        let mut future = std::pin::pin!(future);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        match future.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(value) => value,
            std::task::Poll::Pending => panic!("ready fixture unexpectedly pending"),
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum BoundedFixtureError {
        Budget(ReadBudgetError),
        Transport(u16),
    }

    impl From<ReadBudgetError> for BoundedFixtureError {
        fn from(error: ReadBudgetError) -> Self {
            Self::Budget(error)
        }
    }

    #[test]
    fn bounded_search_charges_cumulative_input_and_exact_pretty_wire() {
        let first = page(Some(3), 1);
        let second = page(Some(3), 2);
        let first_bytes = first.to_string().len();
        let second_bytes = second.to_string().len();
        let mut legacy = SearchPager::new(0, 3, false);
        legacy.accept_page(first.clone());
        legacy.accept_page(second.clone());
        let expected = legacy.finish(None);
        let wire = serde_json::to_value(&expected).unwrap();
        let output_bytes = serde_json::to_string_pretty(&wire).unwrap().len() + 1;
        for output_limit in [output_bytes, output_bytes - 1] {
            let mut budget = ReadBudget::new(first_bytes + second_bytes, output_limit).unwrap();
            let mut replies =
                [(first.clone(), first_bytes), (second.clone(), second_bytes)].into_iter();
            let mut calls = Vec::new();
            let result = poll_ready(SearchPager::new(0, 3, false).read_bounded_with(
                &mut budget,
                |page, remaining| {
                    calls.push((page.start_at, page.max_results, remaining));
                    std::future::ready(Ok::<_, BoundedFixtureError>(replies.next().unwrap()))
                },
                |error| format!("{error:?}"),
            ));
            assert_eq!(
                calls,
                [(0, 3, first_bytes + second_bytes), (1, 2, second_bytes)]
            );
            assert_eq!(
                budget.next_input_limit(),
                Err(ReadBudgetError::InputExhausted)
            );
            if output_limit == output_bytes {
                assert_eq!(result.unwrap(), expected);
            } else {
                assert!(
                    matches!(result, Err(BoundedSearchFailure::Output(ReadBudgetError::OutputExceeded { limit })) if limit == output_limit)
                );
            }
        }
    }

    #[test]
    fn bounded_search_zero_remaining_stops_before_transport_and_retains_partial() {
        let first = page(Some(3), 1);
        let first_bytes = first.to_string().len();
        let mut budget = ReadBudget::new(first_bytes, 1).unwrap();
        let mut calls = 0;
        let outcome = poll_ready(SearchPager::new(0, 3, false).read_bounded_with(
            &mut budget,
            |_, remaining| {
                calls += 1;
                assert_eq!(remaining, first_bytes);
                std::future::ready(Ok::<_, BoundedFixtureError>((first.clone(), first_bytes)))
            },
            |error| format!("{error:?}"),
        ));
        assert_eq!(
            calls, 1,
            "zero remaining input must not make another request"
        );
        let Err(BoundedSearchFailure::Read(SearchReadFailure::Partial { source, result })) =
            outcome
        else {
            panic!("expected errored partial, not success");
        };
        assert_eq!(
            source,
            BoundedFixtureError::Budget(ReadBudgetError::InputExhausted)
        );
        assert!(!result.complete);
        assert_eq!(result.returned, 1);
        assert_eq!(result.pages, 1);
        assert_eq!(result.next_start, Some(1));
        assert!(result.error.is_some());
    }

    #[test]
    fn bounded_search_rejects_overreported_page_and_preserves_transport_failure_type() {
        let mut budget = ReadBudget::new(5, 1000).unwrap();
        let outcome = poll_ready(SearchPager::new(0, 3, false).read_bounded_with(
            &mut budget,
            |_, _| std::future::ready(Ok::<_, BoundedFixtureError>((page(Some(3), 3), 6))),
            |error| format!("{error:?}"),
        ));
        assert!(matches!(
            outcome,
            Err(BoundedSearchFailure::Read(SearchReadFailure::FirstPage(
                BoundedFixtureError::Budget(ReadBudgetError::InputExceeded {
                    remaining: 5,
                    decoded: 6
                })
            )))
        ));
        assert_eq!(budget.next_input_limit(), Ok(5));

        let mut budget = ReadBudget::new(100, 1000).unwrap();
        let mut replies = [
            Ok((page(Some(3), 1), 10)),
            Err(BoundedFixtureError::Transport(403)),
        ]
        .into_iter();
        let outcome = poll_ready(SearchPager::new(0, 3, false).read_bounded_with(
            &mut budget,
            |_, _| std::future::ready(replies.next().unwrap()),
            |error| format!("{error:?}"),
        ));
        let Err(BoundedSearchFailure::Read(SearchReadFailure::Partial { source, result })) =
            outcome
        else {
            panic!("expected typed partial transport error");
        };
        assert_eq!(source, BoundedFixtureError::Transport(403));
        assert!(!result.complete);
        assert_eq!(result.returned, 1);
        assert_eq!(result.pages, 1);
        assert_eq!(budget.next_input_limit(), Ok(90));
    }

    #[test]
    fn injected_search_stops_after_failure_and_preserves_exact_partial_evidence() {
        let mut calls = Vec::new();
        let mut replies = [
            Ok(page(Some(250), 100)),
            Err(403_u16),
            Ok(page(Some(250), 100)),
        ]
        .into_iter();
        let error = poll_ready(SearchPager::new(0, 250, false).read_with(
            |page| {
                calls.push((page.start_at, page.max_results));
                std::future::ready(replies.next().unwrap())
            },
            |status| format!("fixture status {status}"),
        ))
        .unwrap_err();
        assert_eq!(calls, [(0, 100), (100, 100)]);
        let SearchReadFailure::Partial { source, result } = error else {
            panic!("expected partial evidence");
        };
        assert_eq!(source, 403);
        assert_eq!(result.returned, 100);
        assert_eq!(result.pages, 1);
        assert_eq!(result.next_start, Some(100));
        assert!(!result.complete);
        assert_eq!(result.error.as_deref(), Some("fixture status 403"));

        let error = poll_ready(SearchPager::new(0, 10, false).read_with(
            |_| std::future::ready(Err::<Value, _>(401_u16)),
            |_| panic!("first page error must not be flattened"),
        ))
        .unwrap_err();
        assert!(matches!(error, SearchReadFailure::FirstPage(401)));
    }

    #[test]
    fn injected_search_clamps_final_page_and_retains_legacy_malformed_response_policy() {
        let mut calls = Vec::new();
        let mut replies = [page(Some(105), 100), page(Some(105), 5)].into_iter();
        let result = poll_ready(SearchPager::new(0, 105, false).read_with(
            |page| {
                calls.push((page.start_at, page.max_results));
                std::future::ready(Ok::<_, &'static str>(replies.next().unwrap()))
            },
            |error| error.to_string(),
        ))
        .unwrap();
        assert_eq!(calls, [(0, 100), (100, 5)]);
        assert_eq!(result.returned, 105);
        assert!(result.complete);

        // Legacy Radar considers a missing issues array an empty page. The
        // fixture transport may reject this sooner, without changing Radar.
        let result = poll_ready(SearchPager::new(0, 10, false).read_with(
            |_| std::future::ready(Ok::<_, &'static str>(json!({}))),
            |error| error.to_string(),
        ))
        .unwrap();
        assert_eq!(result.returned, 0);
        assert_eq!(result.pages, 1);
        assert!(!result.complete);
        assert!(result.error.is_none());
    }

    #[test]
    fn issue_read_descriptor_keeps_opaque_key_and_exact_fields() {
        let request = IssueReadRequest::new("PROJ-7", None).unwrap();
        assert_eq!(request.key(), "PROJ-7");
        assert_eq!(request.fields(), ISSUE_FIELDS);
        let request =
            IssueReadRequest::new("numeric/id", Some("customfield_10000,labels")).unwrap();
        assert_eq!(request.key(), "numeric/id");
        assert_eq!(
            request.fields(),
            "summary,status,assignee,reporter,priority,description,comment,subtasks,issuelinks,created,updated,labels,parent,customfield_10000,labels"
        );
        for invalid in [
            "",
            "label,",
            ",label",
            "l abel",
            "some-field",
            "é",
            "label,,status",
        ] {
            assert_eq!(
                IssueReadRequest::new("PROJ-7", Some(invalid)).err(),
                Some(InvalidIssueFields)
            );
        }
        assert_eq!(
            InvalidIssueFields.to_string(),
            "Jira extra fields must be comma-separated field IDs"
        );
    }

    #[test]
    fn search_read_descriptor_preserves_query_order_defaults_and_opaque_values() {
        let page = SearchPager::new(100, 42, false).next_page().unwrap();
        let request = SearchReadRequest::new("project = PROJ AND text ~ \"x&y\"", None);
        let query = request.query_for_page(page);
        assert_eq!(
            query,
            [
                ("jql", Cow::Borrowed("project = PROJ AND text ~ \"x&y\"")),
                ("startAt", Cow::Borrowed("100")),
                ("maxResults", Cow::Borrowed("42")),
                (
                    "fields",
                    Cow::Borrowed("summary,status,assignee,priority,updated")
                ),
            ]
        );
        for fields in ["*all,-comment", ""] {
            let request = SearchReadRequest::new("", Some(fields));
            assert_eq!(request.query_for_page(page)[3].1, fields);
        }
    }

    #[test]
    fn pages_follow_actual_batch_size_and_preserve_known_total() {
        let mut pager = SearchPager::new(200, 500, false);
        assert_eq!(
            pager.next_page(),
            Some(SearchPageRequest {
                start_at: 200,
                max_results: 100
            })
        );
        assert!(pager.accept_page(page(Some(230), 10)));
        assert_eq!(
            pager.next_page(),
            Some(SearchPageRequest {
                start_at: 210,
                max_results: 100
            })
        );
        assert!(pager.accept_page(page(None, 20)));
        assert_eq!(pager.pages_read(), 2);
        assert!(pager.next_page().is_none());
        assert!(!pager.accept_page(page(Some(230), 1)));
        let result = pager.finish(None);
        assert_eq!(result.total, Some(230));
        assert_eq!(result.returned, 30);
        assert!(result.complete);
        assert_eq!(result.next_start, None);
    }

    #[test]
    fn unknown_total_and_empty_page_are_not_proof_of_completeness() {
        let mut pager = SearchPager::new(7, 100, false);
        assert!(pager.accept_page(page(None, 1)));
        assert!(pager.next_page().is_none());
        let result = pager.finish(None);
        assert!(!result.complete);
        assert_eq!(result.next_start, Some(8));
        let mut pager = SearchPager::new(5, 10, false);
        assert!(pager.accept_page(page(Some(50), 0)));
        assert_eq!(pager.finish(None).next_start, Some(5));
    }

    #[test]
    fn partial_error_and_exact_wire_shape() {
        let mut pager = SearchPager::new(2, 0, true);
        assert!(pager.accept_page(json!({"total": 4, "issues": [{"key":"EXAMPLE-3"}]})));
        let result = pager.finish(Some("fixture failed".into()));
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            json!({
                "startAt":2,"maxResults":5000,"total":4,"issues":[{"key":"EXAMPLE-3"}],
                "returned":1,"pages":1,"complete":false,"next_start":3,"error":"fixture failed"
            })
        );
    }

    #[test]
    fn clamps_limit_and_truncates_over_return() {
        let mut pager = SearchPager::new(0, 0, false);
        assert_eq!(pager.next_page().unwrap().max_results, 1);
        assert!(pager.accept_page(page(Some(2), 2)));
        let result = pager.finish(None);
        assert_eq!(result.max_results, 1);
        assert_eq!(result.issues.len(), 1);
        assert!(!result.complete);
        assert_eq!(result.next_start, Some(1));
        let pager = SearchPager::new(0, u32::MAX, false);
        assert_eq!(pager.finish(None).max_results, SEARCH_ALL_CAP);
    }
}
