"""Compare the two encodings against the same logical edits, never a saved line number."""
from dataclasses import replace
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from uuid import uuid4

from anchors import Binding, CLOSE, Edit, OPEN, explicit, implicit
from references import (CASES, KINDS, MODES, Confirmation, Document, ReferenceLab,
                        backlinks, example, expand, fixtures, scenario)
from storage import Problem, workspace


def command(store, note, **extra):
    return dict(library=store.library, base=1, requestId=str(uuid4()), id=note) | extra


class EncodingTests(unittest.TestCase):
    def test_same_edit_matrix(self):
        for mode, kind in CASES.values():
            text, span = example(mode, kind)
            original = span.excerpt(text)
            for action in ("prepend", "revise", "extend", "move", "copy", "duplicate", "split", "delete"):
                with self.subTest(mode=mode, kind=kind, action=action):
                    current, found = scenario(mode, kind, action)
                    if action == "delete":
                        expected = "missing"
                    elif (action == "split" or (mode == "implicit" and action == "move")
                          or (mode == "explicit" and action == "duplicate")):
                        expected = "unresolved"
                    else:
                        expected = "ok"
                    self.assertEqual(found.state, expected)
                    if expected != "ok":
                        self.assertEqual(found.excerpt(current), "")
                        continue
                    wanted = original
                    if action == "revise":
                        wanted = wanted.replace("都是", "均为").replace("取下侧", "向下舍入")
                    if action == "extend":
                        if kind == "range":
                            wanted = wanted.replace("\n", "\n两侧都是候选值。\n", 1)
                        else:
                            wanted += "\n" + ("| 16777218 | 精确 |" if kind == "element"
                                              else "### 小结\n\n这里恰好是中点。")
                    self.assertEqual(found.excerpt(current), wanted)
                    if action in ("copy", "duplicate"):
                        self.assertEqual(found.start, current[:current.rindex(original)].count("\n"))

    def test_identical_snapshots_do_not_prove_identity(self):
        old, new = "前\nX\nX\n后", "前\nX\n后"
        anchor = Binding("ok", 2, 3)
        remove_first = Edit(2, 4, "")
        remove_target = Edit(4, 6, "")
        self.assertEqual(remove_first.apply(old), remove_target.apply(old))
        self.assertEqual(implicit(old, "range", anchor, new).state, "unresolved")
        self.assertEqual(implicit(old, "range", anchor, new, [remove_first]), Binding("ok", 1, 2))
        self.assertNotEqual(implicit(old, "range", anchor, new, [remove_target]).state, "ok")

    def test_whole_snapshot_and_traced_edits(self):
        old, original = example("implicit","range")
        pos = old.index("都是")
        updated = old.replace("都是", "恰好都是")
        edit = Edit(pos, pos, "恰好")
        self.assertEqual(implicit(old, "range", original, updated, [edit]), original)
        undo = Edit(pos, pos+2, "")
        self.assertEqual(implicit(old, "range", original, old, [edit, undo]), original)
        with self.assertRaises(ValueError):
            implicit(old, "range", original, updated, [undo])

    def test_lost_history_cannot_rebind_to_a_surviving_clone_or_punctuation(self):
        for kind in KINDS:
            old, second = scenario("implicit", kind, "copy")
            clone_only = example("implicit", kind)[0].replace("浮点数舍入","例子",1)
            self.assertEqual(implicit(old, kind, second, clone_only).state, "unresolved")
        text, span = example("implicit","range")
        new = text.replace(span.excerpt(text),"完全无关的新消息。")
        self.assertEqual(implicit(text, "range", span, new).state, "unresolved")

    def test_neighbouring_lines_are_outside(self):
        old = "前\n中\n后"
        current = "前\n新\n中\n外\n后"
        edits = [Edit(2, 2, "新\n"), Edit(5, 5, "\n外")]
        result = implicit(old, "range", Binding("ok",1,2), current, edits)
        self.assertEqual(result.excerpt(current), "中")
        for i, pasted, wanted in [(2, "前文\n重点：", "重点：中"), (3, "补充\n后文", "中补充")]:
            edit = Edit(i, i, pasted)
            new = edit.apply(old)
            result = implicit(old, "range", Binding("ok",1,2), new, [edit])
            self.assertEqual(result.excerpt(new), wanted)

    def test_explicit_markers_are_not_just_substrings(self):
        initial, binding = example("explicit","range")
        self.assertEqual(explicit(initial + f"\n~~~md\n{OPEN}\n{CLOSE}\n~~~", "range"), binding)
        self.assertEqual(explicit(initial.replace(CLOSE, ""), "range").state, "unresolved")
        self.assertEqual(explicit(initial.replace(OPEN, ""), "range").state, "unresolved")
        self.assertEqual(explicit(initial.replace(OPEN,"").replace(CLOSE,""), "range").state, "missing")

    def test_expansion_is_path_local(self):
        a = '[读 B](b.md#page "mc:embed")'
        b = '[读 A](a.md#page "mc:embed")'
        docs = {"a": Document("甲", "起点\n"+a+"\n"+a,1),
                "b": Document("乙", "另一段\n"+b,1)}
        self.assertEqual(expand(docs, "a"), "起点\n另一段\n〔循环引用：甲〕\n另一段\n〔循环引用：甲〕")
        docs["b"] = replace(docs["b"], text="终点")
        self.assertEqual(expand(docs, "a"), "起点\n终点\n终点")
        self.assertEqual(docs["a"].text, "起点\n"+a+"\n"+a)

    def test_nested_repetition_has_a_shared_preview_budget(self):
        docs = {str(i): Document(str(i), (f'[链接](p{i+1}.md#page "mc:embed")\n' * 8), 1)
                for i in range(6)}
        docs = {"p"+k:v for k,v in docs.items()}
        docs["p6"] = Document("底层", "叶", 1)
        result = expand(docs, "p0")
        self.assertIn("预览已截断", result)
        self.assertLessEqual(result.count("叶"), 64)


