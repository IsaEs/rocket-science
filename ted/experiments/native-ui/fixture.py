#!/usr/bin/env python3
"""Produce deterministic, credential-free rows for native renderer pilots."""
import argparse
import hashlib
import json
from pathlib import Path


def build_fixture():
    issues = [
        dict(key=f"DEMO-{i}", summary=f"Synthetic issue {i}", status="Open")
        for i in range(1, 2001)
    ]
    output = [
        dict(id=i, channel="jira" if i % 2 else "ted", text=f"Synthetic task {i}")
        for i in range(500)
    ]
    # A fixed-size text-only diff for native review scroll, not a parser test.
    diff = [
        f"{'-' if i % 2 else '+'} String item{i} = \"synthetic\";" for i in range(1000)
    ]
    # UTF-8, ANSI and CR/LF exercises for simulated PTY rendering, not a real shell.
    pty = (
        "\x1b[32mDEMO terminal\x1b[0m\r\n"
        "İstanbul, ğüşçöı, €; 123\r\n" + "".join(f"line {i:04d}\r\n" for i in range(1000))
    )
    return {
        "schema": 1,
        "issues": issues,
        "output": output,
        "diff": diff,
        "pty_utf8": pty,
        "expected": {
            "issues_500": 500,
            "issues_500_prefix_1": 111,
            "issues_2000": 2000,
            "issues_2000_prefix_1": 1111,
            "output_500": 500,
            "output_500_jira": 250,
            "diff_1000": 1000,
            "pty_utf8_sha256": hashlib.sha256(pty.encode()).hexdigest(),
        },
    }


def encode_fixture(fixture):
    return json.dumps(fixture, ensure_ascii=False, sort_keys=True,
                      separators=(",", ":")).encode("utf-8")


def encode_rows(fixture):
    rows = [
        f"issue\t{x['key']}\t{x['summary']}\t{x['status']}\n"
        for x in fixture["issues"]
    ]
    rows += [f"output\t{x['channel']}\t{x['id']}\t{x['text']}\n" for x in fixture["output"]]
    rows += [f"diff\t{i}\t{x}\n" for i, x in enumerate(fixture["diff"])]
    return "".join(rows).encode("utf-8")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--out", required=True, help="new fixture directory (never overwrites)")
    args = p.parse_args()
    out = Path(args.out)
    fixture = build_fixture()
    # Create a new, dedicated directory. Never overwrite a previous evidence set.
    out.mkdir(parents=True, exist_ok=False)
    data, rows = encode_fixture(fixture), encode_rows(fixture)
    (out / "fixture.json").write_bytes(data)
    (out / "rocket-science-fixture.tsv").write_bytes(rows)
    (out / "pty-output.txt").write_bytes(fixture["pty_utf8"].encode())
    print(json.dumps({
        "fixture_sha256": hashlib.sha256(data).hexdigest(),
        "rows_sha256": hashlib.sha256(rows).hexdigest(),
        "expected": fixture["expected"],
    }, indent=2))


if __name__ == "__main__":
    main()
