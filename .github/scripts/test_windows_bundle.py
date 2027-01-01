import hashlib
import importlib.util
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZipFile

SPEC = importlib.util.spec_from_file_location("windows_bundle", Path(__file__).with_name("windows-bundle.py"))
bundle = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(bundle)


class BundleTest(unittest.TestCase):
    def setUp(self):
        self.tmp = TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.source = self.root / "dist"
        self.source.mkdir()
        self.dest = self.root / "package.zip"
        lines = []
        for name in bundle.EXES:
            data = name.encode()
            (self.source / name).write_bytes(data)
            lines.append(f"{hashlib.sha256(data).hexdigest()}  {name}")
        (self.source / "SHA256SUMS").write_text("\n".join(lines) + "\n", encoding="ascii")

    def test_exact_contents_and_no_overwrite(self):
        bundle.create_bundle(self.source, self.dest)
        with ZipFile(self.dest) as archive:
            self.assertEqual(archive.namelist(), list(bundle.NAMES))
            for name in bundle.NAMES:
                self.assertEqual(archive.read(name), (self.source / name).read_bytes())
        original = self.dest.read_bytes()
        with self.assertRaises(FileExistsError):
            bundle.create_bundle(self.source, self.dest)
        self.assertEqual(self.dest.read_bytes(), original)

    def test_bad_checksum_is_rejected(self):
        (self.source / "ted.exe").write_bytes(b"different")
        with self.assertRaises(ValueError):
            bundle.create_bundle(self.source, self.dest)
        self.assertFalse(self.dest.exists())

    def test_extra_or_missing_asset_is_rejected(self):
        extra = self.source / "extra.exe"
        extra.write_bytes(b"unexpected")
        with self.assertRaises(ValueError):
            bundle.create_bundle(self.source, self.dest)
        extra.unlink()
        (self.source / "radar.exe").unlink()
        with self.assertRaises(ValueError):
            bundle.create_bundle(self.source, self.dest)
        self.assertFalse(self.dest.exists())

if __name__ == "__main__":
    unittest.main()
