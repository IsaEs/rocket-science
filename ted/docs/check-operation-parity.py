"""Check that the manual parity audit accounts for all HTTP routes and typed actions.

This checks inventory coverage, not functional parity. Run from any directory
with Python 3; no build, network or user configuration needed.
"""
from collections import Counter
from pathlib import Path
import re

ted = Path(__file__).resolve().parents[1]
doc = (ted / "docs/OPERATION-PARITY.md").read_text(encoding="utf-8")
server = (ted / "src/daemon.rs").read_text(encoding="utf-8")
api = server.split("let api = Router::new()", 1)[1].split(".layer(middleware", 1)[0]
routes = []
for route in re.finditer(r'\.route\(\s*"([^"]+)"\s*,(.*?)(?=\s*\.route\(|\Z)', api, re.S):
    for method in re.findall(r'\b(get|post|put|patch|delete)\(\w+\)', route[2]):
        routes.append(method.upper() + " /api" + route[1])

expected = routes[:]
for prefix, source, enum in [
    ("workspace", "workspace", "Request"),
    ("project", "project_workspace", "Action"),
    ("confluence", "confluence", "ConfluenceRequest"),
]:
    body = (ted / f"src/{source}.rs").read_text().split(f"pub enum {enum} {{", 1)[1].split("\n}", 1)[0]
    variants = re.findall(r"^    ([A-Z]\w+)(?:\s*\{|,)", body, re.M)
    expected.extend(prefix + ":" + re.sub(r"(?<!^)(?=[A-Z])", "_", v).lower() for v in variants)

actual = re.findall(r"^\| `((?:GET |POST |PUT |PATCH |DELETE |workspace:|project:|confluence:)[^`]+)` \|", doc, re.M)
missing = Counter(expected) - Counter(actual)
extra = Counter(actual) - Counter(expected)
if missing or extra:
    raise SystemExit(f"Parity inventory mismatch. Missing: {dict(missing)}; extra/duplicate: {dict(extra)}")
print(f"Parity inventory: {len(routes)} HTTP routes; {len(expected)-len(routes)} typed actions; complete static coverage.")
