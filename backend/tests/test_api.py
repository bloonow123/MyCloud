"""Exercise the same-origin application using a fresh library and static bundle."""
from base64 import b64decode, b64encode
from contextlib import contextmanager
from hashlib import sha256
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from uuid import uuid4

from fastapi.testclient import TestClient

from backend.__main__ import main
from backend.app import create_app
from backend.auth import hash_password, hasher
from backend.backup import backup, restore
from backend.storage import Problem, initialize, workspace


ORIGIN = "https://notes.test"
NOTE = "/api/notes/example"


class ApplicationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.account = {"username": "reader", "password": str(uuid4())}
        cls.password_hash = hash_password(cls.account["password"])

    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "library"
        self.dist = Path(tmp.name) / "dist"
        (self.dist / "static").mkdir(parents=True)
        (self.dist / "index.html").write_text("<title>MyCloud</title>", encoding="utf-8")
        (self.dist / "static/app.js").write_text("// public", encoding="utf-8")
        initialize(self.root, self.account["username"], self.password_hash, {"example": ("试读", "原文")})

    @contextmanager
    def client(self, origin=ORIGIN, **options):
        with workspace(self.root) as store:
            app = create_app(store, origin, dist=self.dist, **options)
            with TestClient(app, base_url=origin) as client:
                yield client

    def login(self, client):
        anonymous = client.get("/api/session").json()
        self.assertFalse(anonymous["authenticated"])
        headers = {"Origin": ORIGIN, "X-CSRF-Token": anonymous["csrf"]}
        response = client.post("/api/login", headers=headers, json=self.account)
        self.assertEqual(response.status_code, 200)
        session = response.json()
        self.assertTrue(session["authenticated"])
        self.assertNotEqual(session["csrf"], anonymous["csrf"])
        self.assertEqual(session["username"], self.account["username"])
        return {"Origin": ORIGIN, "X-CSRF-Token": session["csrf"]}

    def new_point(self, client, name, **fields):
        snapshot = client.get("/api/points").json()
        return dict(action="put", id=str(uuid4()), library=snapshot["library"], base=snapshot["version"],
                    requestId=str(uuid4()), name=name, lit=False, question="", aliases=[],
                    bindings=[], references=[]) | fields

    def test_host_must_match_the_canonical_origin(self):
        with self.client("https://Notes.test:443") as client:
            self.login(client)
            self.assertEqual(client.get(NOTE, headers={"Host": "other.test"}).status_code, 400)

    def test_local_instances_use_distinct_session_cookie_names(self):
        for port in (8795, 8796):
            with self.client(f"http://127.0.0.1:{port}") as client:
                cookie = client.get("/api/session").headers["set-cookie"]
                self.assertTrue(cookie.startswith(f"mycloud-local-{port}="))

    def login_status(self, root, origin, credentials, note=NOTE):
        with workspace(root) as store:
            with TestClient(create_app(store, origin, dist=self.dist), base_url=origin) as client:
                token = client.get("/api/session").json()["csrf"]
                headers = {"Origin": origin, "X-CSRF-Token": token}
                response = client.post("/api/login", headers=headers, json=credentials)
                if response.status_code == 200:
                    self.assertEqual(client.get(note).status_code, 200)
                return response.status_code

    def test_preview_uses_the_supplied_account_and_remains_local(self):
        root = self.root.parent / "preview"
        credentials = {"username": "tester", "password": str(uuid4())}
        argv = ["backend", "init", "--workspace", str(root), "--preview",
                "--username", credentials["username"], "--password-stdin"]
        with patch("sys.argv", argv), patch("sys.stdin", StringIO(credentials["password"])), patch("builtins.print"):
            main()
        origin = "http://127.0.0.1:8795"
        with workspace(root) as store:
            self.assertEqual(store.username, credentials["username"])
            self.assertNotIn(credentials["password"], store.password_hash)
            with self.assertRaisesRegex(Problem, "仅限本机"):
                create_app(store, ORIGIN, dist=self.dist)
        for folder, status in ((root, 200), (root, 200), (self.root, 401)):
            self.assertEqual(self.login_status(folder, origin, credentials, "/api/notes/linux"), status)

    def test_preview_requires_a_username_and_a_strong_password_before_creating_files(self):
        root = self.root.parent / "preview"
        argv = ["backend", "init", "--workspace", str(root), "--preview", "--password-stdin"]
        for args in (argv, argv + ["--username", "tester"]):
            with patch("sys.argv", args), patch("sys.stdin", StringIO(uuid4().hex[:8])), patch("sys.stderr", StringIO()):
                with self.assertRaises(SystemExit) as error:
                    main()
                self.assertEqual(error.exception.code, 2)
                self.assertFalse(root.exists())

    def test_legacy_short_password_still_works_only_on_loopback(self):
        root = self.root.parent / "legacy"
        credentials = {"username": "legacy", "password": uuid4().hex[:8]}
        initialize(root, credentials["username"], hasher.hash(credentials["password"]), {"example": ("试读", "原文")})
        self.assertEqual(self.login_status(root, "http://127.0.0.1:8795", credentials), 200)
        self.assertEqual(self.login_status(root, ORIGIN, credentials), 401)

    def test_public_shell_does_not_expose_private_files(self):
        with self.client() as client:
            self.assertIn("MyCloud", client.get("/").text)
            self.assertEqual(client.get("/static/app.js").text, "// public")
            for path in (NOTE, "/api/notes", "/api/search?q=test", "/api/recent", "/api/trash",
                         NOTE + "/deletion", NOTE + "/extraction?start=0", "/api/points", "/api/points/a/merge?target=b",
                         "/api/points/a/excerpt?note=b&revision=1",
                         f"/api/operations/{uuid4()}", "/assets/" + "a" * 64 + ".png"):
                with self.subTest(path=path):
                    self.assertEqual(client.get(path).status_code, 401)
            self.login(client)
            for path in ("/mycloud.sqlite3", "/notes/example.md", "/static/%2e%2e/%2e%2e/library/notes/example.md",
                         "/assets/..%5cnotes%5cexample.md", "/api/notes/..%5cexample"):
                with self.subTest(path=path):
                    response = client.get(path)
                    self.assertIn(response.status_code, (400, 403, 404))
                    self.assertNotIn("原文", response.text)
                    self.assertNotIn(str(self.root), response.text)

    def test_login_rotates_identifier_and_protects_https_cookie(self):
        with self.client() as client:
            anonymous = client.get("/api/session").json()
            headers = {"Origin": ORIGIN, "X-CSRF-Token": anonymous["csrf"]}
            login = client.post("/api/login", headers=headers, json=self.account)
            self.assertEqual(login.status_code, 200)
            flags = login.headers["set-cookie"].lower()
            self.assertIn("httponly", flags)
            self.assertIn("secure", flags)
            self.assertRegex(flags, r"samesite=(strict|lax)")
            self.assertEqual(client.get(NOTE).status_code, 200)
            old_cookie = login.request.headers["cookie"]
            self.assertEqual(client.get(NOTE, headers={"cookie": old_cookie}).status_code, 401)

    def test_search_rebuild_and_visits_are_isolated_from_authenticated_edits(self):
        with self.client() as client:
            for path in ("/api/search/rebuild", "/api/visits"):
                self.assertEqual(client.post(path, json={}).status_code, 401)
            headers = self.login(client)
            note = client.get(NOTE).json()
            tree = client.get("/api/notes").json()
            self.assertEqual(client.get("/api/search?q=test&offset=bad").status_code, 400)
            results = client.get("/api/search", params={"q": "原文"}).json()
            self.assertEqual(results["results"][0]["line"], 1)
            self.assertEqual(client.get("/api/recent").json()["results"], [])
            for path in ("/api/search/rebuild", "/api/visits"):
                self.assertEqual(client.post(path, json={}).status_code, 403)
                self.assertEqual(client.post(path, headers=headers, json={"library":"other"}).status_code, 409)
            visit = dict(library=note["library"], id="example", source=str(uuid4()), sequence=1, elapsedMs=1200)
            self.assertEqual(client.post("/api/visits", headers=headers, json=visit).status_code, 204)
            recent = client.get("/api/recent").json()
            self.assertEqual(recent["results"][0]["seconds"], 1)
            rebuilt = client.post("/api/search/rebuild", headers=headers, json={"library":note["library"]})
            self.assertEqual(rebuilt.json(), {"library": note["library"], "count": 1, "partial": False})
            self.assertEqual(client.get("/api/recent").json(), recent)
            self.assertEqual(client.get("/api/notes").json(), tree)
            self.assertEqual(client.get(NOTE).json(), note)

    def test_tree_changes_require_login_and_leave_parent_body_untouched(self):
        with self.client() as client:
            self.assertEqual(client.post("/api/tree", json={}).status_code, 401)
            headers = self.login(client)
            tree = client.get("/api/notes").json()
            original = client.get(NOTE).json()
            body = dict(library=tree["library"], base=tree["treeVersion"], requestId=str(uuid4()),
                        action="create", title="子页", parent="example")
            self.assertEqual(client.post("/api/tree", json=body).status_code, 403)
            create = client.post("/api/tree", headers=headers, json=body)
            self.assertEqual(create.status_code, 200)
            receipt = create.json()
            self.assertEqual(receipt["treeVersion"], tree["treeVersion"] + 1)
            self.assertEqual(receipt["action"], "create")
            self.assertEqual(client.get("/api/operations/" + body["requestId"]).json(), receipt)
            self.assertEqual(client.post("/api/tree", headers=headers, json=body).json(), receipt)
            self.assertEqual(client.get(NOTE).json(), original)
            child = client.get("/api/notes/" + receipt["id"]).json()
            self.assertEqual(child["text"], "")
            self.assertEqual(child["revision"], 1)
            current = client.get("/api/notes").json()
            self.assertEqual(current["notes"][1], dict(id=receipt["id"], parent="example",
                                                       title="子页", position=1, revision=1))
            stale = body | {"requestId": str(uuid4()), "title": "另一篇"}
            self.assertEqual(client.post("/api/tree", headers=headers, json=stale).status_code, 409)
            self.assertEqual(client.get("/api/notes").json(), current)

    def test_private_references_resolve_only_confirmed_revisions(self):
        endpoint = "/api/references/example"
        with self.client() as client:
            for path in (NOTE + "/targets", NOTE + "/backlinks", endpoint):
                self.assertEqual(client.get(path).status_code, 401)
            for path in (NOTE + "/anchors", endpoint + "/detach"):
                self.assertEqual(client.post(path, json={}).status_code, 401)
            headers = self.login(client)
            source = client.get(NOTE + "/targets").json()
            request = dict(library=source["library"], base=source["revision"], kind="range",
                           start=0, end=1, anchor=uuid4().hex)
            bind = NOTE + "/anchors"
            self.assertEqual(client.post(bind, json=request).status_code, 403)
            self.assertEqual(client.post(bind, headers=headers, json=request | {"base": 99}).status_code, 409)
            self.assertEqual(client.post(bind, headers=headers, json=request).json()["state"], "ok")
            result = client.get(endpoint, params={"anchor": request["anchor"]}).json()
            self.assertEqual(result["parts"], [{"text":"原文"}])
            copy = dict(library=source["library"], anchor=request["anchor"], token=result["token"])
            detach = endpoint + "/detach"
            self.assertEqual(client.post(detach, json=copy).status_code, 403)
            self.assertEqual(client.post(detach, headers=headers, json=copy).json()["text"], "原文")
            self.assertEqual(client.get(NOTE).json()["revision"], source["revision"])
            edit = dict(library=source["library"], base=source["revision"], requestId=str(uuid4()),
                        text="原文变化", edits=[{"from":2,"to":2,"insert":"变化"}])
            self.assertEqual(client.post(NOTE, json=edit, headers=headers).status_code, 200)
            self.assertEqual(client.post(detach, headers=headers, json=copy).status_code, 409)

    def test_extract_delete_and_restore_from_the_authenticated_browser_api(self):
        with self.client() as client:
            headers = self.login(client)
            source = client.get(NOTE).json()
            library = source["library"]
            edit = dict(library=library, requestId=str(uuid4()), base=source["revision"],
                        text="# 说明\n\n## 范例\n\n内容\n\n## 后文\n\n结论")
            self.assertEqual(client.post(NOTE, headers=headers, json=edit).status_code, 200)
            self.assertEqual(client.get(NOTE + "/extraction?start=bad").status_code, 400)
            plan = client.get(NOTE + "/extraction?start=2").json()
            self.assertFalse(plan["blocked"])
            command = dict(action="extract", library=library, id="example", requestId=str(uuid4()),
                           base=plan["treeVersion"], revision=plan["revision"], start=2,
                           token=plan["token"], title="范例")
            self.assertEqual(client.post("/api/tree", json=command).status_code, 403)
            created = client.post("/api/tree", headers=headers, json=command).json()
            child = created["id"]
            content = client.get("/api/notes/" + child).json()
            self.assertEqual(content["text"].strip(), "## 范例\n\n内容")
            self.assertIn(f"({child}.md)", client.get(NOTE).json()["text"])
            review = client.get(f"/api/notes/{child}/deletion").json()
            self.assertEqual([item["id"] for item in review["backlinks"]], ["example"])
            remove = dict(action="delete", library=library, id=child, requestId=str(uuid4()),
                          base=review["treeVersion"], revision=review["revision"], token=review["token"], parent=None)
            self.assertEqual(client.post("/api/tree", json=remove).status_code, 403)
            self.assertEqual(client.post("/api/tree", json=remove, headers=headers).status_code, 200)
            self.assertEqual(client.get("/api/notes/" + child).status_code, 404)
            self.assertEqual(client.get(f"/api/references/{child}").json()["state"], "missing")
            trash = client.get("/api/trash").json()
            self.assertEqual([page["id"] for page in trash["notes"]], [child])
            restore = dict(action="restore", library=library, id=child, requestId=str(uuid4()),
                           base=trash["treeVersion"], title="范例", parent="example")
            self.assertEqual(client.post("/api/tree", json=restore).status_code, 403)
            self.assertEqual(client.post("/api/tree", json=restore, headers=headers).status_code, 200)
            self.assertEqual(client.get("/api/notes/" + child).json()["text"], content["text"])
            self.assertEqual(client.get("/api/trash").json()["notes"], [])

    def test_point_excerpt_limits_content_checks_scope_revision_and_never_records_visits(self):
        with self.client() as client:
            headers = self.login(client)
            note = client.get(NOTE).json()
            text = "前文\n\n## 章节\n一\n二\n三\n四\n五\n六\n\n## 下一节\n" + "例" * 510
            edit = dict(library=note["library"], requestId=str(uuid4()), base=1, text=text)
            self.assertEqual(client.post(NOTE, headers=headers, json=edit).status_code, 200)
            whole = dict(note="example", anchor=None, revision=2)
            section = dict(whole, anchor=uuid4().hex, kind="section", start=2, end=9)
            line = dict(whole, anchor=uuid4().hex, kind="range", start=11, end=12)
            point = self.new_point(client, "原文", bindings=[whole, section, line], home="example")
            self.assertEqual(client.post("/api/points", headers=headers, json=point).status_code, 200)
            endpoint = f"/api/points/{point['id']}/excerpt"
            query = dict(note="example", revision=2)
            first = client.get(endpoint, params=query).json()
            self.assertEqual(first["text"], "前文\n\n## 章节\n一\n二\n三")
            self.assertIsNone(first["anchor"])
            self.assertTrue(first["truncated"])
            scoped = client.get(endpoint, params=query | dict(anchor=section["anchor"])).json()
            self.assertEqual(scoped, dict(library=note["library"], id=point["id"], note="example",
                                          anchor=section["anchor"], revision=2, start=2, end=9,
                                          text="## 章节\n一\n二\n三\n四\n五", truncated=True))
            long = client.get(endpoint, params=query | dict(anchor=line["anchor"])).json()
            self.assertEqual(long["text"], "例" * 500)
            self.assertTrue(long["truncated"])
            for invalid, status in ((dict(revision=1), 409), (dict(revision="bad"), 400),
                                    (dict(anchor=""), 400), (dict(anchor=uuid4().hex), 404),
                                    (dict(note="../example"), 404)):
                self.assertEqual(client.get(endpoint, params=query | invalid).status_code, status)
            self.assertEqual(client.get("/api/recent").json()["results"], [])
            self.assertIsNone(client.get("/api/points").json()["points"][0]["visits"])

    def test_authenticated_point_merge_preserves_judgment_and_receipt_after_restart(self):
        with self.client() as client:
            self.assertEqual(client.post("/api/points", json={}).status_code, 401)
            headers = self.login(client)
            note = client.get(NOTE).json()
            page = dict(note="example", anchor=None, revision=note["revision"])
            keep = self.new_point(client, "数字证书", lit=True, bindings=[page])
            self.assertEqual(client.post("/api/points", headers={"Origin": ORIGIN}, json=keep).status_code, 403)
            self.assertEqual(client.post("/api/points", headers=headers, json=keep).status_code, 200)
            old = self.new_point(client, "证书疑问", question="如何验证身份？")
            self.assertEqual(client.post("/api/points", headers=headers, json=old).status_code, 200)
            preview = client.get(f"/api/points/{old['id']}/merge", params={"target": keep["id"]}).json()
            self.assertIn(old["question"], preview["aliases"])
            merge = dict(action="merge", library=note["library"], requestId=str(uuid4()), base=preview["version"],
                         id=old["id"], target=keep["id"], token=preview["token"])
            self.assertEqual(client.post("/api/points", headers={"Origin": ORIGIN}, json=merge).status_code, 403)
            response = client.post("/api/points", headers=headers, json=merge)
            self.assertEqual(response.status_code, 200)
            self.assertEqual(response.json()["id"], keep["id"])

        with self.client() as client:
            headers = self.login(client)
            self.assertEqual(client.get("/api/operations/" + merge["requestId"]).json(), response.json())
            self.assertEqual(client.post("/api/points", headers=headers, json=merge).json(), response.json())
            merged, = client.get("/api/points").json()["points"]
            self.assertTrue(merged["lit"])
            self.assertIn(old["question"], merged["aliases"])
            self.assertEqual(client.get(NOTE).json(), note)

    def test_deletion_rechecks_new_point_evidence_and_restore_resolves_the_original_anchor(self):
        with self.client() as client:
            headers = self.login(client)
            preview = client.get(NOTE + "/deletion").json()
            delete = dict(action="delete", id="example", parent=None, library=preview["library"],
                          base=preview["treeVersion"], revision=preview["revision"], token=preview["token"],
                          requestId=str(uuid4()))
            binding = dict(note="example", anchor=uuid4().hex, revision=preview["revision"],
                           kind="range", start=0, end=1)
            point = self.new_point(client, "原文依据", lit=True, bindings=[binding])
            self.assertEqual(client.post("/api/points", headers=headers, json=point).status_code, 200)
            self.assertEqual(client.get(NOTE + "/backlinks").json()["items"], [])
            self.assertEqual(client.post("/api/tree", headers=headers, json=delete).status_code, 409)
            review = client.get(NOTE + "/deletion").json()
            impact, = review["backlinks"]
            self.assertTrue(impact["point"])
            self.assertEqual((impact["id"], impact["anchor"]), (point["id"], binding["anchor"]))
            delete.update(token=review["token"], requestId=str(uuid4()))
            removed = client.post("/api/tree", headers=headers, json=delete)
            self.assertEqual(removed.status_code, 200)
            orphan, = client.get("/api/points").json()["points"]
            self.assertTrue(orphan["lit"])
            self.assertEqual(orphan["bindings"][0]["state"], "deleted")
            restore = dict(action="restore", id="example", library=preview["library"], requestId=str(uuid4()),
                           base=removed.json()["treeVersion"], parent=None, title="新标题")
            self.assertEqual(client.post("/api/tree", headers=headers, json=restore).status_code, 200)
            restored, = client.get("/api/points").json()["points"]
            self.assertTrue(restored["lit"])
            original, = restored["bindings"]
            self.assertEqual((original["anchor"], original["state"], original["title"]),
                             (binding["anchor"], "ok", "新标题"))

    def test_clearing_a_page_requires_fresh_confirmation_for_whole_and_partial_point_evidence(self):
        with self.client() as client:
            headers = self.login(client)
            note = client.get(NOTE).json()
            page = dict(note="example", anchor=None, revision=note["revision"])
            whole = self.new_point(client, "整页", lit=True, bindings=[page])
            self.assertEqual(client.post("/api/points", headers=headers, json=whole).status_code, 200)
            clear = dict(library=note["library"], base=note["revision"], requestId=str(uuid4()), text="",
                         edits=[{"from": 0, "to": 2, "insert": ""}])
            blocked = client.post(NOTE, headers=headers, json=clear)
            self.assertEqual(blocked.status_code, 412)
            first = blocked.json()["impact"]
            self.assertEqual([item["id"] for item in first["items"]], [whole["id"]])

            binding = dict(page, anchor=uuid4().hex, kind="range", start=0, end=1)
            part = self.new_point(client, "一段", lit=True, bindings=[binding])
            self.assertEqual(client.post("/api/points", headers=headers, json=part).status_code, 200)
            replace = dict(clear, requestId=str(uuid4()), text="其他", edits=[{"from": 0, "to": 2, "insert": "其他"}])
            affected = client.post(NOTE, headers=headers, json=replace)
            self.assertEqual(affected.status_code, 412)
            self.assertEqual([item["id"] for item in affected.json()["impact"]["items"]], [part["id"]])
            stale = dict(clear, requestId=str(uuid4()), confirmation=first["token"])
            rejected = client.post(NOTE, headers=headers, json=stale)
            self.assertEqual(rejected.status_code, 412)
            self.assertEqual(client.get(NOTE).json(), note)
            updated = rejected.json()["impact"]
            self.assertEqual({item["id"] for item in updated["items"]}, {whole["id"], part["id"]})
            confirmed = dict(clear, requestId=str(uuid4()), confirmation=updated["token"])
            self.assertEqual(client.post(NOTE, headers=headers, json=confirmed).status_code, 200)
            self.assertEqual(client.get(NOTE).json()["text"], "")
            retained = client.get("/api/points").json()["points"]
            self.assertEqual({point["id"] for point in retained}, {whole["id"], part["id"]})
            for point in retained:
                self.assertTrue(point["lit"])
                self.assertEqual(point["bindings"][0]["state"], "missing")

    def test_origin_and_csrf_checked_before_mutation(self):
        with self.client() as client:
            token = client.get("/api/session").json()["csrf"]
            for headers in ({"Origin": ORIGIN}, {"X-CSRF-Token": token},
                            {"X-CSRF-Token": token, "Origin": "https://unrelated.test"}):
                self.assertEqual(client.post("/api/login", headers=headers, json=self.account).status_code, 403)
            headers = self.login(client)
            note = client.get(NOTE).json()
            edit = dict(requestId=str(uuid4()), library=note["library"], base=note["revision"], text="修改")
            for invalid in (headers | {"Origin": "null"}, headers | {"X-CSRF-Token": token}):
                self.assertEqual(client.post(NOTE, headers=invalid, json=edit).status_code, 403)
                self.assertEqual(client.post("/api/logout", headers=invalid, json={}).status_code, 403)
            self.assertEqual(client.get(NOTE).json(), note)

    def test_password_failures_are_rate_limited(self):
        with patch("backend.auth.now", return_value=100) as clock, self.client() as client:
            csrf = client.get("/api/session").json()["csrf"]
            headers = {"Origin": ORIGIN, "X-CSRF-Token": csrf}
            for expected in (401, 401, 401, 401, 401, 429):
                result = client.post("/api/login", headers=headers, json=self.account | {"password": "wrong"})
                self.assertEqual(result.status_code, expected)
                self.assertTrue(result.json()["error"])
            self.assertEqual(client.get(NOTE).status_code, 401)
            clock.return_value += 61
            self.login(client)

    def test_expired_session_cannot_read_or_write(self):
        with patch("backend.auth.now", return_value=100) as clock, self.client(session_ttl=10) as client:
            headers = self.login(client)
            note = client.get(NOTE).json()
            clock.return_value += 11
            change = dict(requestId=str(uuid4()), library=note["library"], base=note["revision"], text="过期")
            self.assertEqual(client.post(NOTE, headers=headers, json=change).status_code, 401)
            self.assertEqual(client.get(NOTE).status_code, 401)
            self.login(client)
            self.assertEqual(client.get(NOTE).json(), note)

    def test_restored_generation_rejects_old_writes_even_with_a_fresh_session(self):
        with self.client() as client:
            headers = self.login(client)
            note = client.get(NOTE).json()
            edit = dict(requestId=str(uuid4()), library=note["library"], base=note["revision"], text="已保存")
            response = client.post(NOTE, headers=headers, json=edit)
            self.assertEqual(response.status_code, 200)
            cookie = response.request.headers["Cookie"]
            stale = edit | dict(requestId=str(uuid4()), base=response.json()["revision"], text="旧标签")
        snapshot = self.root.parent / "snapshot"
        backup(self.root, snapshot)
        self.root = self.root.parent / "restored"
        restore(snapshot, self.root)
        with self.client() as client:
            self.assertEqual(client.get(NOTE, headers={"Cookie": cookie}).status_code, 401)
            headers = self.login(client)
            self.assertEqual(client.get("/api/operations/" + edit["requestId"]).status_code, 404)
            for request in (edit, stale):
                self.assertEqual(client.post(NOTE, headers=headers, json=request).status_code, 409)
            current = client.get(NOTE).json()
            self.assertEqual(current["revision"], stale["base"])
            self.assertEqual(current["text"], "已保存")
            self.assertNotEqual(current["library"], edit["library"])

    def test_save_receipt_and_attachment_survive_restart_but_logout_revokes_access(self):
        png = b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+yD9sAAAAASUVORK5CYII=")
        name = sha256(png).hexdigest() + ".png"
        asset = "/assets/" + name
        key = str(uuid4())
        operation = "/api/operations/" + key
        with self.client() as client:
            headers = self.login(client)
            notes = client.get("/api/notes").json()
            self.assertEqual([n["title"] for n in notes["notes"]], ["试读"])
            request = dict(library=notes["library"], requestId=key, base=notes["notes"][0]["revision"],
                           text=f"试写\n\n![图](assets/{name})", assets=[dict(name=name, data=b64encode(png).decode())])
            response = client.post(NOTE, headers=headers, json=request)
            self.assertEqual(response.status_code, 200)
            receipt = response.json()
            self.assertEqual(receipt["revision"], request["base"] + 1)
            self.assertEqual(client.get(asset).content, png)
            old_cookie = response.request.headers["Cookie"]
            self.assertEqual(client.post("/api/logout", headers=headers, json={}).status_code, 204)
            for path in (NOTE, asset, operation):
                self.assertEqual(client.get(path, headers={"Cookie": old_cookie}).status_code, 401)

        with self.client() as client:
            headers = self.login(client)
            self.assertEqual(client.get(operation).json(), receipt)
            self.assertEqual(client.post(NOTE, headers=headers, json=request).json(), receipt)
            stale = request | {"requestId": str(uuid4()), "text": "旧页面"}
            self.assertEqual(client.post(NOTE, headers=headers, json=stale).status_code, 409)
            self.assertEqual(client.get(NOTE).json()["text"], request["text"])
            self.assertEqual(client.get(asset).content, png)
