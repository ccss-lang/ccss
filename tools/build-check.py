#!/usr/bin/env python3
"""CONTRIBUTING.md's contract line 4: production `--build` of a corpus within 100 ms median.

Each binary runs the build as the Vite plugin runs it: `--build --src-dir <src> --manifest-out
<dir>/themes.json`, one `<file>\\t<out dir>` job per .ccss file on stdin, with `--sheet-out` in
production and `--dev` in dev. The output folder is kept between runs, as the plugin's cache is,
so a run after the first writes only what changed (nothing). Binaries are interleaved, two
warm-up rounds first; the wall time of each run is kept from the call to the exit.

A build is checked before it's timed, so a build that compiles nothing can't pass for a fast
one (it did: job paths relative to another folder, every job answered OK with empty outputs).
Each binary first builds the plugin's way into its output folder: its outputs, hashed, are the
reference. Then the outputs are cleared and the shape under test builds there: every job must
answer OK or SKIP in every run, and after the warm-ups and after the last run the outputs must
be the reference's, file for file (every job's `.ts` there and not empty). A build unlike its
reference exits 3, and isn't timed further. `--shape` gives the jobs as the plugin does
(absolute paths) or relative to the corpus, run from it (`relative-inside`) or from elsewhere
(`relative-outside`, which doesn't build the corpus: a known-bad shape); `--self-test missing`
adds a job for a file that doesn't exist, which must fail the check too. `--same` asks more: every
binary's build must equal the first binary's, file for file by sha256, or it exits 3 untimed, as a
change that mustn't change the output (a speed-up) has to show. Each file is hashed with its build's
folder written `<out>`: production's `.sheets.json` name the sheets by absolute path.

`--jobs one` hands the build one file (the first, or `--file`), as a build that skips the
whole-tree rebuild would. `--what theme-sync` times `--theme-sync` (needs `--config`) on a copy of
the corpus, since it rewrites theme files; `--what exec` times the process alone (`--format-stdin`
on empty input). `--gap` idles before each run, as saves come apart.

Machine, kernel, CPU, governor, load, the thermal zones and cooling devices at the start and end,
cpu0's time at each frequency over the run (a small board throttles when hot), every binary's
sha256 and the raw samples go to `--out` (JSON).

usage: python3 -I tools/build-check.py --src <corpus> --bin label=<binary> [--bin ...]
       [--mode prod|dev] [--jobs all|one] [--file <rel path>] [--what build|theme-sync|exec]
       [--config ccss.json] [--runs 30] [--target 100] [--busy] [--out out/build.json]
       [--shape plugin|relative-inside|relative-outside] [--self-test missing] [--gap <ms idle between runs>]
       [--same]
"""
import argparse
import hashlib
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

p = argparse.ArgumentParser()
p.add_argument("--src", required=True)
p.add_argument("--bin", action="append", required=True, help="label=path")
p.add_argument("--mode", choices=["prod", "dev"], default="prod")
p.add_argument("--jobs", choices=["all", "one"], default="all")
p.add_argument("--file")
p.add_argument("--what", choices=["build", "theme-sync", "exec"], default="build")
p.add_argument("--config")
p.add_argument("--runs", type=int, default=30)
p.add_argument("--target", type=float, default=100)
p.add_argument("--busy", action="store_true")
p.add_argument("--out")
p.add_argument("--shape", choices=["plugin", "relative-inside", "relative-outside"], default="plugin")
p.add_argument("--self-test", choices=["missing"])
# idle before each run, ms, as saves come apart (on an x86_64 laptop, a Ryzen 7 5700U, 300 and
# 1000 ms changed no median)
p.add_argument("--gap", type=float, default=0)
# every binary's outputs must equal the first's, file for file (a change that mustn't change them)
p.add_argument("--same", action="store_true")
a = p.parse_args()
if a.same and a.what != "build":
    sys.exit("build-check: --same compares builds' outputs: --what build only")

src = os.path.abspath(a.src)
bins = [(l, os.path.abspath(b)) for l, b in (x.split("=", 1) for x in a.bin)]
files = sorted(os.path.relpath(os.path.join(d, f), src) for d, _, fs in os.walk(src) for f in fs if f.endswith(".ccss"))
if a.jobs == "one":
    files = [a.file or files[0]]
work = tempfile.mkdtemp(prefix="build-check-")
MISSING = "build-check-no-such-file.ccss"


