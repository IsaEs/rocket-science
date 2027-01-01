"""Package only the smoke-verified stable Windows artifacts, without changing updater files."""
import argparse
import hashlib
from pathlib import Path
import re
from zipfile import ZIP_DEFLATED, ZipFile

EXES = ("pist.exe", "radar.exe", "ted.exe")
NAMES = (*EXES, "SHA256SUMS")


def digest(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def create_bundle(source: Path, destination: Path) -> None:
    if set(p.name for p in source.iterdir()) != set(NAMES):
        raise ValueError("expected exactly the three stable executables and SHA256SUMS")
    if any(not (source / name).is_file() or (source / name).is_symlink() for name in NAMES):
        raise ValueError("bundle inputs must be regular files")
    expected = {}
    for line in (source / "SHA256SUMS").read_text(encoding="ascii").splitlines():
        match = re.fullmatch(r"([0-9a-f]{64}) [ *](pist|radar|ted)\.exe", line)
        if not match:
            raise ValueError("invalid smoke checksum line")
        name = match[2] + ".exe"
        if name in expected:
            raise ValueError("duplicate smoke checksum")
        expected[name] = match[1]
    if set(expected) != set(EXES) or any(digest(source / n) != expected[n] for n in EXES):
        raise ValueError("smoke checksum mismatch")
    expected["SHA256SUMS"] = digest(source / "SHA256SUMS")
    # Exclusive creation: cannot replace an existing package.
    with destination.open("xb") as output:
        with ZipFile(output, "w", compression=ZIP_DEFLATED, compresslevel=6) as archive:
            for name in NAMES:
                archive.write(source / name, arcname=name)
    with ZipFile(destination) as archive:
        if archive.namelist() != list(NAMES):
            raise ValueError("unexpected archive members")
        for name in NAMES:
            with archive.open(name) as stream:
                if hashlib.file_digest(stream, "sha256").hexdigest() != expected[name]:
                    raise ValueError(f"archive content mismatch: {name}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    create_bundle(args.source, args.destination)