def crash(folder, name, key):
    real_replace = os.replace

    def interrupted(src, dest):
        real_replace(src, dest)
        os._exit(42)

    with workspace(Path(folder), fixtures) as store:
        lab = ReferenceLab(store)
        payload = command(store, name, action="revise") | {"requestId":key}
        with patch("storage.os.replace", interrupted):
            lab.save(payload)


class ReferenceLibraryTests(unittest.TestCase):
    def setUp(self):
        area = TemporaryDirectory()
        self.addCleanup(area.cleanup)
        self.root = Path(area.name)

    def test_reopen_after_file_publish_before_binding_commit(self):
        for mode in MODES:
            name = mode + "-range"
            key = str(uuid4())
            code = "from test_references import crash;import sys;crash(*sys.argv[1:])"
            worker = subprocess.run([sys.executable, "-B", "-c", code, str(self.root), name, key],
                                    cwd=Path(__file__).parent, timeout=15)
            self.assertEqual(worker.returncode, 42)
            with workspace(self.root, fixtures) as store:
                lab = ReferenceLab(store)
                saved = next(s for s in lab.list()["sources"] if s["id"] == name)
                self.assertEqual((saved["revision"], saved["start"]), (2, 5 if mode == "implicit" else 6))
                self.assertIn("均为", saved["excerpt"])
                replay = command(store, name, action="revise") | {"requestId":key}
                self.assertEqual(lab.save(replay), saved)

    def test_edit_source_and_readers_do_not_overwrite_each_other(self):
        with workspace(self.root, fixtures) as store:
            lab = ReferenceLab(store)
            name = "implicit-range"
            one, two = "precision-"+name, "round-"+name
            texts = [store.read(n)["text"] for n in (one,two)]
            store.save(one, dict(library=store.library, base=1, requestId=str(uuid4()), text="改本篇\n"+texts[0]))
            with store.session() as db:
                before = lab.snapshot(db)
            self.assertNotIn("改本篇", expand(before, two))
            self.assertIn("改本篇", expand(before, one))
            lab.save(command(store, name, action="revise"))
            with store.session() as db:
                after = lab.snapshot(db)
            for n in (one,two):
                self.assertEqual(before[n],after[n])
                self.assertIn("均为",expand(after,n))
                self.assertNotIn("均为",after[n].text)

    def test_restoring_one_copy_does_not_prove_original_identity(self):
        with workspace(self.root, fixtures) as store:
            lab = ReferenceLab(store)
            name = "explicit-range"
            clone = command(store, name, action="duplicate")
            with self.assertRaises(Confirmation) as impact:
                lab.save(clone)
            lab.save(clone | {"confirm":impact.exception.token})
            one, _ = example("explicit", "range")
            result = lab.save(command(store, name, base=2, text=one))
            self.assertEqual(result["state"],"unresolved")
            self.assertEqual(result["excerpt"],"")
            reset = lab.save(command(store,name,base=3,action="reset"))
            self.assertEqual(reset["state"], "ok")

    def test_deletion_rechecks_live_occurrences_and_preserves_assets(self):
        with workspace(self.root, fixtures) as store:
            lab = ReferenceLab(store)
            source = "explicit-section"
            reader = "round-"+source
            attachment = self.root / "assets/keep.png"
            attachment.write_bytes(b"unrelated")
            payload = command(store, source, action="delete")
            with self.assertRaises(Confirmation) as initial:
                lab.save(payload)
            self.assertEqual(len(initial.exception.affected), 2)
            old = store.read(reader)
            link = f'[再看]({source}.md#midpoint "mc:embed")'
            new = old["text"]+"\n"+link+"\n~~~md\n"+link+"\n~~~\n"
            store.save(reader, dict(library=store.library, base=1, requestId=str(uuid4()), text=new))
            with self.assertRaises(Confirmation) as changed:
                lab.save(payload | {"confirm":initial.exception.token})
            self.assertEqual(len(changed.exception.affected), 3)
            self.assertEqual(store.read(source)["revision"],1)
            result = lab.save(payload | {"confirm":changed.exception.token})
            self.assertEqual(result["state"],"missing")
            with store.session() as db:
                snapshot = lab.snapshot(db)
                self.assertEqual(len(backlinks(snapshot,source)),3)
                self.assertEqual(expand(snapshot,reader).count("〔引用失效〕"),2)
            self.assertEqual(store.read(reader)["text"],new)
            self.assertEqual(attachment.read_bytes(),b"unrelated")

    def test_stale_or_reused_command_cannot_publish(self):
        with workspace(self.root, fixtures) as store:
            lab = ReferenceLab(store)
            payload = command(store,"implicit-range",action="prepend")
            result = lab.save(payload)
            self.assertEqual(lab.save(payload),result)
            for invalid in (payload | {"action":"delete"}, payload | {"requestId":str(uuid4())}):
                with self.assertRaises(Problem) as caught:
                    lab.save(invalid)
                self.assertEqual(caught.exception.status,409)
