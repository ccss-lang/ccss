#!/usr/bin/env python3
"""CONTRIBUTING.md's contract line 6: the memory of a long session, how much the language server
and the dev daemon grow per edit.

Each binary is driven as its client drives it, over a copy of the corpus in `src/` of a folder of
its own, with `--config` (a `ccss.json`), if given, beside it, as hmr-check lays the app out:
- `--what lsp`: `ccss --lsp` rooted at the copy, with `--file` open, as an editor runs it. Each edit
  sends the file's whole new text (`textDocument/didChange`, as on a keystroke), then a hover on
  the class the edits change, whose answer shows that class's body as the server read it.
- `--what daemon`: `ccss --daemon --dev --src-dir <copy>`, as the plugin runs it in dev. Each edit
  writes the file's new text and asks for the build of every file, as a save does.

`--generated` is what the Vite plugin wrote for a generator that `--config` names
(`node_modules/.cache/vite-plugin-ccss/generated` of an app: Tailwind's sheets and its list of names),
copied beside the corpus, so the language server has it loaded. The class then composes `p-4`, which the
sheet has to have, and each lsp edit asks for a completion there too, whose answer has to hold `p-10`.

The edit is the file's text with a class appended whose padding is the edit's number and which
injects `color`, so each edit is a new text that lowers a new value and mints a theme variable.
With `--edit value` the class is always `.memory-check`, so no class is added or removed after the
first, and only the edited file is lowered again; with `--edit class` it's `.memory-check-0` and
`.memory-check-1` in turn, a class renamed at each edit, which lowers every file again (the set
of the project's class names changed). An edit is counted only
when it was read: the hover's answer shows its padding (lsp), or the edited file's job answers OK,
its output written, with every other job OK or SKIP (daemon). Anything else stops the run: exit 3,
since a server that skipped its edits would look as if it kept no memory.

After `--warmup` edits, the resident memory of the process (VmRSS, with RssAnon apart) is read
every `--every` edits. The growth per edit is the slope of the readings against the edits, fitted
by least squares, so one reading high or low moves it little. Required: at most `--target` bytes
per edit, and a resident memory no greater than `--ceiling` MB at every reading. Beside it, not required: the median time of an edit's answer (from the edit's send or
write to its answer) over the first and the last `--every` edits, so a server that slows as it
grows shows it. A server that keeps every text it's sent
grows by about the file's size per edit; one that keeps one text per file grows by 0, less what
the allocator holds back, which is the floor.

`--self-test stale` sends every edit the first edit's text, which the server passes over as
unchanged: a run that must stop unmeasured (exit 3), since none of its edits is read.

Machine, kernel, CPU, the harness's commit, each binary's sha256, the date and every reading go to
`--out` (JSON).

usage: python3 -I tools/memory-check.py --src <corpus> --file <path in it> --bin label=<binary>
       [--bin ...] [--what lsp|daemon] [--edit value|class] [--edits 10000] [--warmup 200] [--every 100] [--target 100] [--ceiling 64]
       [--config ccss.json] [--generated <folder>] [--out out/memory.json] [--self-test stale]
"""
import argparse
import hashlib
import statistics
import json
import os
import platform
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import time

p = argparse.ArgumentParser()
p.add_argument("--src", required=True)
p.add_argument("--file", required=True)
p.add_argument("--config")
p.add_argument("--generated")
p.add_argument("--bin", action="append", required=True, help="label=path")
p.add_argument("--what", choices=["lsp", "daemon"], default="lsp")
p.add_argument("--edit", choices=["value", "class"], default="value")
p.add_argument("--edits", type=int, default=10000,
               help="fewer can't tell: resident memory moves in steps of up to 1.5 MB as the allocator "
                    "takes and returns memory, 780 B an edit over 2,000 edits")
p.add_argument("--warmup", type=int, default=200)
p.add_argument("--every", type=int, default=100)
p.add_argument("--target", type=float, default=100)
p.add_argument("--ceiling", type=float, default=64, help="MB")
p.add_argument("--out")
p.add_argument("--self-test", choices=["stale"])
a = p.parse_args()


class Invalid(Exception):
    """A run that can't be measured: exit 3."""


def memory(pid):
    """VmRSS and RssAnon of `pid`, in bytes."""
    fields = {}
    with open(f"/proc/{pid}/status") as f:
        for line in f:
            key, _, value = line.partition(":")
            if key in ("VmRSS", "RssAnon"):
                fields[key] = int(value.split()[0]) * 1024
    return fields["VmRSS"], fields["RssAnon"]


def text(base, i):
    name = "memory-check" if a.edit == "value" else f"memory-check-{i % 2}"
    compose = "  @compose { p-4; }\n" if a.generated else ""
    return base + f"\n.{name} {{\n{compose}  padding: {i}px;\n  @inject {{ color; }}\n}}\n"


