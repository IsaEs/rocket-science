"""Conservative reuse of recent full main-push or exact ready-PR CI for a tagged rebuild.
Unknown provenance, a shared/root change, or a non-green newest matching run => full test.
The release still creates fresh tagged EXEs and runs tag-specific and native smoke checks.
"""
import datetime as dt
import hashlib
import io
import json
import os
import re
import subprocess
import time
import zipfile

COMPONENTS = ('radar', 'ted', 'pist')
WORKFLOWS = (*COMPONENTS, 'paired')
SHA = re.compile(r'[0-9a-f]{40}\Z')
API_DEADLINE = None


def remaining():
    left = 8 if API_DEADLINE is None else min(8, API_DEADLINE - time.monotonic())
    if left <= 0:
        raise TimeoutError('CI proof lookup budget exhausted')
    return left
TED_RUST_STEPS = {'Rust formatting', 'Rust lint', 'Full Rust tests', 'Direct Radar feature lint', 'Direct Radar worker tests', 'Direct Radar CLI tests', 'Persistent read fixture library tests', 'Persistent read fixture process tests'}

FULL_STEPS = {
    'radar': {'Run cargo fmt -p radar -- --check', 'Run cargo clippy -p radar --all-targets --locked -- -D warnings', 'Run cargo test -p radar --locked', 'Radar configured read lint', 'Radar configured read library tests', 'Radar core formatting', 'Radar core lint', 'Radar core tests', 'Release binary', 'Stage binary'},
    'paired': {'Run cargo build -p radar --locked', 'Run cargo build -p ted --locked', 'TED tests against the real radar', 'Worklog smoke'},
    'ted': {'UI build is up to date', 'Workflow, responsive panes and timeline UI regressions', 'Release binary', 'Windows desktop lifecycle smoke (isolated profile)', 'Stage binary'},
    'pist': {'Run cargo fmt -p pist -- --check', 'Run cargo clippy -p pist --all-targets --locked -- -D warnings', 'Run cargo test -p pist --locked', 'Run npm test --prefix tests/ui', 'Release binary', 'Stage binary'},
}


def same_inputs(component, paths):
    # Only positively identified other product directories can be ignored. All
    # shared/build/config/workflow/unknown paths invalidate reuse. In particular,
    # radar-core/ is shared: do not assume any component (including Pist) is
    # unaffected by future additions to this crate. Git reports
    # deletes and both rename endpoints via --no-renames.
    # TED's feature-gated private Radar library is part of its full proof.
    others = ('pist/',) if component in ('paired', 'ted') else tuple(p + '/' for p in COMPONENTS if p != component)
    return all(isinstance(p, str) and p.startswith(others) for p in paths)


def git_paths(old, new):
    if not SHA.fullmatch(old) or not SHA.fullmatch(new):
        raise ValueError('invalid SHA')
    subprocess.run(['git', 'merge-base', '--is-ancestor', old, new], check=True, timeout=5)
    raw = subprocess.check_output(['git', 'diff', '--no-renames', '--name-only', '-z', old, new, '--'], timeout=5)
    return raw.decode('utf-8', errors='strict').rstrip('\0').split('\0') if raw else []


def full_job(jobs, component):
    def passed(name, steps):
        matches = [j for j in jobs if j.get('name') == name]
        if len(matches) != 1 or matches[0].get('conclusion') != 'success' or matches[0].get('status') != 'completed':
            return False
        good = {s.get('name') for s in matches[0].get('steps', []) if s.get('conclusion') == 'success'}
        return steps <= good
    name = 'radar + ted (windows-x86_64)' if component == 'paired' else f'{component} (windows-x86_64)'
    if not passed(name, FULL_STEPS[component]):
        return False
    return component != 'ted' or (passed('ted Rust full tests (windows-x86_64)', TED_RUST_STEPS) and passed('ted voice model (windows-x86_64)', {'Install the model, recognise synthetic Turkish speech, remove it'}))


def select_main(component, repo, current, runs, jobs_for, paths_for, now):
    # API lists most recent runs first. A newer run on the same inputs that is
    # failing or still running invalidates an older green report for those inputs.
    for run in runs:
        if run.get('event') != 'push' or run.get('head_branch') != 'main' or (run.get('head_repository') or {}).get('full_name') != repo:
            continue
        old = run.get('head_sha', '')
        if not SHA.fullmatch(old):
            continue
        created = dt.datetime.fromisoformat(run['created_at'].replace('Z', '+00:00'))
        age = now - created
        if age < dt.timedelta() or age > dt.timedelta(hours=24):
            continue
        # A missing local commit or malformed diff is unknown, not unchanged.
        if not same_inputs(component, paths_for(old, current)):
            continue
        if run.get('status') != 'completed':
            return None, False  # exact green ready-PR proof remains eligible
        if run.get('conclusion') != 'success':
            return None, True  # a newer matching main failure vetoes reuse
        if full_job(jobs_for(run['id']), component):
            return str(run['id']), False
        return None, False
    return None, False