def sha256(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def read(path, default=""):
    try:
        with open(path) as f:
            return f.read().strip()
    except OSError:
        return default


def cpu():
    info = read("/proc/cpuinfo")
    for key in ("model name", "Model"):
        for line in info.splitlines():
            if line.startswith(key):
                return line.split(":", 1)[1].strip()
    try:
        out = subprocess.run(["lscpu"], capture_output=True, text=True).stdout
        for line in out.splitlines():
            if line.startswith("Model name"):
                return line.split(":", 1)[1].strip()
    except OSError:
        pass
    return platform.machine()


def thermal():
    """Every thermal zone's temperature, °C (a small board throttles when hot)."""
    base = "/sys/class/thermal"
    zones = sorted(z for z in os.listdir(base) if z.startswith("thermal_zone")) if os.path.isdir(base) else []
    return {read(f"/sys/class/thermal/{z}/type", z): int(read(f"/sys/class/thermal/{z}/temp", "0") or 0) / 1000 for z in zones}


def freqs():
    """Each core's current frequency, kHz."""
    return [read(f"/sys/devices/system/cpu/cpu{i}/cpufreq/scaling_cur_freq", "?") for i in range(os.cpu_count())]


def time_in_state():
    """cpu0's time at each frequency so far, ms (cpufreq stats; empty where the kernel has none)."""
    out = {}
    for line in read("/sys/devices/system/cpu/cpu0/cpufreq/stats/time_in_state").splitlines():
        khz, t = line.split()
        out[khz] = int(t) * 10  # in 10 ms units
    return out


def cooling():
    """Each cooling device's state: above 0, it's throttling."""
    base = "/sys/class/thermal"
    devs = sorted(d for d in os.listdir(base) if d.startswith("cooling_device")) if os.path.isdir(base) else []
    return {read(f"{base}/{d}/type", d): read(f"{base}/{d}/cur_state", "?") for d in devs}


at_start = {"thermal": thermal(), "cur_khz": freqs(), "time_in_state": time_in_state(), "cooling": cooling()}


def command(label, b):
    """The command and its stdin for one run of one binary, its outputs in its own folder."""
    out = os.path.join(work, label)
    if a.what == "exec":
        return [b, "--format-stdin"], "", src
    if a.what == "theme-sync":
        if not a.config:
            sys.exit("build-check: --what theme-sync needs --config")
        # theme sync rewrites theme files: on a copy, never the corpus
        copy = os.path.join(work, "src-" + label)
        if not os.path.isdir(copy):
            shutil.copytree(src, copy)
        return [b, "--theme-sync", "--src-dir", copy, "--config", os.path.abspath(a.config)], None, src
    return build_command(b, out, a.shape)


def job_files():
    return files + ([MISSING] if a.self_test == "missing" else [])


def job_path(f, shape):
    """A job's input as `shape` spells it: absolute as the plugin does, or relative to the corpus."""
    return os.path.join(src, f) if shape == "plugin" else f


def build_command(b, out, shape):
    """The build as `shape` gives it: its args, its stdin and the folder it runs in."""
    for f in job_files():
        os.makedirs(os.path.join(out, os.path.dirname(f)), exist_ok=True)
    jobs = "".join(f"{job_path(f, shape)}\t{os.path.join(out, os.path.dirname(f))}\n" for f in job_files())
    if shape == "plugin":
        src_dir, cwd = src, src
    else:  # relative to the corpus: run from it, or from elsewhere
        src_dir, cwd = (".", src) if shape == "relative-inside" else (src, os.getcwd())
    args = [b, "--build"] + (["--dev"] if a.mode == "dev" else []) + ["--src-dir", src_dir, "--manifest-out", os.path.join(out, "themes.json")]
    if a.mode == "prod":
        args += ["--sheet-out", os.path.join(out, "sheet")]
    return args, jobs, cwd


def hashes(out):
    """Every file under a build's output folder, by its path there: the sha256 of its bytes with the
    folder's own path written `<out>`. Production's `.sheets.json` name the sheets by absolute path,
    so two binaries' builds, each in its own folder, compare only so."""
    marks = sorted({os.path.realpath(out).encode(), os.path.abspath(out).encode()}, key=len, reverse=True)

    def digest(path):
        with open(path, "rb") as f:
            b = f.read()
        for m in marks:
            b = b.replace(m, b"<out>")
        return hashlib.sha256(b).hexdigest()

    return {os.path.relpath(os.path.join(d, f), out): digest(os.path.join(d, f)) for d, _, fs in os.walk(out) for f in fs}


class Invalid(Exception):
    pass


def check_answers(label, r, shape):
    """Every job answered OK or SKIP, under the path it was sent as."""
    got = {}
    for line in r.stdout.splitlines():
        parts = line.split("\t")
        if len(parts) >= 2 and parts[0] in ("OK", "SKIP", "ERR"):
            got[parts[1]] = parts[0]
    bad = [(f, got.get(job_path(f, shape), "no answer")) for f in job_files() if got.get(job_path(f, shape)) not in ("OK", "SKIP")]
    if bad:
        raise Invalid(f"{label}: {len(bad)} jobs didn't answer OK or SKIP, e.g. {bad[:3]}")


references = {}


def reference(label, b):
    """The binary's build made the plugin's way, in the folder the timed shape will use: its outputs."""
    out = os.path.join(work, label)
    shutil.rmtree(out, ignore_errors=True)
    keep = a.self_test
    a.self_test = None  # the reference is the corpus as the plugin builds it
    try:
        args, stdin, cwd = build_command(b, out, "plugin")
        r = subprocess.run(args, input=stdin, capture_output=True, text=True, cwd=cwd)
        if r.returncode:
            sys.exit(f"build-check: {label}'s reference build failed ({r.returncode}): {r.stdout[:300]} {r.stderr[:300]}")
        check_answers(label + " (reference)", r, "plugin")
    finally:
        a.self_test = keep
    h = hashes(out)
    empty = [f for f in files if os.path.getsize(os.path.join(out, os.path.dirname(f), os.path.basename(f)[: -len(".ccss")] + ".ts")) == 0]
    if empty:
        raise Invalid(f"{label} (reference): {len(empty)} jobs' .ts empty, e.g. {empty[:3]}")
    shutil.rmtree(out)
    references[label] = h
    return h


COMPOUND = ("d.ts", "utilities.css", "sheets.json", "names.json", "layers.css")


def by_kind(fs):
    """Files counted by kind: a compound ending (`d.ts`, `utilities.css`, `sheets.json`, ...), else
    the last extension (`ts`, `css` for the shared sheets, `json` for the manifest)."""
    n = {}
    for f in fs:
        b = os.path.basename(f)
        k = next((c for c in COMPOUND if b.endswith("." + c)), b.rsplit(".", 1)[-1] if "." in b else b)
        n[k] = n.get(k, 0) + 1
    return dict(sorted(n.items()))


def kinds(fs):
    return ", ".join(f"{v} .{k}" for k, v in by_kind(fs).items()) or "none"


def unlike(ref, h):
    """How the outputs `h` differ from `ref`, both by path: None when they're the same, file for file."""
    missing = sorted(set(ref) - set(h))
    extra = sorted(set(h) - set(ref))
    differ = sorted(f for f in set(ref) & set(h) if ref[f] != h[f])
    if not (missing or extra or differ):
        return None
    return (
        f"(of {len(ref)} files): differ {kinds(differ)}; missing {kinds(missing)}; extra {kinds(extra)};"
        f" e.g. {(differ + missing + extra)[:3]}"
    )


def check_outputs(label, when):
    d = unlike(references[label], hashes(os.path.join(work, label)))
    if d:
        raise Invalid(f"{label}: outputs unlike the plugin's build of the same corpus {when} {d}")


def check_same():
    """With `--same`: every binary's build equals the first's, file for file by sha256, as a change
    that mustn't change the output (a speed-up) has to show."""
    first = bins[0][0]
    for l, _ in bins[1:]:
        d = unlike(references[first], references[l])
        if d:
            raise Invalid(f"{l}: outputs unlike {first}'s build of the same corpus {d}")


busy = []
if a.busy:
    busy = [subprocess.Popen(["sh", "-c", "while :; do :; done"]) for _ in range(os.cpu_count())]
    time.sleep(0.5)
times = {l: [] for l, _ in bins}
invalid = None
try:
    if a.what == "build":
        for l, b in bins:
            reference(l, b)
        if a.same:
            check_same()
    for i in range(a.runs + 2):
        for l, b in bins if i % 2 == 0 else bins[::-1]:
            args, stdin, cwd = command(l, b)
            if a.gap:
                time.sleep(a.gap / 1000)
            t0 = time.perf_counter()
            r = subprocess.run(args, input=stdin, capture_output=True, text=True, cwd=cwd)
            dt = (time.perf_counter() - t0) * 1000
            if r.returncode:
                sys.exit(f"build-check: {l} failed ({r.returncode}): {r.stdout[:300]} {r.stderr[:300]}")
            if a.what == "build":
                check_answers(l, r, a.shape)
            if i >= 2:  # two warm-up rounds
                times[l].append(dt)
        if a.what == "build" and i in (1, a.runs + 1):
            for l, _ in bins:
                check_outputs(l, "after the warm-ups" if i == 1 else "after the last run")
except Invalid as e:
    invalid = str(e)
finally:
    for x in busy:
        x.kill()
    shutil.rmtree(work, ignore_errors=True)


def q(xs, f):
    s = sorted(xs)
    return s[min(len(s) - 1, max(0, -(-int(f * len(s) * 1000) // 1000) - 1))]


meta = {
    "date": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    "machine": platform.node(),
    "kernel": platform.release(),
    "arch": platform.machine(),
    "cpu": cpu(),
    "cores": os.cpu_count(),
    "governor": read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor", "?"),
    "max_khz": read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq", "?"),
    "load": os.getloadavg()[0],
    "thermal_start": at_start["thermal"],
    "thermal_end": thermal(),
    "cur_khz_start": at_start["cur_khz"],
    "cooling_start": at_start["cooling"],
    "cooling_end": cooling(),
    # cpu0's time at each frequency during the run (warm-ups and references included), ms
    "time_in_state_ms": {k: v - at_start["time_in_state"].get(k, 0) for k, v in time_in_state().items()},
    "busy": a.busy,
    "src": src,
    "files": len(files),
    "mode": a.mode,
    "jobs": a.jobs,
    "what": a.what,
    "shape": a.shape,
    "self_test": a.self_test,
    "checked": a.what == "build",
    "runs": a.runs,
    "gap_ms": a.gap,
    # with --same, the files every binary's build was shown to share with the first's, by sha256
    "same_files": len(references[bins[0][0]]) if a.same and not invalid else None,
    # each binary's checked outputs, counted by kind
    "outputs_by_kind": {l: by_kind(h) for l, h in references.items()},
    "bins": {l: {"path": b, "sha256": sha256(b)} for l, b in bins},
}
if invalid:
    print(f"build-check: INVALID BUILD, not timed: {invalid}")
    if a.out:
        os.makedirs(os.path.dirname(os.path.abspath(a.out)), exist_ok=True)
        with open(a.out, "w") as f:
            json.dump({"meta": meta, "invalid": invalid}, f, indent=1)
    sys.exit(3)
summary = {
    l: {"median": statistics.median(ts), "p90": q(ts, 0.9), "min": min(ts), "max": max(ts)} for l, ts in times.items()
}
if a.out:
    os.makedirs(os.path.dirname(os.path.abspath(a.out)), exist_ok=True)
    with open(a.out, "w") as f:
        json.dump({"meta": meta, "summary": summary, "samples": times}, f, indent=1)

what = {"build": f"{a.mode} --build, {a.jobs} jobs", "theme-sync": "--theme-sync", "exec": "the process alone (--format-stdin, empty)"}[a.what]
hot = max(meta["thermal_end"].values(), default=None)
print(
    f"build-check {meta['date']} {meta['machine']} ({meta['cpu']}, {meta['cores']} cores, {meta['arch']}, {meta['kernel']},"
    f" governor {meta['governor']}), load {meta['load']:.2f}{', every core busy' if a.busy else ''}"
    f"{f', hottest zone {hot:.0f} °C at the end' if hot is not None else ''}"
)
tis = {k: v for k, v in meta["time_in_state_ms"].items() if v > 0}
if tis:
    total = sum(tis.values())
    top = max(meta["time_in_state_ms"], key=lambda k: int(k))
    print(
        f"  cpu0 at its top frequency ({int(top) / 1e6:.3g} GHz) {100 * tis.get(top, 0) / total:.1f}% of the run;"
        f" cooling {', '.join(f'{k} {v}' for k, v in meta['cooling_end'].items()) or 'none'}"
    )
print(
    f"{src}: {len(files)} files; {what}{'' if a.shape == 'plugin' else f', jobs {a.shape}'}; {a.runs} interleaved runs each"
    f"{f', {a.gap:g} ms idle before each' if a.gap else ''}"
    f"{'; outputs checked against the plugin-shaped build' if a.what == 'build' else ''}"
)
if a.same:
    print(
        f"  outputs: every binary's {meta['same_files']} files equal {bins[0][0]}'s by sha256"
        f" ({kinds(references[bins[0][0]])})"
    )
ok = True
for l, s in summary.items():
    held = a.what == "build" and a.mode == "prod" and a.jobs == "all"
    pas = s["median"] <= a.target
    ok &= pas or not held
    tail = f" (required median <= {a.target:g}) {'PASS' if pas else 'FAIL'}" if held else ""
    print(
        f"  {'line 4, ' if held else ''}{l} ({meta['bins'][l]['sha256'][:12]}): median {s['median']:.1f} ms,"
        f" p90 {s['p90']:.1f}, min {s['min']:.1f}, max {s['max']:.1f}{tail}"
    )
sys.exit(0 if ok else 1)
