"""Local reading and editing prototype. Run python app.py [--workspace DIRECTORY]."""

import argparse
from pathlib import Path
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


class Editor(tk.Toplevel):
    def __init__(self, reader, document):
        super().__init__(reader.root)
        self.reader = reader
        self.document = document
        self.title("编辑共享算例" if document.kind == "example" else "编辑本篇")
        self.transient(reader.root)
        self.geometry("680x420")
        self.minsize(400, 300)
        self.columnconfigure(0, weight=1)
        self.rowconfigure(2, weight=1)
        hint = ("修改这份算例会更新所有引用它的笔记。"
                if document.kind == "example" else "这里编辑本篇正文。单独一行的 ![[标识]] 表示在该位置引用共享算例。")
        ttk.Label(self, text=hint, wraplength=360).grid(
            row=0, column=0, sticky="w", padx=16, pady=(12, 4))
        self.name = ttk.Entry(self, font=FONT)
        self.name.insert(0, document.title)
        self.name.grid(row=1, column=0, sticky="ew", padx=16, pady=5)
        self.text = ScrolledText(self, font=FONT, wrap="word", undo=True, padx=10, pady=8)
        self.text.insert("1.0", document.body)
        self.text.grid(row=2, column=0, sticky="nsew", padx=16, pady=4)
        bar = ttk.Frame(self, padding=(16, 8))
        bar.grid(row=3, column=0, sticky="ew")
        self.save_button = ttk.Button(bar, text="保存", style="Primary.TButton", command=self.save)
        self.save_button.pack(side="right")
        ttk.Button(bar, text="取消", command=self.close).pack(side="right", padx=6)
        self.error = tk.StringVar()
        ttk.Label(self, textvariable=self.error, foreground="#904620", wraplength=360).grid(
            row=4, column=0, sticky="w", padx=16, pady=(0, 8))
        self.protocol("WM_DELETE_WINDOW", self.close)
        self.bind("<Escape>", lambda _: self.close())
        self.bind("<Control-s>", lambda _: self.save())
        self.grab_set()
        self.text.focus_set()

    def current_body(self):
        return self.text.get("1.0", "end-1c")

    def close(self):
        changed = self.name.get() != self.document.title or self.current_body() != self.document.body
        if changed and not messagebox.askyesno("未保存的修改", "放弃本次修改？", parent=self):
            return
        self.destroy()

    def save(self):
        try:
            self.reader.workspace.save(self.document, self.name.get(), self.current_body())
        except SAVE_ERRORS as exc:
            self.error.set(str(exc))
            return
        shared = self.document.kind == "example"
        self.destroy()
        self.reader.refresh("共享算例已保存。" if shared else "本篇笔记已保存。")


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
        self.edit_note = ttk.Button(main, text="编辑本篇", command=self.edit_current)
        self.edit_note.grid(row=0, column=1, sticky="e")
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

    def refresh(self, feedback=""):
        try:
            self.docs = self.workspace.scan()
        except SAVE_ERRORS as exc:
            self.docs = {}
            feedback = str(exc)
        self.keys = [k for k, group in self.docs.items() if any(d.kind == "note" for d in group)]
        self.listing.delete(0, "end")
        for key in self.keys:
            self.listing.insert("end", next(d.title for d in self.docs[key] if d.kind == "note"))
        if self.active not in self.keys:
            self.active = self.keys[0] if self.keys else None
        if self.active:
            self.listing.selection_set(self.keys.index(self.active))
        self.render()
        self.status.set(feedback or str(self.workspace.root))

    def select(self, _event):
        selected = self.listing.curselection()
        if selected:
            self.active = self.keys[selected[0]]
            self.render()
            self.status.set(str(self.workspace.root))

    def edit_current(self):
        Editor(self, self.workspace.resolve(self.docs, self.active, "note"))

    def render(self):
        view = self.content
        view.configure(state="normal")
        for button in self.inline_buttons:
            button.destroy()
        self.inline_buttons.clear()
        view.delete("1.0", "end")
        self.edit_note.configure(state="disabled")
        self.heading.set("样例笔记")
        try:
            if not self.active:
                raise WorkspaceError("样例库中没有带笔记标识的 Markdown 文件。")
            note = self.workspace.resolve(self.docs, self.active, "note")
            self.heading.set(note.title)
            self.edit_note.configure(state="normal")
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
        button = ttk.Button(self.content, text="编辑共享算例", command=lambda: Editor(self, example))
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
