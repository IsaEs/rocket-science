"""Direct-executable CLI/MCP contract probe. Only disposable offline Windows VM.
This does not test interactive cmd/PowerShell waiting or Explorer visual behavior.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import struct
import subprocess
import tempfile


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def pe_subsystem(path):
    """PE32 and PE32+ share the Subsystem offset in the optional header."""
    with path.open("rb") as stream:
        dos = stream.read(64)
        if len(dos) != 64 or dos[:2] != b"MZ":
            raise ValueError("not a PE executable")
        offset = struct.unpack_from("<I", dos, 60)[0]
        if offset < 64 or offset > path.stat().st_size - 94:
            raise ValueError("invalid PE offset")
        stream.seek(offset)
        header = stream.read(94)
        if header[:4] != b"PE\0\0" or struct.unpack_from("<H", header, 20)[0] < 70:
            raise ValueError("invalid PE header")
        if struct.unpack_from("<H", header, 24)[0] not in (0x10B, 0x20B):
            raise ValueError("unsupported PE optional header")
        return struct.unpack_from("<H", header, 24 + 68)[0]


def mcp_tools(output):
    """Only exact JSON-RPC responses on stdout; reject banner or duplicate IDs."""
    responses = [json.loads(line) for line in output.splitlines()]
    if any(not isinstance(resp, dict) or resp.get("jsonrpc") != "2.0" for resp in responses):
        raise ValueError("non JSON-RPC stdout")
    if (len(responses) != 2 or any(type(resp.get("id")) is not int for resp in responses)
            or {resp["id"] for resp in responses} != {1, 2}):
        raise ValueError("unexpected response count/IDs")
    by_id = {resp["id"]: resp for resp in responses}
    if any("error" in resp or not isinstance(resp.get("result"), dict) for resp in responses):
        raise ValueError("MCP error")
    initial = by_id[1]["result"]
    if (initial.get("protocolVersion") != "2024-11-05"
            or not isinstance(initial.get("serverInfo"), dict)
            or initial["serverInfo"].get("name") != "ted"):
        raise ValueError("unexpected initialization")
    tools = by_id[2]["result"].get("tools")
    if not isinstance(tools, list) or not tools or any(not isinstance(tool, dict) for tool in tools):
        raise ValueError("empty tools")
    names = [tool.get("name") for tool in tools]
    if any(not isinstance(name, str) or not name for name in names) or len(set(names)) != len(names):
        raise ValueError("invalid/duplicate tool names")
    return sorted(names)


def probe(exe, config, expected, subsystem):
    if sha256(exe) != expected or pe_subsystem(exe) != subsystem:
        raise ValueError("unexpected executable identity or PE subsystem")
    results = {}

    def run(args, input_bytes=b""):
        return subprocess.run(
            [str(exe), *args],
            cwd=config.parent,
            input=input_bytes,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=20,
            check=False,
            shell=False,
        )

    version = run(["--version"])
    if version.returncode != 0 or not re.match(rb"(?i)^ted\s+", version.stdout):
        raise ValueError("CLI version failed")
    results["version_exit"] = version.returncode
    invalid = run(["--not-a-real-ted-launch-pilot-flag"])
    if invalid.returncode == 0 or not invalid.stderr.strip() or invalid.stdout.strip():
        raise ValueError("CLI error/stdio behavior changed")
    results["invalid_exit"] = invalid.returncode
    validate = run(["config", "validate", str(config)])
    if validate.returncode != 0:
        raise ValueError("synthetic config validation failed")
    results["config_validate_exit"] = validate.returncode
    messages = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2024-11-05", "capabilities": {},
            "clientInfo": {"name": "ted-launch-pilot", "version": "1"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
    ]
    data = ("\n".join(json.dumps(message) for message in messages) + "\n").encode()
    mcp = run(["mcp", "--config", str(config), "--cwd", str(config.parent)], data)
    if mcp.returncode != 0:
        raise ValueError("MCP exit failed")
    names = mcp_tools(mcp.stdout.decode("utf-8", errors="strict"))
    results["mcp_exit"] = mcp.returncode
    results["mcp_tool_count"] = len(names)
    results["mcp_tool_names_sha256"] = hashlib.sha256("\n".join(names).encode()).hexdigest()
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--setup", required=True, type=Path)
    parser.add_argument("--expected-sha256", required=True)
    parser.add_argument("--expected-subsystem", choices=[2, 3], default=3, type=int)
    parser.add_argument("--disposable-offline-test-vm", required=True, action="store_true")
    args = parser.parse_args()
    if os.name != "nt" or not args.disposable_offline_test_vm:
        parser.error("disposable offline Windows VM only")
    expected = args.expected_sha256.lower()
    if not re.fullmatch("[0-9a-f]{64}", expected):
        parser.error("invalid SHA-256")
    setup = json.loads(args.setup.read_text(encoding="utf-8"))
    if setup.get("schema") != "ted.windows-launch-pilot.setup.v1" or setup.get("executable_sha256_verified") != expected:
        parser.error("unexpected setup manifest")
    root = args.setup.parent.resolve(strict=True)
    if (Path(setup["root"]).resolve(strict=True) != root
            or root.parent != Path(tempfile.gettempdir()).resolve(strict=True)
            or not re.fullmatch(r"TED kısayol pilot [0-9a-f]{32}", root.name)):
        parser.error("unexpected fixture root")
    # Only direct fixture entry point; never run conhost or a shell wrapper.
    case = root / "create-no-window-control"
    exe, config = case / "ted.exe", case / "ted.toml"
    if (exe.resolve(strict=True) != exe or config.resolve(strict=True) != config
            or case.resolve(strict=True) != case):
        parser.error("linked fixture paths are not accepted")
    rows = [row for row in setup["cases"] if row["case"] == "create-no-window-control"]
    if len(rows) != 1 or rows[0]["config_sha256"] != sha256(config):
        parser.error("fixture configuration changed")
    results = probe(exe, config, expected, args.expected_subsystem)
    print(json.dumps({
        "schema": "ted.windows-launch-pilot.stdio.v1",
        "sha256": expected,
        "pe_subsystem": args.expected_subsystem,
        "tests": results,
        "shell_interactive_wait": "not_run",
        "desktop_flash": "not_run",
    }, indent=2))


if __name__ == "__main__":
    main()
