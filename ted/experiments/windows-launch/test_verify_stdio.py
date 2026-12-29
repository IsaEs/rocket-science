import json
import struct
import tempfile
import unittest
from pathlib import Path
from verify_stdio import mcp_tools, pe_subsystem


def fixture_pe(subsystem):
    data = bytearray(64 + 94)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 60, 64)
    data[64:68] = b"PE\0\0"
    struct.pack_into("<H", data, 64 + 20, 70)
    struct.pack_into("<H", data, 64 + 24, 0x20B)
    struct.pack_into("<H", data, 64 + 24 + 68, subsystem)
    return data


def rpc_output(names):
    return "\n".join([
        json.dumps({"jsonrpc": "2.0", "id": 1, "result": {"protocolVersion": "2024-11-05", "serverInfo": {"name": "ted"}}}),
        json.dumps({"jsonrpc": "2.0", "id": 2, "result": {"tools": [{"name": n} for n in names]}}),
    ])


class TestProbe(unittest.TestCase):
    def test_pe_subsystem(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "test.exe"
            for subsystem in (2, 3):
                path.write_bytes(fixture_pe(subsystem))
                self.assertEqual(pe_subsystem(path), subsystem)
            path.write_bytes(b"MZ")
            with self.assertRaises(ValueError):
                pe_subsystem(path)

    def test_exact_rpc_output(self):
        self.assertEqual(mcp_tools(rpc_output(["b", "a"])), ["a", "b"])
        for output in (rpc_output(["a", "a"]), rpc_output([]), "banner\n" + rpc_output(["a"]),
                       rpc_output(["a"]) + "\n{}", rpc_output(["a"]).replace("\n", "\n\n"), '{"jsonrpc":"2.0","id":1,"error":{}}'):
            with self.subTest(output=output), self.assertRaises(ValueError):
                mcp_tools(output)


if __name__ == "__main__":
    unittest.main()
