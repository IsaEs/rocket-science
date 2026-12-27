"""Summarize sampled native performance; never make a timing regression a gate."""
import argparse
import json
import math
from pathlib import Path
from statistics import median


def percentile(values, fraction):
    return sorted(values)[max(0, math.ceil(len(values) * fraction) - 1)]


def phase_samples(samples, start, end, logical):
    rows = [s for s in samples if start <= s["epoch_ms"] < end]
    if len(rows) < 2:
        return {"available": False, "sample_count": len(rows)}
    cpu, elapsed = 0.0, 0.0
    exited = 0
    ws, private, counts = [], [], []
    for s in rows:
        members = s["processes"]
        ws.append(sum(p["working_set_bytes"] for p in members) / 1048576)
        private.append(sum(p["private_bytes"] for p in members) / 1048576)
        counts.append(len(members))
    for before, after in zip(rows, rows[1:]):
        duration = (after["epoch_ms"] - before["epoch_ms"]) / 1000
        if duration <= 0:
            raise ValueError("non-monotonic sample clock")
        elapsed += duration
        old = {p["identity"]: p["cpu_seconds"] for p in before["processes"]}
        new = {p["identity"]: p["cpu_seconds"] for p in after["processes"]}
        exited += len(old.keys() - new.keys())
        # Only measured deltas from matching process creation identities.
        # Short-lived children and CPU before the first/after the last sample
        # aren't measurable; this intentionally reports a lower bound.
        for identity in old.keys() & new.keys():
            delta = new[identity] - old[identity]
            if delta < 0:
                raise ValueError("process CPU counter went backwards")
            cpu += delta
    window = max(1, math.ceil(len(rows) * .2))

    def ram_stats(values):
        first, last = median(values[:window]), median(values[-window:])
        return {
            "first_window_median_mib": round(first, 2),
            "last_window_median_mib": round(last, 2),
            "peak_sampled_mib": round(max(values), 2),
            "growth_percent": round(100 * (last-first) / first, 2) if first else None,
        }

    return {
        "available": True,
        "sample_count": len(rows),
        "covered_seconds": round(elapsed, 2),
        "sampled_cpu_seconds_lower_bound": round(cpu, 3),
        "one_core_cpu_percent_lower_bound": round(100*cpu/elapsed, 3),
        "machine_cpu_percent_lower_bound": round(100*cpu/elapsed/logical, 3),
        "working_set_sum": ram_stats(ws),
        "private_bytes_sum": ram_stats(private),
        "peak_sampled_process_count": max(counts),
        "observed_process_exits": exited,
        "observer_p95_ms": percentile([s["observer_ms"] for s in rows], .95),
    }


def summarize(raw):
    assert raw["schema_version"] == 1
    samples = raw["samples"]
    assert samples and raw["logical_processors"] > 0
    stages = {s["name"]: s["epoch_ms"] for s in raw["ui"]["stages"]}
    assert all(b["epoch_ms"] > a["epoch_ms"] for a,b in zip(samples,samples[1:]))
    assert all(len({p["identity"] for p in s["processes"]}) == len(s["processes"]) for s in samples)
    names = sorted({p["name"].lower() for s in samples for p in s["processes"]})
    # A report without observed native WebView2 or actual fixture execution
    # would be a misleading substitute, rather than a performance result.
    assert "msedgewebview2.exe" in names, "No WebView2 descendant was observed"
    assert raw["ui"]["soak_actions"] >= 7
    idle_elapsed=(stages["interactive"]-stages["idle"])/1000
    soak_elapsed=(stages["settle_terminal"]-stages["soak"])/1000
    assert idle_elapsed+0.1>=raw["ui"]["idle_seconds"], "Idle fixture ended early"
    assert soak_elapsed+0.1>=raw["ui"]["soak_seconds"], "Soak fixture ended early"
    assert "claude.exe" in names, "No actual fixture terminal process observed"
    idle = phase_samples(samples,stages["idle"],stages["interactive"],raw["logical_processors"])
    soak = phase_samples(samples,stages["soak"],stages["settle_terminal"],raw["logical_processors"])
    if not idle["available"] or not soak["available"]:
        raise ValueError("insufficient idle/soak process samples")
    return {
        "sha256": raw["binary_sha256"],
        "windows_version": raw["windows_version"],
        "webview_user_agent":raw["ui"]["webview_user_agent"],
        "logical_processors": raw["logical_processors"],
        "issue_count": raw["ui"]["issue_count"],
        "native_window_first_observed_ms": raw["native_window_first_observed_ms"],
        "ui_metrics": raw["ui"]["metrics"],
        "idle": idle,
        "soak": soak,
        "soak_actions": raw["ui"]["soak_actions"],
        "idle_requested_seconds":raw["ui"]["idle_seconds"],
        "idle_actual_seconds":round(idle_elapsed,3),
        "soak_requested_seconds":raw["ui"]["soak_seconds"],
        "soak_actual_seconds":round(soak_elapsed,3),
        "soak_actions_per_second":round(raw["ui"]["soak_actions"]/soak_elapsed,3),
        "process_names_sampled": ["owned_ted.exe" if n.startswith("ted-smoke-") else n for n in names],
    }


