#!/usr/bin/env python3
"""Report-only Git scale harness for Pist (synthetic data, no network, no real repos).

Observes the exact Git invocations Pist issues for ref listing
(`git --no-replace-objects -C <repo> for-each-ref --format=%(refname) ...`) and
`worktree list`, on disposable synthetic repositories created under --temp-root.
Optionally drives `pist worktree` end to end (--pist PATH).

Scenarios (each prints JSON; --out writes it, --md writes a Markdown summary):
  ladder       ref-count ladder: one for-each-ref per scale; exit code, stderr class,
               wall time, peak private memory (tree), CPU
  serial_par   N repos: serial vs unbounded-parallel vs capped-parallel (Pist limit 4)
  cancel       start a heavy listing, kill the whole tree after a delay, check no orphans
  procs        peak number of concurrent git processes per mode
  coldwarm     process-cold (first run after creation) vs warm repeats, P50/P95
  pist_wt      `pist worktree` end to end against a synthetic profile (needs --pist)

"Cold" here means a fresh Git process on a freshly created repo. It is NOT an OS
file-cache-cold measurement; the harness cannot drop the Windows cache.
Observation only: nothing here asserts a root cause.
"""
import argparse, json, os, platform, shutil, statistics, subprocess, sys, tempfile
import threading, time
from concurrent.futures import ThreadPoolExecutor

import psutil

GIT = ["git", "--no-replace-objects"]
REFS = ["refs/tags", "refs/heads", "refs/remotes/origin"]
OOM_MARK = "Out of memory"


def git(repo, *args, check=True, env=None):
    r = subprocess.run(GIT[:1] + ["-C", str(repo)] + list(args), capture_output=True, text=True, env=env)
    if check and r.returncode:
        raise RuntimeError(f"git {args[:2]} failed: {r.stderr[:300]}")
    return r


def make_repo(path, refs, name_len=20, worktrees=0):
    """Synthetic repo: one commit, `refs` refs split over tags/heads/remotes (packed via update-ref --stdin)."""
    path.mkdir(parents=True)
    git(path, "init", "-q", "-b", "main")
    git(path, "config", "user.email", "bench@example.invalid")
    git(path, "config", "user.name", "bench")
    (path / "f.txt").write_text("x")
    git(path, "add", "f.txt")
    git(path, "commit", "-q", "-m", "c")
    sha = git(path, "rev-parse", "HEAD").stdout.strip()
    pad = "p" * max(0, name_len - 8)
    lines = []
    for i in range(refs):
        ns = ("refs/tags", "refs/heads", "refs/remotes/origin")[i % 3]
        lines.append(f"create {ns}/{pad}{i:08d} {sha}\n")
    if lines:
        r = subprocess.run(["git", "-C", str(path), "update-ref", "--stdin"],
                           input="".join(lines).encode(), capture_output=True)  # bytes: no CRLF
        if r.returncode:
            raise RuntimeError("update-ref failed: " + r.stderr.decode("utf-8", "replace")[:300])
        git(path, "pack-refs", "--all")
    for w in range(worktrees):
        git(path, "worktree", "add", "-q", "-b", f"wt{w}", str(path.parent / f"{path.name}-wt{w}"))
    return sha


