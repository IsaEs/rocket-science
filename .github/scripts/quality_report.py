"""Validate the offline zizmor SARIF and summarize without any source/secret snippets."""
import argparse
from collections import Counter
import json
from pathlib import Path


def summarize(report):
    if report.get("version") != "2.1.0" or not isinstance(report.get("runs"), list) or not report["runs"]:
        raise ValueError("Missing SARIF 2.1.0 audit run")
    counts = Counter()
    for run in report["runs"]:
        tool = run.get("tool", {}).get("driver", {})
        if tool.get("name") != "zizmor":
            raise ValueError("Unexpected audit producer")
        if not isinstance(run.get("results"), list):
            raise ValueError("Missing audit results")
        for result in run["results"]:
            rule, level = result.get("ruleId"), result.get("level")
            if not isinstance(rule, str) or not rule.startswith("zizmor/") or level not in {"error", "warning", "note", "none"}:
                raise ValueError("Unexpected audit result shape")
            counts[(level, rule)] += 1
    return {"tool": "zizmor", "report_only": True, "total": sum(counts.values()),
            "findings": [{"level": level, "rule": rule, "count": count}
                         for (level, rule), count in sorted(counts.items())]}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("sarif", type=Path)
    parser.add_argument("summary", type=Path)
    args = parser.parse_args()
    # Missing/malformed/failed analysis is not a clean report.
    report = summarize(json.loads(args.sarif.read_text(encoding="utf-8")))
    args.summary.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(f"Offline workflow audit: {report['total']} findings (report-only)")
    for finding in report["findings"]:
        print(f"{finding['level']}: {finding['rule']} = {finding['count']}")


if __name__ == "__main__":
    main()