def slope(readings, key):
    """The least-squares slope of `key` against the edits, in bytes per edit."""
    xs = [r["edits"] for r in readings]
    ys = [r[key] for r in readings]
    mx, my = sum(xs) / len(xs), sum(ys) / len(ys)
    return sum((x - mx) * (y - my) for x, y in zip(xs, ys)) / sum((x - mx) ** 2 for x in xs)


def class_position(body):
    """The 0-based line and character of the `.memory-check` class's name in `body`."""
    line = body[: body.rindex(".memory-check")].count("\n")
    return line, 1


class Lsp:
    def __init__(self, binary, root, path, base):
        self.proc = subprocess.Popen([binary, "--lsp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.answers = queue.Queue()
        threading.Thread(target=self.read, daemon=True).start()
        self.uri = "file://" + path
        self.send({"jsonrpc": "2.0", "id": 0, "method": "initialize",
                   "params": {"rootUri": "file://" + root, "capabilities": {}}})
        self.answer(0)
        self.send({"jsonrpc": "2.0", "method": "initialized", "params": {}})
        self.send({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {
            "uri": self.uri, "languageId": "ccss", "version": 0, "text": base}}})

    def send(self, message):
        body = json.dumps(message).encode()
        self.proc.stdin.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        self.proc.stdin.flush()

    def read(self):
        out = self.proc.stdout
        while True:
            length = 0
            while True:
                header = out.readline()
                if not header:
                    return
                header = header.strip()
                if not header:
                    break
                if header.startswith(b"Content-Length:"):
                    length = int(header.split()[1])
            message = json.loads(out.read(length))
            if "id" in message and "method" not in message:
                self.answers.put(message)

    def answer(self, wanted):
        while True:
            message = self.answers.get(timeout=30)
            if message["id"] == wanted:
                return message

    def edit(self, i, body):
        self.send({"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {
            "textDocument": {"uri": self.uri, "version": i + 1}, "contentChanges": [{"text": body}]}})
        line, character = class_position(body)
        self.send({"jsonrpc": "2.0", "id": i + 1, "method": "textDocument/hover", "params": {
            "textDocument": {"uri": self.uri}, "position": {"line": line, "character": character}}})
        shown = json.dumps(self.answer(i + 1).get("result"))
        if f"padding: {i}px" not in shown:
            raise Invalid(f"edit {i}: the hover doesn't show its padding: {shown[:200]}")
        if not a.generated:
            return
        before = body[: body.rindex("@compose { p-") + len("@compose { p-")]
        line = before.count("\n")
        self.send({"jsonrpc": "2.0", "id": -i - 1, "method": "textDocument/completion", "params": {
            "textDocument": {"uri": self.uri},
            "position": {"line": line, "character": len(before) - before.rindex("\n") - 1}}})
        items = self.answer(-i - 1)["result"]["items"]
        if not any(item["label"] == "p-10" for item in items):
            raise Invalid(f"edit {i}: the completion of `p-` has no `p-10` among its {len(items)}")

    def close(self):
        self.proc.stdin.close()
        self.proc.wait(10)