class Run:
    """One monitored command: wall, exit code, stderr, peak tree private bytes, CPU lower bound, peak proc count."""

    def __init__(self, cmd, cwd=None, env=None):
        self.cmd, self.cwd, self.env = cmd, cwd, env
        self.peak_mem = 0
        self.peak_procs = 0
        self.cpu = {}
        self.stop = threading.Event()

    def _mem(self, p):
        mi = p.memory_info()
        return getattr(mi, "private", None) or getattr(mi, "pagefile", None) or mi.rss

    def _sample(self, root):
        while not self.stop.is_set():
            try:
                procs = [root] + root.children(recursive=True)
            except psutil.Error:
                procs = []
            tot, n = 0, 0
            for p in procs:
                try:
                    tot += self._mem(p)
                    t = p.cpu_times()
                    self.cpu[p.pid] = t.user + t.system
                    if p.name().lower().startswith("git"):
                        n += 1
                except psutil.Error:
                    pass
            self.peak_mem = max(self.peak_mem, tot)
            self.peak_procs = max(self.peak_procs, n)
            time.sleep(0.01)

    def start(self):
        self.t0 = time.perf_counter()
        self.proc = subprocess.Popen(self.cmd, cwd=self.cwd, env=self.env, stdout=subprocess.PIPE,
                                     stderr=subprocess.PIPE)
        self.root = psutil.Process(self.proc.pid)
        self.th = threading.Thread(target=self._sample, args=(self.root,), daemon=True)
        self.th.start()
        # drain pipes so large output cannot block the child
        self.out_t = threading.Thread(target=lambda: setattr(self, "out", self.proc.stdout.read()), daemon=True)
        self.err_t = threading.Thread(target=lambda: setattr(self, "err", self.proc.stderr.read()), daemon=True)
        self.out_t.start(); self.err_t.start()
        return self

    def finish(self, timeout=600):
        try:
            self.proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            kill_tree(self.proc.pid)
        self.out_t.join(); self.err_t.join()
        self.wall = time.perf_counter() - self.t0
        self.stop.set(); self.th.join()
        return self

    def result(self):
        err = self.err.decode("utf-8", "replace")
        return {
            "exit": self.proc.returncode,
            "wall_s": round(self.wall, 4),
            "peak_private_mb": round(self.peak_mem / 2**20, 1),
            "cpu_s_lower_bound": round(sum(self.cpu.values()), 3),
            "peak_git_procs": self.peak_procs,
            "stdout_bytes": len(self.out),
            "oom": OOM_MARK in err,
            "stderr_head": err[:200],
        }


def kill_tree(pid):
    try:
        root = psutil.Process(pid)
        kids = root.children(recursive=True)
    except psutil.Error:
        return
    for p in kids + [root]:
        try:
            p.kill()
        except psutil.Error:
            pass


def list_cmd(repo):
    return GIT + ["-C", str(repo), "for-each-ref", "--format=%(refname)"] + REFS


def one(repo):
    return Run(list_cmd(repo)).start().finish().result()


def pct(vals, q):
    import math
    s = sorted(vals)
    return s[max(0, math.ceil(q * len(s)) - 1)] if s else None


def stats(vals):
    return {"n": len(vals), "p50": round(pct(vals, .5), 4), "p95": round(pct(vals, .95), 4),
            "max": round(max(vals), 4)}


def count_git():
    n = 0
    for p in psutil.process_iter(["name"]):
        if (p.info["name"] or "").lower().startswith("git"):
            n += 1
    return n


def scenario_ladder(root, scales, name_len):
    out = []
    for n in scales:
        repo = root / f"ladder-{n}"
        t = time.perf_counter()
        make_repo(repo, n, name_len)
        build = time.perf_counter() - t
        r = one(repo)
        r.update({"refs": n, "name_len": name_len, "build_s": round(build, 1)})
        out.append(r)
        print("ladder", n, r["exit"], r["wall_s"], r["peak_private_mb"], file=sys.stderr, flush=True)
        shutil.rmtree(repo, ignore_errors=True)
        for w in root.glob(f"ladder-{n}-wt*"):
            shutil.rmtree(w, ignore_errors=True)
    return out