def select(component, repo, current, runs, jobs_for, paths_for, now):
    return select_main(component, repo, current, runs, jobs_for, paths_for, now)[0]


def api(path):
    return json.loads(subprocess.check_output(['gh', 'api', path], timeout=remaining(), stderr=subprocess.DEVNULL))


def valid_proof(proof, run, component, repo, tree):
    return (isinstance(proof, dict) and proof.get('version') == 1 and
            proof.get('component') == component and proof.get('repository') == repo and
            isinstance(run.get('id'), int) and run['id'] > 0 and
            isinstance(run.get('run_attempt'), int) and run['run_attempt'] > 0 and
            proof.get('run') == run.get('id') and proof.get('attempt') == run.get('run_attempt') and
            proof.get('head') == run.get('head_sha') and SHA.fullmatch(str(proof.get('checkout', ''))) is not None and
            proof.get('tree') == tree and SHA.fullmatch(str(tree)) is not None)


def proof_artifact(repo, run, component):
    artifacts = api(f"repos/{repo}/actions/runs/{int(run['id'])}/artifacts?per_page=100")['artifacts']
    found = [a for a in artifacts if a.get('name') == f'ci-source-proof-{component}' and not a.get('expired')]
    if len(found) != 1:
        return None
    asset = found[0]
    if not isinstance(asset.get('size_in_bytes'), int) or not 0 < asset['size_in_bytes'] <= 65536:
        return None
    raw = subprocess.check_output(['gh','api', f"repos/{repo}/actions/artifacts/{int(asset['id'])}/zip"],timeout=remaining(), stderr=subprocess.DEVNULL)
    if len(raw) > 65536 or asset.get('digest') != 'sha256:' + hashlib.sha256(raw).hexdigest():
        return None
    with zipfile.ZipFile(io.BytesIO(raw)) as z:
        if z.namelist() != ['proof.json'] or z.getinfo('proof.json').file_size > 4096:
            return None
        return json.loads(z.read('proof.json'))


def select_pr(component, repo, current, tree, runs, jobs_for, proof_for, paths_for, now):
    for run in runs:
        if (run.get('event') != 'pull_request' or (run.get('head_repository') or {}).get('full_name') != repo or
            run.get('status') != 'completed' or run.get('conclusion') != 'success' or not SHA.fullmatch(str(run.get('head_sha','')))):
            continue
        age = now - dt.datetime.fromisoformat(run['created_at'].replace('Z', '+00:00'))
        if age < dt.timedelta() or age > dt.timedelta(hours=24):
            continue
        # The head must be included in the release commit ancestry. The PR
        # checkout itself is the merge-ref tree; only that exact tree is proof.
        try:
            paths_for(run['head_sha'], current)
        except (OSError, ValueError, subprocess.SubprocessError):
            continue
        jobs = jobs_for(run['id'])
        if not full_job(jobs, component) or not any(j.get('name') == f'Full PR source proof ({component})' and j.get('conclusion') == 'success' and j.get('status') == 'completed' and 'Record actual tested merge tree' in {step.get('name') for step in j.get('steps',[]) if step.get('conclusion')=='success'} for j in jobs):
            continue
        if valid_proof(proof_for(run, component), run, component, repo, tree):
            return str(run['id'])
    return None


def main():
    global API_DEADLINE
    API_DEADLINE = time.monotonic() + 60
    repo, current = os.environ['GITHUB_REPOSITORY'], os.environ['GITHUB_SHA']
    now = dt.datetime.now(dt.timezone.utc)
    if subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip() != current:
        raise SystemExit('checkout identity mismatch')
    tree = subprocess.check_output(['git', 'rev-parse', 'HEAD^{tree}'], text=True).strip()
    for component in WORKFLOWS:
        run_id = None
        try:
            runs = api(f'repos/{repo}/actions/workflows/{component}.yml/runs?branch=main&event=push&per_page=12')['workflow_runs']
            jobs_for = lambda n: api(f'repos/{repo}/actions/runs/{int(n)}/jobs?per_page=100&filter=latest')['jobs']
            run_id, veto = select_main(component, repo, current, runs, jobs_for, git_paths, now)
            if not run_id and not veto:
                pr_runs = api(f'repos/{repo}/actions/workflows/{component}.yml/runs?event=pull_request&per_page=12')['workflow_runs']
                run_id = select_pr(component, repo, current, tree, pr_runs, jobs_for, lambda r,c: proof_artifact(repo,r,c), git_paths, now)
        except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError, zipfile.BadZipFile):
            # Full suite is always the fallback; no raw API/errors written to log.
            pass
        with open(os.environ['GITHUB_OUTPUT'], 'a', encoding='utf-8') as out:
            out.write(f'reuse_{component}={str(run_id is not None).lower()}\n')
        print(f'{component}: verified full CI run {run_id}' if run_id else f'{component}: full tests required (no matching green proof)')


if __name__ == '__main__':
    main()