def compare(runs):
    """Two order-reversed runs per label/count, no claim of statistical significance."""
    result = {}
    for count in (500, 2000):
        matching = [r for r in runs if r["issue_count"] == count]
        if not matching:
            continue
        if [r["label"] for r in matching] != ["A","B","B","A"]:
            raise ValueError("Expected ABBA execution order at each issue count")
        by_label = {label:[r for r in matching if r["label"]==label] for label in ("A","B")}
        for group in by_label.values():
            if len({r["sha256"] for r in group}) != 1:
                raise ValueError("Executable changed within comparison label")
        def numbers(group, name):
            return [r["ui_metrics"][name]["p95_ms"] for r in group]
        metrics = {}
        for name in sorted(set.intersection(*(set(r["ui_metrics"]) for r in matching))):
            a,b = (numbers(by_label[label], name) for label in ("A","B"))
            ma,mb = median(a),median(b)
            metrics[name] = {
                "A_run_p95_ms": a, "B_run_p95_ms":b,
                "A_spread_ms": round(max(a)-min(a),2),
                "B_spread_ms": round(max(b)-min(b),2),
                "B_minus_A_median_ms":round(mb-ma,2),
                "B_minus_A_percent":round((mb-ma)/ma*100,2) if ma else None,
            }
        native = {}
        if all("idle" in r and "soak" in r for r in matching):
            paths = [
                ("native_window_first_observed_ms", ("native_window_first_observed_ms",)),
                ("soak_actions_per_second", ("soak_actions_per_second",)),
            ]
            for phase in ("idle", "soak"):
                paths.extend([
                    (phase+"_one_core_cpu_percent_lower_bound", (phase,"one_core_cpu_percent_lower_bound")),
                    (phase+"_peak_working_set_mib", (phase,"working_set_sum","peak_sampled_mib")),
                    (phase+"_peak_private_bytes_mib", (phase,"private_bytes_sum","peak_sampled_mib")),
                    (phase+"_private_bytes_growth_percent", (phase,"private_bytes_sum","growth_percent")),
                ])
            for metric, keys in paths:
                def read(run):
                    for key in keys:
                        run=run[key]
                    return run
                a,b = ([read(r) for r in by_label[label]] for label in ("A","B"))
                if any(v is None for v in a+b):
                    continue
                ma,mb=median(a),median(b)
                native[metric]={
                    "A_runs":a,"B_runs":b,
                    "A_spread":round(max(a)-min(a),3),"B_spread":round(max(b)-min(b),3),
                    "B_minus_A_median":round(mb-ma,3),
                    "B_minus_A_percent":round((mb-ma)/ma*100,3) if ma>0 else None,
                }
        result[str(count)] = {
            "native_metrics":native,
            "reference_sha256":by_label["A"][0]["sha256"],
            "candidate_sha256":by_label["B"][0]["sha256"],
            "identical_binary_repeatability":by_label["A"][0]["sha256"]==by_label["B"][0]["sha256"],
            "ui_metrics":metrics,
        }
    return result


def main():
    parser=argparse.ArgumentParser()
    parser.add_argument("--results",type=Path,required=True)
    parser.add_argument("--out",type=Path,required=True)
    args=parser.parse_args()
    runs=[]
    for path in sorted(args.results.glob("native-[0-9][0-9]-[AB].json")):
        run=summarize(json.loads(path.read_text(encoding="utf-8-sig")))
        run.update(label=path.stem[-1],file=path.name)
        runs.append(run)
    if len(runs)!=8 or {r["issue_count"] for r in runs}!={500,2000}:
        raise ValueError("Expected eight ABBA native measurements, both corpora")
    context=json.loads((args.results / "native-comparison-context.json").read_text(encoding="utf-8-sig"))
    for run in runs:
        expected=context["reference_sha256"] if run["label"]=="A" else context["candidate_sha256"]
        if expected!=run["sha256"]:
            raise ValueError("Native fixture binary identity does not match comparison context")
    extended=args.results / "native-extended.json"
    extended_summary=summarize(json.loads(extended.read_text(encoding="utf-8-sig"))) if extended.exists() else None
    if extended_summary and extended_summary["sha256"]!=context["candidate_sha256"]:
        raise ValueError("Extended native soak is not the candidate binary")
    report={
        "schema_version":1, "report_only":True, "context":context, "comparison":compare(runs),
        "runs":runs,
        "extended_soak":extended_summary,
        "limits":["Synthetic local fixtures, not production/VDI.", "Sampled process-tree CPU lower bound; missed transient children and exit CPU not counted.", "Working set sum double-counts shared pages; private bytes are process committed private memory, not physical resident RAM.", "Native startup is first observed usable DOM plus two animation frames, not OS present-to-display.", "Two runs per label/count estimate repeatability only; no threshold or significance claim."],
    }
    args.out.write_text(json.dumps(report,ensure_ascii=False,indent=2)+"\n",encoding="utf-8")

if __name__ == "__main__":
    main()
