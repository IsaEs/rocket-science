# Workflow quality audit (developer-only)

This is a report-only quality pilot, not a runtime dependency, user EXE, or a replacement for the existing TED/Radar/Pist tests and release checks.

## Reproduce

Use an isolated Python 3.12 environment on supported Linux x64 or Apple silicon. The package version and wheel SHA256s are locked to the [PyPI 1.33.1 release metadata](https://pypi.org/pypi/zizmor/1.33.1/json). No token, repository upload, or online vulnerability lookup is needed. The workflow uses pinned official action commits and read-only repository permission.

```sh
python -m venv /path/to/isolated/audit-venv
. /path/to/isolated/audit-venv/bin/activate
python -m pip install --require-hashes --only-binary=:all: -r .github/scripts/zizmor-requirements.txt
python -m unittest discover -s .github/scripts -p test_quality_report.py -v
mkdir -p /path/to/report
zizmor --offline --strict-collection --format sarif .github/workflows > /path/to/report/zizmor.sarif
python .github/scripts/quality_report.py /path/to/report/zizmor.sarif /path/to/report/summary.json
```

CI stores SARIF and summary as a private repository artifact, with no write/security-events permission. Findings are advisory; malformed or missing analysis is not a successful report. The stdout summary contains counts/rule IDs, never workflow snippets. See [zizmor usage](https://docs.zizmor.sh/usage/) and [integrations](https://docs.zizmor.sh/integrations/).

## Initial same-tool comparison on bb0e35d

Mac ARM64, offline zizmor 1.33.1. Source unchanged apart from this PR's workflow-only hardening and audit:

| Rule | Before | After |
|---|---:|---:|
| unpinned-uses (error) | 26 | 0 |
| artipacked (warning) | 4 | 0 |
| obfuscation (note) | 3 | 3 |
| self-repository (note) | 3 | 3 |

Total 36 → 6; this is a scoped offline scanner result, not a claim of no vulnerabilities. Existing release asset verification, formats, tests, and native smoke remain unchanged. Each mutable third-party action ref was resolved to its official repository commit; the Rust toolchain action explicitly receives `toolchain: stable` so pinning the action implementation does not change the requested channel. Checkout credentials are no longer persisted. Existing release creation continues to use the job-scoped token only for the authorized draft creation step.

**Pin maintenance:** these SHAs resolve the reviewed upstream refs at the date of this pilot and are not self-updating. Periodically inspect official release/security notes, resolve the intended upstream tag to its full commit SHA, verify the action input contract, rerun offline audit and representative Windows/native smoke on the updated exact head. Do not silently follow mutable refs or enable automated dependency PRs without a separate decision.

The tests run real scanner against temporary synthetic workflow mutations: a mutable action ref and missing credential opt-out produce findings; their protected variants are clear for those rules. Malformed results are rejected and summary output does not echo findings' raw text. No synthetic unsafe workflow is added to the actual CI directory.

## Further quality decision
- Existing native smoke/typed HTTP/CLI/MCP fixture and hash checks remain authoritative. Keep the separate same-run performance pilot report-only until repeatability is demonstrated.
- [cargo-mutants](https://mutants.rs/getting-started.html), [nextest](https://nexte.st/), mock service frameworks and dependency/license auditing remain **developer-only pilots**. Do not replace the standard test runner until same-run coverage/count and flake comparisons demonstrate equivalence. For targeted mutation work, baseline first, use isolated copies, bounded timeout, explicit caught/missed/unviable counts; unknown/timeout is not a caught mutant. Do not auto-fix workflow findings or turn scanner scores into a production gate.
- Windows CI and real company integration acceptance are separate evidence. This workflow neither accesses company endpoints nor executes a real deploy.