class Daemon:
    def __init__(self, binary, root, path, base):
        self.out = tempfile.mkdtemp(prefix="memory-check-out-")
        self.path = path
        self.jobs = sorted(
            os.path.join(d, f) for d, _, fs in os.walk(root) for f in fs if f.endswith(".ccss"))
        self.proc = subprocess.Popen(
            [binary, "--daemon", "--dev", "--src-dir", root,
             "--manifest-out", os.path.join(self.out, "themes.json")],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.request(None)

    def request(self, edited):
        for job in self.jobs:
            self.proc.stdin.write(f"{job}\t{self.out}\n")
        self.proc.stdin.write("END\n")
        self.proc.stdin.flush()
        answers = {}
        while True:
            line = self.proc.stdout.readline()
            if not line:
                raise Invalid("the daemon exited")
            line = line.rstrip("\n")
            if line == "DONE":
                break
            status, _, rest = line.partition("\t")
            if status in ("OK", "SKIP", "ERR"):
                answers[rest.split("\t")[0]] = (status, rest)
        bad = [(f, s) for f, (s, _) in answers.items() if s == "ERR"]
        if bad or len(answers) != len(self.jobs):
            raise Invalid(f"{len(answers)} answers for {len(self.jobs)} jobs; errors: {bad[:3]}")
        if edited is not None and answers[self.path][0] != "OK":
            raise Invalid(f"edit {edited}: the edited file's job answered {answers[self.path][0]}")

    def edit(self, i, body):
        with open(self.path, "w") as f:
            f.write(body)
        self.request(i)

    def close(self):
        self.proc.stdin.write("QUIT\n")
        self.proc.stdin.close()
        self.proc.wait(10)
        shutil.rmtree(self.out, ignore_errors=True)


def run(label, binary):
    copy = tempfile.mkdtemp(prefix="memory-check-src-")
    root = os.path.join(copy, "src")
    shutil.copytree(a.src, root)
    if a.config:
        shutil.copyfile(a.config, os.path.join(copy, "ccss.json"))
    if a.generated:
        cache = os.path.join(copy, "node_modules/.cache/vite-plugin-ccss/generated")
        shutil.copytree(a.generated, cache)
    path = os.path.join(root, a.file)
    base = open(path).read()
    client = (Lsp if a.what == "lsp" else Daemon)(binary, root, path, base)
    pid = client.proc.pid
    readings = []
    times = []
    started = time.time()
    try:
        for i in range(a.warmup + a.edits + 1):
            t = time.perf_counter()
            client.edit(i, text(base, 0 if a.self_test == "stale" else i))
            times.append((time.perf_counter() - t) * 1000)
            done = i - a.warmup
            if done >= 0 and done % a.every == 0:
                rss, anon = memory(pid)
                window = times[-a.every:]
                readings.append({"edits": done, "rss": rss, "anon": anon,
                                 "answer_ms": statistics.median(window)})
    finally:
        client.close()
        shutil.rmtree(copy, ignore_errors=True)
    per_edit = slope(readings, "rss")
    anon_per_edit = slope(readings, "anon")
    return {
        "label": label,
        "binary": binary,
        "sha256": hashlib.sha256(open(binary, "rb").read()).hexdigest(),
        "file_bytes": len(text(base, 0).encode()),
        "seconds": round(time.time() - started, 1),
        "per_edit": per_edit,
        "rss_band": [min(r["rss"] for r in readings), max(r["rss"] for r in readings)],
        "answer_ms": [readings[1]["answer_ms"], readings[-1]["answer_ms"]],
        "anon_per_edit": anon_per_edit,
        "growth_met": per_edit <= a.target,
        "ceiling_met": max(r["rss"] for r in readings) <= a.ceiling * 2**20,
        "readings": readings,
    }


def commit():
    here = os.path.dirname(os.path.abspath(__file__))
    try:
        head = subprocess.run(["git", "-C", here, "rev-parse", "--short", "HEAD"],
                              capture_output=True, text=True).stdout.strip()
        dirty = subprocess.run(["git", "-C", here, "status", "--porcelain", "--", "."],
                               capture_output=True, text=True).stdout.strip()
        return head + (" + uncommitted" if dirty else "")
    except OSError:
        return "unknown"


cpu = next((l.split(":", 1)[1].strip() for l in open("/proc/cpuinfo") if l.startswith("model name")), "")
record = {
    "harness": "memory-check", "commit": commit(), "date": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    "machine": platform.node(), "kernel": platform.release(), "cpu": cpu, "what": a.what,
    "src": a.src, "file": a.file, "edit": a.edit, "edits": a.edits, "warmup": a.warmup, "every": a.every,
    "target": a.target, "ceiling_mb": a.ceiling, "runs": [],
}
print(f"memory-check {record['date']} {record['machine']} ({cpu}, {record['kernel']}), harness at "
      f"{record['commit']}; {a.what}, {a.edit} edits of {a.file}, {a.edits} after {a.warmup}")
code = 0
try:
    for spec in a.bin:
        label, _, binary = spec.partition("=")
        r = run(label, binary)
        record["runs"].append(r)
        r["met"] = r["growth_met"] and r["ceiling_met"]
        said = {True: "met", False: "MISSED"}
        low, high = (x // 1024 for x in r["rss_band"])
        early, late = r["answer_ms"]
        print(f"  {label}: {r['per_edit']:.0f} B per edit (anon {r['anon_per_edit']:.0f}; required "
              f"<= {a.target:.0f}, file {r['file_bytes']} B): {said[r['growth_met']]}; RSS "
              f"{low}-{high} KB (required <= {a.ceiling:.0f} MB): {said[r['ceiling_met']]}; answer "
              f"median {early:.1f} ms in the first {a.every} edits, {late:.1f} in the last "
              f"({r['seconds']} s)", flush=True)
        if not r["met"]:
            code = 1
except Invalid as e:
    print(f"  not measured: {e}", file=sys.stderr)
    record["invalid"] = str(e)
    code = 3
if a.out:
    os.makedirs(os.path.dirname(os.path.abspath(a.out)), exist_ok=True)
    with open(a.out, "w") as f:
        json.dump(record, f, indent=1)
sys.exit(code)
