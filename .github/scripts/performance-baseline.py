#!/usr/bin/env python3
"""Loopback-only real-binary perf baseline. Timing is report-only; invariants fail.
Use release builds. Windows IPC needs a dedicated, otherwise idle CI account.
"""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import queue
import socket
from http.client import HTTPConnection
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit

from performance_cache import hot_cache_samples

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--radar", type=Path, required=True)
parser.add_argument("--ted", type=Path, help="Optional release TED binary")
parser.add_argument("--samples", type=int, default=30)
parser.add_argument("--isolated-windows-ipc", action="store_true",
                    help="Only on a fresh dedicated runner: daemon is scoped by Windows account")
args = parser.parse_args()
assert 5 <= args.samples <= 200
args.radar = args.radar.resolve(strict=True)
if args.ted:
    args.ted = args.ted.resolve(strict=True)
metrics = {}
def stats(samples):
    s = sorted(samples)
    return dict(n=len(s), min_ms=round(s[0], 2),
                p50_ms=round(s[math.ceil(len(s)*.5)-1], 2),
                p95_ms=round(s[math.ceil(len(s)*.95)-1], 2),
                max_ms=round(s[-1], 2))
def timed(name, fn, warmups=3):
    samples = []
    for i in range(args.samples + warmups):
        start = time.perf_counter()
        fn()
        ms = (time.perf_counter()-start)*1000
        if i >= warmups: samples.append(ms)
    metrics[name] = stats(samples)

def timed_hot_cache(name, prime, read):
    measured = hot_cache_samples(
        name, samples=args.samples, warmups=3, prime=prime, read=read,
        requests=requests, expected_prime_path="/rest/api/2/issue/DEMO-1",
        log=lambda detail: print(detail, file=sys.stderr),
    )
    metrics[name] = stats(measured)


issue = {"key":"DEMO-1","fields":{"summary":"Synthetic", "status":{"name":"Open"},
    "comment":{"comments":[{"id":str(i),"body":"Synthetic text "*25} for i in range(100)]}}}
body = json.dumps(issue).encode()
search_body=json.dumps({"total":50,"startAt":0,"maxResults":50,"issues":[
    {"key":f"DEMO-{i}","fields":{"summary":f"Synthetic issue {i}",
    "status":{"name":"Open","statusCategory":{"key":"new"}},"issuetype":{"name":"Story","subtask":False}}}
    for i in range(1,51)]}).encode()
