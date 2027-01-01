//! Transport-independent Jira search pagination and result assembly.

use serde::Serialize;
use serde_json::Value;

/// Jira page size limit (servers commonly impose a maximum of 100).
pub const SEARCH_PAGE_SIZE: u32 = 100;
/// Maximum total number of results requested by `--all` or a single search.
pub const SEARCH_ALL_CAP: u32 = 5000;

/// Next page to fetch. The transport owns how these parameters are sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchPageRequest {
    pub start_at: u64,
    pub max_results: u32,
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
