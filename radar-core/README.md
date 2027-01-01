# radar-core (internal)

Private library crate in the Rocket Science Cargo workspace. Do not publish to a
registry. The initial slice exposes one transport-independent domain operation:
Jira search pagination and assembly of Radar's existing JSON response.

- `jira::SearchPager`: constructs page requests from explicit start, limit and
  `all`; consumes already fetched JSON pages and returns a typed `SearchResult`.
- Radar CLI/MCP/daemon continue to use the existing `JiraClient` and HTTP
  implementation, including authentication, TLS, caching, error semantics and
  diagnostics. A first-page transport error remains an error; later errors
  accompany partial results. The core does not read environment variables,
  files, credentials, or the network.
- This is not yet a direct TED client; no direct transport switch and no change
  to PR, deployment, worklog or other write operations. Future extraction must
  give each caller explicit transport/profile/cache context, preserve wire
  compatibility, and prove Windows parity before changing the default.
- Dependency-aware CI must include this crate in Radar, TED and paired checks
  when it changes (including shared workspace manifests/lockfile), and run
  `cargo test -p radar-core --locked`. No performance claim is made for this
  mechanical extraction; the direct-call pilot and baseline comparison are
  separate work.