requests = []
class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def do_GET(self):
        path = urlsplit(self.path).path
        requests.append(path)
        data={"/rest/api/2/issue/DEMO-1":body,"/rest/api/2/search":search_body}.get(path)
        self.send_response(200 if data is not None else 404)
        if data is None:data=b'{}'
        self.send_header("Content-Type","application/json")
        self.send_header("Content-Length",str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    def do_POST(self):
        requests.append("UNEXPECTED WRITE")
        self.send_error(405)
    def log_message(self,*_): pass

class Mcp:
    def __init__(self, cmd, cwd, env):
        self.p = subprocess.Popen(cmd, cwd=cwd, env=env, stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                  text=True, encoding="utf-8")
        self.q = queue.Queue()
        self.id = 0
        def read_lines():
            for line in self.p.stdout:
                self.q.put(line)
            self.q.put(None)
        threading.Thread(target=read_lines, daemon=True).start()
    def request(self, method, params=None):
        self.id += 1
        self.p.stdin.write(json.dumps(dict(jsonrpc="2.0",id=self.id,method=method,params=params or {}))+"\n")
        self.p.stdin.flush()
        line = self.q.get(timeout=15)
        assert line, f"MCP terminated: {self.p.poll()}"
        r = json.loads(line)
        assert r["id"] == self.id and "error" not in r, r
        return r["result"]
    def init(self):
        result = self.request("initialize")
        assert result["serverInfo"]
        self.p.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
        self.p.stdin.flush()
    def close(self):
        if self.p.poll() is None:
            self.p.stdin.close()
            try: self.p.wait(timeout=3)
            except subprocess.TimeoutExpired:
                self.p.kill(); self.p.wait(timeout=3)
        self.p.stdout.close()
    def __enter__(self): return self
    def __exit__(self,*_): self.close()

def assert_tools(m):
    assert m.request("tools/list")["tools"]

def sha256(path):
    with path.open("rb") as f: return hashlib.file_digest(f,"sha256").hexdigest()

with tempfile.TemporaryDirectory(prefix="rs-perf-",dir="/tmp" if os.name!="nt" else None) as tmp:
    root = Path(tmp)
    home = root/"home"; home.mkdir()
    runtime = root/"runtime";runtime.mkdir(mode=0o700)
    env = {k:v for k,v in os.environ.items() if k.upper() in
        {"PATH","SYSTEMROOT","WINDIR","COMSPEC","PATHEXT","LANG","LC_ALL"}}
    env.update({k:str(home) for k in ["HOME","USERPROFILE","LOCALAPPDATA","APPDATA","XDG_CACHE_HOME","XDG_CONFIG_HOME"]})
    env.update(XDG_RUNTIME_DIR=str(runtime),TED_TOOLS_LOG_DIR=str(root/"logs"),TEMP=str(root),TMP=str(root),TMPDIR=str(root))
    server = ThreadingHTTPServer(("127.0.0.1",0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever,daemon=True).start()
    endpoint = "http://127.0.0.1:"+str(server.server_port)
    (root/"settings.json").write_text(json.dumps(dict(active_profile="synthetic",network=dict(
        accept_invalid_certs=False, timeout_seconds=5, bypass_proxy=True),
        cache=dict(enabled=True,encrypt_at_rest=False),
        profiles={"synthetic":{"jira":{"url":endpoint,"token":"synthetic-fixture"}}})),encoding="utf-8")
    radar = str(args.radar)
    def command(exe, *flags):
        result = subprocess.run([exe,*flags],cwd=root,env=env, capture_output=True,text=True,encoding="utf-8",timeout=15,check=True)
        return json.loads(result.stdout)
    def view(*flags):
        r = command(radar,"--json",*flags,"jira","view","DEMO-1")
        assert r["key"] == "DEMO-1" and len(r["fields"]["comment"]["comments"])==100
    def call(mcp):
        r=mcp.request("tools/call",dict(name="jira_view",arguments={"key":"DEMO-1"}))
        assert not r["isError"],r
        assert json.loads(r["content"][0]["text"])["key"]=="DEMO-1"
    daemon_started=False
    report={"platform":platform.platform(),"samples":args.samples,"fixture_bytes":len(body),
        "radar_sha256":sha256(args.radar)}
    try:
        before=len(requests)
        timed("radar_cli_spawn_fresh",lambda:view("--no-daemon","--fresh"))
        assert len(requests)-before==args.samples+3
        timed_hot_cache("radar_cli_spawn_cache_hit",
                        lambda:view("--no-daemon","--fresh"),lambda:view("--no-daemon"))
        def init_mcp():
            with Mcp([radar,"mcp"],root,env) as m: m.init()
        # Includes clean process teardown; not a pure handshake latency.
        timed("radar_mcp_process_lifecycle",init_mcp)
        with Mcp([radar,"--fresh","mcp"],root,env) as m:
            m.init()
            timed("radar_mcp_tools_list",lambda:assert_tools(m))
            before=len(requests)
            timed("radar_mcp_fresh",lambda:call(m))
            assert len(requests)-before==args.samples+3
        with Mcp([radar,"--fresh","mcp"],root,env) as fresh, Mcp([radar,"mcp"],root,env) as m:
            fresh.init();m.init()
            timed_hot_cache("radar_mcp_cache_hit",lambda:call(fresh),lambda:call(m))
        if os.name!="nt" or args.isolated_windows_ipc:
            # Unix daemon's socket isolated by private XDG_RUNTIME_DIR. Windows
            # named pipe identity is account-scoped; never take over an existing daemon.
            status=command(radar,"--json","daemon","status")
            assert status["status"]=="stopped","refuse to use or replace an existing daemon"
            start=time.perf_counter()
            daemon_started=True
            started=command(radar,"--json","daemon","start")
            report["radar_daemon_start_ms"]=round((time.perf_counter()-start)*1000,2)
            assert started["status"]=="running"
            before=len(requests);timed("radar_cli_ipc_fresh",lambda:view("--fresh"))
            assert len(requests)-before==args.samples+3
            timed_hot_cache("radar_cli_ipc_cache_hit",lambda:view("--fresh"),view)
            status=command(radar,"--json","daemon","status")
            assert status["pid"]==started["pid"]
            report["radar_daemon_memory_bytes"]=status["memory_bytes"]
            if report["radar_daemon_memory_bytes"] is None and os.name != "nt":
                # Only sample the fixture daemon PID returned by the owned handshake.
                rss=subprocess.run(["ps","-o","rss=","-p",str(status["pid"])],
                                   capture_output=True,text=True,timeout=3,check=True).stdout.strip()
                report["radar_daemon_rss_bytes"]=int(rss)*1024
        else: report["radar_ipc_skipped"]="Windows IPC requires --isolated-windows-ipc on a dedicated account"
        if args.ted:
            config=root/"ted.toml"
            config.write_text("""version = 1
[radar]
executable = '""" + args.radar.as_posix() + """'
no_daemon = true
[workflows]
directory = 'workflows'
[daemon]
state_dir = 'state'
[worklog]
auto_send = false
notify = false
workdays = [1]
[deploy]
enabled = false
[pr_gate]
enabled = false
[jenkins]
enabled = false
[update]
enabled = false
""".replace("workdays = [1]", f"workdays = [{(time.localtime().tm_wday+3)%7+1}]"),encoding="utf-8")
            report["ted_sha256"]=sha256(args.ted)
            cmd=[str(args.ted),"mcp","--config",str(config),"--cwd",str(root)]
            # Verify an actual authenticated daemon readiness response, not a
            # process/window-shell launch alone. Polling quantization <= 5 ms.
            original_config=config.read_text(encoding="utf-8")
            state=root/"state";urlfile=state/"daemon.url"
            daemon_cmd=[str(args.ted),"daemon","--config",str(config),"--cwd",str(root),"--no-open"]
            timings=[];rss_samples=[]
            for i in range(args.samples+3):
                # Fresh port avoids Windows TIME_WAIT from the previous instance.
                with socket.socket() as sock:
                    sock.bind(("127.0.0.1",0));port=sock.getsockname()[1]
                config.write_text(original_config.replace("[daemon]","[daemon]\nport = "+str(port)),encoding="utf-8")
                urlfile.unlink(missing_ok=True)
                t=time.perf_counter()
                with subprocess.Popen(daemon_cmd,cwd=root,env=env,stdin=subprocess.DEVNULL,
                                      stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL) as proc:
                    try:
                        deadline=time.monotonic()+15
                        while time.monotonic()<deadline:
                            if proc.poll() is not None:raise RuntimeError("TED fixture daemon exited before readiness")
                            try:
                                url=urlfile.read_text(encoding="utf-8").strip()
                                assert url.startswith(f"http://127.0.0.1:{port}/#token=")
                                token=url.split("#token=")[1];assert len(token)==48
                                conn=HTTPConnection("127.0.0.1",port,timeout=.5)
                                try:
                                    conn.request("GET","/api/status",headers={"X-Ted-Token":token})
                                    resp=conn.getresponse();status=json.loads(resp.read())
                                    if resp.status==200 and status["version"]:
                                        assert not status["auto_send"] and not status["notify"]
                                        if i>=3: timings.append((time.perf_counter()-t)*1000)
                                        break
                                finally:conn.close()
                            except (OSError,ValueError):pass
                            time.sleep(.005)
                        else:raise TimeoutError("TED readiness timeout")
                        if os.name!="nt":
                            rss=subprocess.run(["ps","-o","rss=","-p",str(proc.pid)],capture_output=True,
                                               text=True,timeout=3,check=True).stdout.strip()
                            if i>=3:rss_samples.append(int(rss)*1024)
                    finally:
                        proc.terminate()
                        try:proc.wait(timeout=3)
                        except subprocess.TimeoutExpired:proc.kill();proc.wait(timeout=3)
            metrics["ted_daemon_ready"]=stats(timings)
            if rss_samples:report["ted_daemon_ready_rss_bytes_max"]=max(rss_samples)
            def init_ted():
                with Mcp(cmd,root,env) as m: m.init()
            timed("ted_mcp_process_lifecycle",init_ted)
            # Same 50-issue workload through TED CLI and MCP business entrypoints.
            # The default IPC transport is enabled only when our own isolated
            # daemon is running; non-IPC Windows runs use explicit no_daemon.
            config.write_text(config.read_text(encoding="utf-8").replace("no_daemon = true",
                "no_daemon = "+str(not daemon_started).lower()),encoding="utf-8")
            report["ted_radar_transport"]="ipc" if daemon_started else "spawn"
            def ted_issues():
                r=subprocess.run([str(args.ted),"issues","--config",str(config),"--cwd",str(root)],
                    cwd=root,env=env,capture_output=True,text=True,encoding="utf-8",timeout=15,check=True)
                assert len(r.stdout.splitlines())==50 and "DEMO-50" in r.stdout
            before=len(requests)
            timed("ted_cli_issues_50_fresh",ted_issues)
            assert requests[before:]==["/rest/api/2/search"]*(args.samples+3)
            def ted_issue_tool(m):
                r=m.request("tools/call",dict(name="ted_workspace_issues",arguments={}))
                assert not r["isError"],r
                tasks=json.loads(r["content"][0]["text"])["tasks"]
                assert len(tasks)==50 and any(t["key"]=="DEMO-50" for t in tasks)
            with Mcp(cmd,root,env) as m:
                m.init();timed("ted_mcp_tools_list",lambda:assert_tools(m))
                before=len(requests)
                timed("ted_mcp_issues_50_fresh",lambda:ted_issue_tool(m))
                assert requests[before:]==["/rest/api/2/search"]*(args.samples+3)
        assert all(r in {"/rest/api/2/issue/DEMO-1","/rest/api/2/search"} for r in requests),requests
        report["metrics"]=metrics
        print(json.dumps(report,indent=2))
    finally:
        if daemon_started:
            command(radar,"--json","daemon","stop")
            # Don't delete files while our detached process still has them open.
            deadline=time.monotonic()+5
            while command(radar,"--json","daemon","status")["status"]!="stopped":
                if time.monotonic()>deadline: raise RuntimeError("fixture daemon did not stop")
                time.sleep(.1)
        server.shutdown()
        server.server_close()
