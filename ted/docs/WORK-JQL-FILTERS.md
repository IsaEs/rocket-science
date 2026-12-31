# Named Jira work views

In TED **Ayarlar → İşler filtreleri**, add a name, stable ID, child JQL, an optional parent predicate, and enable the view. Add to the draft, then use **Kaydet ve yeniden başlat**. The view appears alongside **Tümü**; it is read only and queried on selection/refresh, not in the background. The default query and cache remain independent.

Example (issue type and status strings are illustrative; match your Jira installation):

```toml
[[jira.filters]]
id = "my-dev-in-test"
label = "Testteki işlerim"
enabled = true
jql = 'assignee = currentUser() AND issuetype = "Development Task"'
parent_jql = 'issuetype = Story AND status = "Test" AND (assignee != currentUser() OR assignee IS EMPTY)'
```

This uses standard JQL, not a ScriptRunner extension. TED searches for the child issues and then for their exact Jira parent keys constrained by the parent predicate. Only genuine Jira subtasks are joined; the result displays matching parent Stories and matching children. The parent predicate must not contain `ORDER BY`. Use a narrower child JQL if the complete result cannot fit the configured list limit (maximum 100); partial/error results are surfaced as errors, not interpreted as empty results. Jira permissions remain authoritative.

CLI: `ted issues --list-filters` and `ted issues --filter my-dev-in-test`. MCP: `ted_workspace_issues` with `{"list_filters":true}` or `{"filter":"my-dev-in-test"}`. HTTP: authenticated `/api/issues?list_filters=1` or `/api/issues?filter=my-dev-in-test`. Discovery exposes enabled names and IDs, not queries. A named view does not mutate Jira or save an issue list to disk.
