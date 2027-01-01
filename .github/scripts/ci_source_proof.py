"""Emit the actual checked-out tree after all full PR jobs succeeded."""
import json
import os
import subprocess
from pathlib import Path


def main():
    head = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
    if head != os.environ['GITHUB_SHA'] or os.environ['GITHUB_EVENT_NAME'] != 'pull_request':
        raise SystemExit('PR checkout identity mismatch')
    payload = {
        'version': 1,
        'component': os.environ['CI_COMPONENT'],
        'repository': os.environ['GITHUB_REPOSITORY'],
        'head': os.environ['CI_PR_HEAD'],
        'checkout': head,
        'tree': subprocess.check_output(['git', 'rev-parse', 'HEAD^{tree}'], text=True).strip(),
        'run': int(os.environ['GITHUB_RUN_ID']),
        'attempt': int(os.environ['GITHUB_RUN_ATTEMPT']),
    }
    Path('proof.json').write_text(json.dumps(payload, sort_keys=True), encoding='utf-8')

if __name__ == '__main__':
    main()