def scenario_serial_par(root, repos, refs, reps, cap=4):
    paths = []
    for i in range(repos):
        p = root / f"sp-{i}"
        make_repo(p, refs)
        paths.append(p)
    modes = {"serial": 1, f"capped{cap}": cap, "unbounded": repos}
    out = {}
    for mode, workers in modes.items():
        walls, peaks, procs = [], [], []
        for _ in range(reps):
            sampler_peak = [0]
            stop = threading.Event()

            def watch():
                while not stop.is_set():
                    sampler_peak[0] = max(sampler_peak[0], count_git())
                    time.sleep(0.005)
            th = threading.Thread(target=watch, daemon=True); th.start()
            t = time.perf_counter()
            with ThreadPoolExecutor(workers) as ex:
                rs = list(ex.map(one, paths))
            walls.append(time.perf_counter() - t)
            stop.set(); th.join()
            peaks.append(sum(r["peak_private_mb"] for r in rs if r["wall_s"] >= 0))  # sum of per-child peaks: upper bound
            procs.append(sampler_peak[0])
        out[mode] = {"workers": workers, "wall_s": stats(walls), "peak_concurrent_git_procs_max": max(procs),
                     "sum_of_child_peaks_mb_max": round(max(peaks), 1),
                     "failures": sum(1 for r in rs if r["exit"] != 0)}
        print("serial_par", mode, out[mode], file=sys.stderr, flush=True)
    for p in paths:
        shutil.rmtree(p, ignore_errors=True)
    return out


def scenario_cancel(root, refs, delay):
    repo = root / f"cancel-{int(delay*1000)}"
    make_repo(repo, refs)
    res = {"refs": refs, "kill_after_s": delay}
    r = Run(list_cmd(repo)).start()
    time.sleep(delay)
    still = r.proc.poll() is None
    t = time.perf_counter()
    kill_tree(r.proc.pid)
    r.finish(30)
    gone = time.perf_counter() - t
    time.sleep(0.3)
    left = [p.pid for p in psutil.process_iter(["name", "cmdline"])
            if (p.info["name"] or "").lower().startswith("git") and str(repo) in " ".join(p.info["cmdline"] or [])]
    res.update({"was_running_at_kill": still, "reaped_in_s": round(gone, 3), "orphans": left,
                "exit": r.proc.returncode})
    # the repo must stay usable after the kill
    chk = git(repo, "for-each-ref", "--count=1", check=False)
    res["repo_usable_after_kill"] = chk.returncode == 0
    shutil.rmtree(repo, ignore_errors=True)
    return res


def scenario_coldwarm(root, refs, warm_n):
    cold, warm = [], []
    mems, cpus = [], []
    for i in range(5):  # 5 fresh repos for process-cold samples
        repo = root / f"cw-{i}"
        make_repo(repo, refs)
        r = one(repo)
        cold.append(r["wall_s"]); mems.append(r["peak_private_mb"]); cpus.append(r["cpu_s_lower_bound"])
        shutil.rmtree(repo, ignore_errors=True)
    repo = root / "cw-warm"
    make_repo(repo, refs)
    one(repo)
    for _ in range(warm_n):
        r = one(repo)
        warm.append(r["wall_s"]); mems.append(r["peak_private_mb"]); cpus.append(r["cpu_s_lower_bound"])
    shutil.rmtree(repo, ignore_errors=True)
    return {"refs": refs, "cold_process": stats(cold), "warm": stats(warm),
            "peak_private_mb_max": max(mems), "cpu_s_lower_bound_max": max(cpus)}


