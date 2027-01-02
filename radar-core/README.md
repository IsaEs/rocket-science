# radar-core (internal)

Private library crate in the Rocket Science Cargo workspace. Do not publish to a
registry. The crate exposes transport-independent Jira read descriptors, search pagination
and assembly of Radar's existing JSON response.

- `jira::SearchPager`: constructs page requests from explicit start, limit and
  `all`; consumes already fetched JSON pages and returns a typed `SearchResult`.
  `read_with` drives the same state with an injected asynchronous typed-page
  adapter; `accept_reply` also supports synchronous fixtures. The typed
  `SearchReadFailure` distinguishes a first-page transport error from a late
  error with retained partial evidence. Radar's existing client delegates
  pagination to this API and preserves its existing wire projection. Its
  internal Jira read adapter borrows the already configured RadarHttp, base
  and resolved token; only typed issue and search reads are available there.
  A fixture-only fresh GET JSON seam bounds decoded input before parsing and
  retains the existing generation-guarded cache write on complete bodies.
  Existing CLI/MCP JSON paths remain unchanged. The stricter raw input cap
  can reject large whitespace/unknown fields even with a small final wire
  result. The separate bounded search driver now charges the remaining
  decoded-input budget across pages before admitting each page; a depleted
  input budget prevents the next request. Successful results must also fit
  the existing pretty-JSON + newline wire limit, measured by a counting
  writer without a serialized output allocation. Typed partial failures
  remain errors (internal evidence only); the bounded path is still fixture
  only and direct activation remains separate.
  Late transport errors retain both typed source and partial evidence until
  JiraClient applies the legacy wire projection. This adapter is not public
  and does not load settings or configure another transport.
- `jira::IssueReadRequest` / `jira::SearchReadRequest`: preserve existing issue
  fields (including extra field-ID validation) and ordered search query values;
  keys remain opaque path-segment values and JQL remains server-validated.
  They cannot choose an arbitrary URL, method or credential. Radar continues to
  encode issue keys as one segment and query values with its existing client.
- Radar CLI/MCP/daemon continue to use the existing `JiraClient` and HTTP
  implementation, including authentication, TLS, caching, error semantics and
  diagnostics. HTTP diagnostics are now injected per client (the executable
  selects its existing process-stderr sink). Clones and background refreshes
  keep the same sink. Refresh-key deduplication, pending count, and notification
  also share one private per-client owner; this is bookkeeping only, not task
  cancellation or a new refresh lifecycle. Dedup claims release on failed
  generation reads, normal task completion or task drop; this does not add a
  cancellation route or join detached tasks. Idle observation wakes all
  registered waiters when the pending count reaches zero, without closing
  admission to future refreshes. The core still has no output or I/O dependency. Existing
  formatted diagnostic details are not newly redacted. A first-page transport
  error remains an error; later errors
  accompany partial results. The core does not read environment variables,
  files, credentials, or the network.
- Radar now also has a private, non-default same-package configured Jira read
  library facade (see `radar/docs/CONFIGURED-READ-PILOT.md`). It reuses the
  existing resolver and transport, accepts a pinned config/active profile,
  and bounds fresh typed reads with sanitized errors. TED does not link it
  yet. This is not a direct TED client; no direct transport switch and no change
  to PR, deployment, worklog or other write operations. Future extraction must
  give each caller explicit transport/profile/cache context, preserve wire
  compatibility, and prove Windows parity before changing the default.
- Dependency-aware CI must include this crate in Radar, TED and paired checks
  when it changes (including shared workspace manifests/lockfile), and run
  `cargo test -p radar-core --locked`. No performance claim is made for this
  mechanical extraction; the direct-call pilot and baseline comparison are
  separate work.
