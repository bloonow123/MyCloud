"""Run in p1 with python -B -m unittest test_storage. No persistent workspace."""
from base64 import b64encode
from contextlib import closing
from hashlib import sha256
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread
import unittest
from unittest.mock import patch
from uuid import uuid4

import fixtures
from server import Server
from storage import Problem, workspace


def samples():
    return {"scratch": ("试写", "初稿\n")}


def request(store, **changes):
    return dict(dict(library=store.library, base=1, requestId=str(uuid4()), text="改稿\n", assets=[]), **changes)


def interrupt():
    """Crash a separate process on either side of the actual Markdown rename."""
    _, folder, phase, key = sys.argv
    replace = os.replace

    def interrupted_replace(src, dest):
        if phase == "after":
            replace(src, dest)
        os._exit(42)

    with workspace(Path(folder), samples) as store, patch("storage.os.replace", interrupted_replace):
        store.save("scratch", request(store, requestId=key))


class StorageTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def crash(self, phase):
        key = str(uuid4())
        code = "from test_storage import interrupt; interrupt()"
        child = subprocess.run([sys.executable, "-B", "-c", code, str(self.root), phase, key],
                               cwd=Path(__file__).parent, timeout=15)
        self.assertEqual(child.returncode, 42)
        self.assertEqual((self.root / "scratch.md").read_text(encoding="utf8"),
                         "改稿\n" if phase == "after" else "初稿\n")
        return key

    def test_restart_before_replace(self):
        key = self.crash("before")
        with workspace(self.root, samples) as store:
            self.assertEqual(store.operation(key)["revision"], 2)
            self.assertEqual(store.read("scratch")["text"], "改稿\n")

    def test_restart_after_replace(self):
        key = self.crash("after")
        with workspace(self.root, samples) as store:
            self.assertEqual(store.read("scratch")["revision"], 2)
            self.assertEqual(store.save("scratch", request(store, requestId=key)), store.operation(key))
            self.assertEqual(store.read("scratch")["revision"], 2)

    def test_restart_retains_unrecognized_content(self):
        self.crash("before")
        file = self.root / "scratch.md"
        file.write_bytes(b"unexpected")
        with self.assertRaisesRegex(Problem, "无法核实"):
            with workspace(self.root, samples):
                self.fail("不得开放未核实的工作区")
        self.assertEqual(file.read_bytes(), b"unexpected")
        self.assertEqual(next(self.root.glob(".p1-*")).read_bytes(), "改稿\n".encode())

    def test_only_edit_changes_source_bytes(self):
        with workspace(self.root, fixtures.notes) as store:
            original = fixtures.notes()["long"][1]
            self.assertGreater(len(original.splitlines()), 10000)
            read = store.read("long")
            self.assertEqual(original, read["text"])
            store.save("long", request(store, text=read["text"]))
            self.assertEqual((self.root / "long.md").read_bytes(), original.encode())
            new = original.replace("第 157 组", "第 157 组（改）", 1)
            self.assertNotEqual(original, new)
            store.save("long", request(store, base=2, text=new))
        with workspace(self.root, fixtures.notes) as store:
            self.assertEqual(store.read("long")["text"], new)
            self.assertEqual((self.root / "long.md").read_bytes(), new.encode())

    def test_lost_ack_and_later_write(self):
        with workspace(self.root, samples) as store:
            first = request(store)
            store.save("scratch", first)  # Simulate dropping the response.
            store.save("scratch", request(store, base=2, text="家里"))
            self.assertEqual(store.operation(first["requestId"])["revision"], 2)
            self.assertEqual(store.save("scratch", first)["revision"], 2)
            for stale in (dict(first, text="不同内容"), request(store),
                          request(store, base=3, library=str(uuid4()))):
                with self.assertRaises(Problem) as caught:
                    store.save("scratch", stale)
                self.assertEqual(caught.exception.status, 409)
            self.assertEqual(store.read("scratch")["text"], "家里")
            self.assertEqual(store.read("scratch")["revision"], 3)

    def test_nonempty_directory_and_concurrent_writer(self):
        file = self.root / "original.md"
        file.write_bytes(b"untouched")
        with self.assertRaises(Problem), workspace(self.root, samples):
            self.fail("不能向现有非试写目录写入")
        self.assertEqual(list(self.root.iterdir()), [file])
        with workspace(self.root / "trial", samples):
            with self.assertRaises(Problem), workspace(self.root / "trial", samples):
                self.fail("不可启动第二个写实例")

    def test_http_local_only_and_attachment(self):
        data = b"GIF89a" + bytes(32)
        name = sha256(data).hexdigest() + ".gif"
        item = {"name": name, "data": b64encode(data).decode()}
        with workspace(self.root, samples) as store, Server(store, 0) as server:
            thread = Thread(target=server.serve_forever, kwargs={"poll_interval": .02})
            thread.start()
            port = server.server_port
            headers = {"Content-Type": "application/json", "X-MyCloud": "editor",
                       "Origin": f"http://127.0.0.1:{port}"}

            def send(path, payload=None, extra=None):
                with closing(HTTPConnection("127.0.0.1", port, timeout=5)) as conn:
                    if payload:
                        conn.request("POST", path, json.dumps(payload), headers | (extra or {}))
                    else:
                        conn.request("GET", path, headers=extra or {})
                    response = conn.getresponse()
                    return response.status, response.read()

            try:
                path = "/api/notes/scratch"
                save = request(store, text=f"![图](assets/{name})", assets=[item])
                self.assertEqual(send(path, extra={"Host": "unrelated.invalid"})[0], 403)
                self.assertEqual(send(path, save, {"Origin": "null"})[0], 403)
                self.assertEqual(send(path, save, {"X-MyCloud": ""})[0], 403)
                self.assertEqual(send(path, dict(save, assets=[dict(item, name="../image.gif")]))[0], 400)
                self.assertEqual(send("/assets/" + name)[0], 404)
                self.assertEqual(send("/static/../p1.sqlite3")[0], 404)
                self.assertEqual(send(path, dict(save, assets=[]))[0], 422)
                self.assertEqual(json.loads(send(path)[1])["revision"], 1)
                status, body = send(path, save)
                self.assertEqual(status, 200)
                self.assertEqual(send("/api/operations/" + save["requestId"]), (200, body))
                self.assertEqual(send("/assets/" + name), (200, data))
                self.assertEqual(json.loads(send(path)[1])["text"], save["text"])
            finally:
                server.shutdown()
                thread.join()