def scenario_pist_wt(root, pist, services, refs):
    home = root / "pist-home"; ws = root / "ws"; repos = ws / "repos"
    home.mkdir(parents=True); repos.mkdir(parents=True)
    toml = [f'workspace = "{ws.as_posix()}"', f'repos = "{repos.as_posix()}"']
    for i in range(services):
        origin = root / f"origin-{i}.git"
        make_repo(root / f"seed-{i}", refs)
        subprocess.run(["git", "clone", "-q", "--bare", str(root / f"seed-{i}"), str(origin)], check=True)
        subprocess.run(["git", "clone", "-q", str(origin), str(repos / f"svc{i}")], check=True)
        toml.append(f'[services.svc{i}]\nport = {20000 + i}')
    (home / "pist.toml").write_text("\n".join(toml) + "\n")
    env = dict(os.environ, PIST_HOME=str(home))
    names = [f"svc{i}" for i in range(services)]
    res = Run([str(pist), "worktree", "BENCH-1", *names, "--json"], env=env).start().finish(900).result()
    res["services"] = services
    return res


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--temp-root", required=True)
    ap.add_argument("--scales", default="1000,10000,50000,100000,200000")
    ap.add_argument("--name-len", type=int, default=20)
    ap.add_argument("--repos", type=int, default=12)
    ap.add_argument("--refs-per-repo", type=int, default=20000)
    ap.add_argument("--reps", type=int, default=3)
    ap.add_argument("--warm", type=int, default=20)
    ap.add_argument("--cancel-refs", type=int, default=300000)
    ap.add_argument("--pist")
    ap.add_argument("--only", default="")
    ap.add_argument("--out", default="git-scale.json")
    ap.add_argument("--md")
    a = ap.parse_args()
    root = Path(tempfile.mkdtemp(prefix="gitscale-", dir=a.temp_root))
    env = {"os": platform.platform(), "python": platform.python_version(),
           "git": subprocess.run(["git", "--version"], capture_output=True, text=True).stdout.strip(),
           "cpus": psutil.cpu_count(), "ram_gb": round(psutil.virtual_memory().total / 2**30, 1),
           "commit_limit_note": "Windows commit limit not read by this harness"}
    want = lambda n: not a.only or n in a.only.split(",")
    rep = {"env": env}
    def save(name):
        Path(a.out).write_text(json.dumps(rep, indent=1))
        print("SCENARIO_DONE", name, json.dumps(rep.get(name)), flush=True)
    try:
        if want("ladder"):
            rep["ladder"] = scenario_ladder(root, [int(x) for x in a.scales.split(",")], a.name_len)
            save("ladder")
        if want("serial_par"):
            rep["serial_par"] = scenario_serial_par(root, a.repos, a.refs_per_repo, a.reps)
            save("serial_par")
        if want("cancel"):
            rep["cancel"] = [scenario_cancel(root, a.cancel_refs, d) for d in (0.02, 0.1)]
            save("cancel")
        if want("coldwarm"):
            rep["coldwarm"] = scenario_coldwarm(root, a.refs_per_repo, a.warm)
            save("coldwarm")
        if want("pist_wt") and a.pist:
            rep["pist_wt"] = scenario_pist_wt(root, Path(a.pist), 6, 2000)
            save("pist_wt")
    finally:
        shutil.rmtree(root, ignore_errors=True)
        Path(a.out).write_text(json.dumps(rep, indent=1))
        if a.md:
            Path(a.md).write_text(to_md(rep))
    print(json.dumps(rep, indent=1))


def to_md(rep):
    L = ["# Pist Git scale (synthetic, report-only)", "", "```json", json.dumps(rep["env"], indent=1), "```", ""]
    if "ladder" in rep:
        L += ["## Ref ladder (single for-each-ref)", "", "| refs | exit | OOM | wall s | peak private MB | CPU s (lb) | stdout MB |", "|--:|--:|:-:|--:|--:|--:|--:|"]
        for r in rep["ladder"]:
            L.append(f"| {r['refs']} | {r['exit']} | {r['oom']} | {r['wall_s']} | {r['peak_private_mb']} | {r['cpu_s_lower_bound']} | {r['stdout_bytes']/2**20:.1f} |")
        L.append("")
    if "serial_par" in rep:
        L += ["## Serial vs parallel", "", "```json", json.dumps(rep["serial_par"], indent=1), "```", ""]
    for k in ("cancel", "coldwarm", "pist_wt"):
        if k in rep:
            L += [f"## {k}", "", "```json", json.dumps(rep[k], indent=1), "```", ""]
    return "\n".join(L)


from pathlib import Path  # noqa: E402

if __name__ == "__main__":
    main()
