"""Local reading and editing prototype. Run python app.py [--workspace DIRECTORY]."""

import argparse
import os
from pathlib import Path
import subprocess
import sys
import tkinter as tk
from tkinter import messagebox, ttk
from tkinter.scrolledtext import ScrolledText

from workspace import Workspace, WorkspaceError, parts


PAPER = "#fffefa"
INK = "#26352e"
LEAF = "#275b46"
MUTED = "#506457"
FONT = ("Microsoft YaHei UI", 11)
SAVE_ERRORS = (OSError, UnicodeError, WorkspaceError)


def open_markdown(path):
    if sys.platform == "win32":
        os.startfile(path, "open")
    else:
        command = "open" if sys.platform == "darwin" else "xdg-open"
        subprocess.Popen([command, str(path)])


class Reader:
    def __init__(self, root, workspace):
        self.root = root
        self.workspace = workspace
        self.active = "ties-to-even"
        self.docs = {}
        self.keys = []
        self.inline_buttons = []
        root.title("知识云图 · 共享算例")
        root.geometry("900x540")
        root.minsize(560, 350)
        root.configure(background=PAPER)
        root.columnconfigure(1, weight=1)
        root.rowconfigure(1, weight=1)
        style = ttk.Style(root)
        style.theme_use("clam")
        style.configure("TButton", font=FONT)
        style.configure("Primary.TButton", foreground="white", background=LEAF)
        style.map("Primary.TButton", background=[("active", "#356e55")])
        tk.Label(root, text="知识云图  /  共享算例", font=(FONT[0], 16, "bold"),
                 background=LEAF, foreground="white", anchor="w", padx=18, pady=10
                 ).grid(row=0, column=0, columnspan=2, sticky="ew")

        side = tk.Frame(root, background="#eef2e9", padx=10, pady=12)
        side.grid(row=1, column=0, sticky="nsew")
        tk.Label(side, text="样例笔记", font=FONT, background="#eef2e9",
                 foreground=MUTED).pack(anchor="w", padx=3)
        self.listing = tk.Listbox(side, width=15, height=6, font=FONT, activestyle="none",
                                  borderwidth=0, background="#eef2e9", foreground=INK,
                                  selectbackground="#cce0cf", selectforeground=INK, exportselection=False)
        self.listing.pack(fill="both", expand=True, pady=6)
        self.listing.bind("<<ListboxSelect>>", self.select)
        ttk.Button(side, text="重新读取", command=self.refresh).pack(anchor="w")

        main = tk.Frame(root, background=PAPER, padx=16, pady=10)
        main.grid(row=1, column=1, sticky="nsew")
        main.columnconfigure(0, weight=1)
        main.rowconfigure(1, weight=1)
        self.heading = tk.StringVar()
        tk.Label(main, textvariable=self.heading, background=PAPER, foreground=INK,
                 anchor="w", font=(FONT[0], 17, "bold")).grid(row=0, column=0, sticky="ew")
        self.open_note = ttk.Button(main, text="用默认编辑器打开本篇", style="Primary.TButton",
                                    command=lambda: self.open_source(self.active, "note"))
        self.open_note.grid(row=0, column=1, sticky="e")
        self.content = ScrolledText(main, font=FONT, background=PAPER, foreground=INK,
                                    wrap="char", padx=7, pady=9, borderwidth=0, highlightthickness=0)
        self.content.grid(row=1, column=0, columnspan=2, sticky="nsew", pady=(8, 0))
        self.content.tag_configure("section", foreground=LEAF, font=(FONT[0], 12, "bold"),
                                   spacing1=6, spacing3=4)
        self.content.tag_configure("warn", foreground="#904620")
        self.content.tag_configure("body", spacing3=5)
        self.status = tk.StringVar()
        tk.Label(root, textvariable=self.status, font=(FONT[0], 9), background="#eef2e9",
                 foreground=MUTED, anchor="w", padx=12).grid(row=2, column=0, columnspan=2, sticky="ew")
        self.refresh()
        root.bind("<FocusIn>", self.on_focus)

    def on_focus(self, event):
        if event.widget is self.root:
            self.root.after_idle(self.refresh)

    def refresh(self):
        try:
            docs = self.workspace.scan()
        except SAVE_ERRORS as exc:
            self.status.set(str(exc))
            return
        if docs == self.docs and self.heading.get():
            self.status.set(str(self.workspace.root))
            return
        old_key = self.active
        old_scroll = self.content.yview()[0]
        self.docs = docs
        self.keys = [k for k, group in self.docs.items() if any(d.kind == "note" for d in group)]
        self.listing.delete(0, "end")
        for key in self.keys:
            self.listing.insert("end", next(d.title for d in self.docs[key] if d.kind == "note"))
        if self.active not in self.keys:
            self.active = self.keys[0] if self.keys else None
        if self.active:
            self.listing.selection_set(self.keys.index(self.active))
        self.render()
        if self.active == old_key:
            self.content.yview_moveto(old_scroll)
        self.status.set(str(self.workspace.root))

    def select(self, _event):
        selected = self.listing.curselection()
        if selected:
            self.active = self.keys[selected[0]]
            self.render()
            self.status.set(str(self.workspace.root))

    def open_source(self, key, kind):
        try:
            docs = self.workspace.scan()
            doc = self.workspace.resolve(docs, key, kind)
            if kind == "note":
                revised = self.workspace.linked_body(doc, docs)
                if revised != doc.body:
                    repair = messagebox.askyesnocancel(
                        "更新共享算例的链接？",
                        "发现旧式引用或已移动的算例。\n选择“是”更新本篇链接并打开，"
                        "选择“否”直接打开原文。", parent=self.root)
                    if repair is None:
                        return
                    # The note or example may move while the dialog is open.
                    docs = self.workspace.scan()
                    current = self.workspace.resolve(docs, key, kind)
                    if repair:
                        if current.raw != doc.raw:
                            raise WorkspaceError("笔记在确认期间已变化，请重新打开并核对链接。")
                        self.workspace.save(current, current.title,
                                            self.workspace.linked_body(current, docs))
                    doc = current
            open_markdown(doc.path)
        except SAVE_ERRORS as exc:
            self.status.set(f"打开失败：{exc}")

    def render(self):
        view = self.content
        view.configure(state="normal")
        for button in self.inline_buttons:
            button.destroy()
        self.inline_buttons.clear()
        view.delete("1.0", "end")
        self.open_note.configure(state="disabled")
        self.heading.set("样例笔记")
        try:
            if not self.active:
                raise WorkspaceError("样例库中没有带笔记标识的 Markdown 文件。")
            note = self.workspace.resolve(self.docs, self.active, "note")
            self.heading.set(note.title)
            self.open_note.configure(state="normal")
            for kind, value in parts(note.body):
                if kind == "text":
                    if value.strip():
                        view.insert("end", value.strip() + "\n\n", "body")
                else:
                    self.render_example(value)
        except WorkspaceError as exc:
            view.insert("end", str(exc), "warn")
        view.configure(state="disabled")
        view.yview_moveto(0)

    def render_example(self, key):
        try:
            example = self.workspace.resolve(self.docs, key, "example")
        except WorkspaceError as exc:
            self.content.insert("end", str(exc) + "\n\n", "warn")
            return
        self.content.insert("end", "共享算例 · " + example.title + "\n", "section")
        self.content.insert("end", example.body.strip() + "\n", "body")
        button = ttk.Button(self.content, text="打开共享算例",
                            command=lambda: self.open_source(key, "example"))
        self.inline_buttons.append(button)
        self.content.window_create("end", window=button)
        self.content.insert("end", "\n\n")


def main():
    parser = argparse.ArgumentParser(description="阅读并编辑两篇共用算例的 Markdown 笔记")
    parser.add_argument("--workspace", type=Path, default=Path(__file__).resolve().parent / "examples")
    args = parser.parse_args()
    try:
        workspace = Workspace(args.workspace)
    except WorkspaceError as exc:
        parser.error(str(exc))
    root = tk.Tk()
    Reader(root, workspace)
    root.mainloop()


if __name__ == "__main__":
    main()
