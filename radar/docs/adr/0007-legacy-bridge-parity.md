# ADR-0007: Legacy bridge capability parity

- Status: Accepted
- Date: 2026-12-08

## Context

Radar already supports core read/write operations for Jira and Confluence and
read operations for Bitbucket and Graylog. The legacy bridge command reference
identifies additional operations users currently access through a separate
Node.js bridge. The goal is to expose the useful Jira, Confluence, Bitbucket and
Graylog functions consistently through Radar CLI and MCP.

The comparison is based on supplied command documentation, not live API
verification. The legacy bridge's project-specific release-notes helper and the mentioned commit /
branch listing lack source/REST contracts in the supplied material.

## Decision

- Extend the existing Rust service clients; do not add a Node runtime or copy
  separate HTTP implementations into CLI/MCP layers.
- Expose equivalent operations through both CLI and MCP, with explicit schemas
  and validation for required inputs.
- Preserve Jira Data Center username semantics and Bitbucket Server/Data Center
  REST payloads; do not assume Cloud-only account IDs or endpoints.
- Use query/body builders, bounded limits, existing shared HTTP pooling and
  cache invalidation. Live Graylog searches remain pass-through.
- Provide dry-run previews for newly added Bitbucket PR review mutations.
- Do not invent the release-notes helper or unspecified commit/branch APIs;
  document them as follow-up until their contracts are supplied.
- Publish these additions in a later release, not by replacing v0.2.0 assets.

## Consequences

- Radar provides a single authenticated CLI/MCP surface for the documented
  service operations and retains its existing profile/instance isolation.
- The new API calls require local mock coverage and cross-platform CI before
  release; live legacy service behavior and user permissions remain deployment
  concerns.
- Bitbucket's participant status API requires a user slug. The implementation
  must resolve it from the authenticated user response or require an explicit
  slug, never silently act as a different user.
- The comparison doc records intentional exclusions and avoids claiming full
  parity where the supplied reference is incomplete.

## References

- [legacy bridge capability parity analysis](../LEGACY_BRIDGE_PARITY.md)
- [Cache and freshness ADR](0004-local-cache-and-freshness.md)
- [IPC and isolation specification](../IPC_AND_ISOLATION_SPEC.md)
