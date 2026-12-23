"""Time the same file queries in flowGo and a running Everything, as Markdown.

Start Everything and let both indexes finish first. Everything is only queried
over its IPC. flowGo runs memory_probe on a temporary copy of its index, so a
running desktop is not disturbed. File names are never printed.
"""
import argparse
import ctypes as C
import ctypes.wintypes as W
from datetime import date
import json
import os
from pathlib import Path
import re
import shutil
from statistics import median
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
import time

ROOT = Path(__file__).resolve().parents[1]
INDEX = ("file-index-v1.cache", "file-index-v2")
PAGE = 50
# Sorts are descending. memory_probe spells them as a prefix of the query.
SORTS = {"by-path:": (4, "按路径"), "by-size:": (6, "按大小"), "by-modified:": (14, "按修改时间")}
QUERIES = {
    "文件名": ["kernel32", "项目", "windows", "config", "index.js", ".rs", "case:README", "zzqqxx"],
    "一两个字母": ["e", "a", "ab", "go"],
    "组合条件": ["config json", "report|invoice", "!config rs", "e s t"],
    "通配符与正则": ["*.dll", "*.tmp", r"regex:\.dll$", r"regex:^lib.*\.dll$"],
    "类型与路径": ["ext:jpg;png;gif", r"path:windows\system32 dll", "folder:src"],
    "大小与日期": ["size:>1gb", "size:>1mb", "size:<1kb js", "dm:today", "dm:last7days"],
    "排序": ["by-size:windows", "by-modified:windows", "by-path:dll", "by-size:e", "by-modified:e"],
}
HARDWARE = r"""
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$v = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
@{
  cpu = @(Get-CimInstance Win32_Processor | Select-Object Name, NumberOfCores, NumberOfLogicalProcessors)
  memory = @(Get-CimInstance Win32_PhysicalMemory | Select-Object Capacity, ConfiguredClockSpeed, SMBIOSMemoryType)
  disks = @(Get-PhysicalDisk | Select-Object @{n='Bus';e={"$($_.BusType)"}}, @{n='Media';e={"$($_.MediaType)"}}, Size)
  system = "$((Get-CimInstance Win32_OperatingSystem).Caption) $($v.DisplayVersion) (``$($v.CurrentBuild).$($v.UBR)``)"
} | ConvertTo-Json -Depth 3 -Compress
"""


class CopyData(C.Structure):
    _fields_ = [("kind", C.c_size_t), ("size", W.DWORD), ("data", C.c_void_p)]


WNDPROC = C.WINFUNCTYPE(C.c_ssize_t, W.HWND, W.UINT, W.WPARAM, W.LPARAM)
ENUMPROC = C.WINFUNCTYPE(W.BOOL, W.HWND, W.LPARAM)


class WindowClass(C.Structure):
    _fields_ = [("style", W.UINT), ("proc", WNDPROC), ("class_extra", C.c_int), ("window_extra", C.c_int),
                ("instance", W.HINSTANCE), ("icon", W.HICON), ("cursor", W.HANDLE), ("brush", W.HBRUSH),
                ("menu", W.LPCWSTR), ("name", W.LPCWSTR)]


class MemoryCounters(C.Structure):
    _fields_ = [("cb", W.DWORD), ("faults", W.DWORD)] + [(name, C.c_size_t) for name in (
        "peak_working_set", "working_set", "peak_paged", "paged", "peak_nonpaged", "nonpaged",
        "pagefile", "peak_pagefile", "private")]


user32 = C.WinDLL("user32", use_last_error=True)
kernel32 = C.WinDLL("kernel32", use_last_error=True)
for library, name, result, *arguments in (
    (user32, "SendMessageW", C.c_ssize_t, W.HWND, W.UINT, W.WPARAM, W.LPARAM),
    (user32, "DefWindowProcW", C.c_ssize_t, W.HWND, W.UINT, W.WPARAM, W.LPARAM),
    (user32, "EnumWindows", W.BOOL, ENUMPROC, W.LPARAM),
    (user32, "GetClassNameW", C.c_int, W.HWND, W.LPWSTR, C.c_int),
    (user32, "GetWindowThreadProcessId", W.DWORD, W.HWND, C.POINTER(W.DWORD)),
    (user32, "RegisterClassW", W.ATOM, C.POINTER(WindowClass)),
    (user32, "CreateWindowExW", W.HWND, W.DWORD, W.LPCWSTR, W.LPCWSTR, W.DWORD, C.c_int, C.c_int,
     C.c_int, C.c_int, W.HWND, W.HMENU, W.HINSTANCE, W.LPVOID),
    (kernel32, "GetModuleHandleW", W.HMODULE, W.LPCWSTR),
    (kernel32, "OpenProcess", W.HANDLE, W.DWORD, W.BOOL, W.DWORD),
    (kernel32, "CloseHandle", W.BOOL, W.HANDLE),
    (kernel32, "K32GetProcessMemoryInfo", W.BOOL, W.HANDLE, C.POINTER(MemoryCounters), W.DWORD),
):
    function = getattr(library, name)
    function.restype, function.argtypes = result, arguments


class Everything:
    """The IPC of Everything 1.4 and later: WM_USER for state, WM_COPYDATA for queries."""
    CLASS = "EVERYTHING_TASKBAR_NOTIFICATION"
    WM_COPYDATA, WM_USER = 0x4A, 0x400
    QUERY2, TAG = 18, 1
    FULL_PATH, SIZE, DATE_MODIFIED = 0x4, 0x10, 0x40

    def __init__(self, instance):
        found = {}

        def visit(window, _):
            name = C.create_unicode_buffer(256)
            user32.GetClassNameW(window, name, 256)
            if name.value.startswith(self.CLASS):
                found[name.value[len(self.CLASS):].removeprefix("_(").removesuffix(")")] = window
            return True

        user32.EnumWindows(ENUMPROC(visit), 0)
        if not found:
            sys.exit("没有找到正在运行的 Everything，请先启动它。")
        names = "、".join(repr(name) for name in found)
        if instance is None and len(found) > 1:
            sys.exit(f"有多个 Everything 实例，请用 --instance 指定：{names}")
        if instance is not None and instance not in found:
            sys.exit(f"没有名为 {instance!r} 的 Everything 实例，正在运行的有：{names}")
        self.window = next(iter(found.values())) if instance is None else found[instance]
        self.version = ".".join(str(self.state(i)) for i in range(4))
        if not self.state(401):
            sys.exit("Everything 还在载入索引，请稍后再试。")
        self.reply = None
        # Keep the callback alive as long as the window that uses it.
        self.proc = WNDPROC(self.receive)
        module = kernel32.GetModuleHandleW(None)
        cls = WindowClass(proc=self.proc, instance=module, name="flowGoCompare")
        if not user32.RegisterClassW(C.byref(cls)):
            raise C.WinError(C.get_last_error())
        self.receiver = user32.CreateWindowExW(0, cls.name, None, 0, 0, 0, 0, 0, None, None, module, None)
        if not self.receiver:
            raise C.WinError(C.get_last_error())

    def state(self, command):
        return user32.SendMessageW(self.window, self.WM_USER, command, 0)

    def receive(self, window, message, wparam, lparam):
        if message == self.WM_COPYDATA:
            now = time.perf_counter()
            data = C.cast(lparam, C.POINTER(CopyData)).contents
            if data.kind == self.TAG:
                self.reply = now, C.string_at(data.data, data.size)
                return 1
        return user32.DefWindowProcW(window, message, wparam, lparam)

    def query(self, text, sort=1):
        """Return the total and the milliseconds until the first page arrived."""
        fields = self.FULL_PATH | self.SIZE | self.DATE_MODIFIED
        body = struct.pack("<7I", self.receiver & 0xFFFFFFFF, self.TAG, 0, 0, PAGE, fields, sort)
        body = C.create_string_buffer(body + text.encode("utf-16le") + b"\0\0")
        data = CopyData(self.QUERY2, len(body) - 1, C.cast(body, C.c_void_p))
        self.reply = None
        start = time.perf_counter()
        if not user32.SendMessageW(self.window, self.WM_COPYDATA, self.receiver, C.addressof(data)):
            sys.exit(f"Everything 拒绝了查询 {text!r}，请确认它的版本不低于 1.4.1。")
        message = W.MSG()
        while self.reply is None:
            if time.perf_counter() - start > 60:
                sys.exit(f"Everything 60 秒内没有返回 {text!r} 的结果。")
            user32.MsgWaitForMultipleObjects(0, None, False, 1000, 0x04FF)
            while user32.PeekMessageW(C.byref(message), None, 0, 0, 1):
                user32.DispatchMessageW(C.byref(message))
        end, page = self.reply
        return struct.unpack_from("<I", page)[0], (end - start) * 1000

    def memory(self):
        pid = W.DWORD()
        user32.GetWindowThreadProcessId(self.window, C.byref(pid))
        process = kernel32.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
        if not process:
            return None
        counters = MemoryCounters(cb=C.sizeof(MemoryCounters))
        ok = kernel32.K32GetProcessMemoryInfo(process, C.byref(counters), counters.cb)
        kernel32.CloseHandle(process)
        return (counters.working_set / 2**20, counters.private / 2**20) if ok else None

    def measure(self, queries, rounds):
        times, totals, empty = {query: [] for query in queries}, {}, []
        for _ in range(rounds):
            for query in queries:
                prefix = next((p for p in SORTS if query.startswith(p)), "")
                # An empty query in between keeps it from reusing the last result.
                empty.append(self.query("")[1])
                totals[query], elapsed = self.query(query[len(prefix):], SORTS[prefix][0] if prefix else 1)
                times[query].append(elapsed)
        return {query: (totals[query], median(times[query])) for query in queries}, median(empty)


def build():
    result = subprocess.run(
        ["cargo", "build", "--locked", "--release", "-p", "flowgo-files", "--example", "memory_probe",
         "--message-format=json-render-diagnostics"],
        cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True, encoding="utf-8")
    artifacts = (json.loads(line) for line in result.stdout.splitlines())
    [probe] = [item["executable"] for item in artifacts
               if item.get("reason") == "compiler-artifact" and item.get("executable")
               and item["target"]["name"] == "memory_probe"]
    return probe


def measure_flowgo(probe, index, queries, rounds):
    output = subprocess.run([probe, index, "--rounds", str(rounds), *queries], check=True,
                            stdout=subprocess.PIPE, text=True, encoding="utf-8").stdout
    scale = {"ns": 1e-6, "µs": 1e-3, "ms": 1, "s": 1e3}
    results, first = {}, {}
    # The probe prints one line per query in the order it was given.
    lines = [line for line in output.splitlines() if line.startswith("search ")]
    for query, line in zip(queries, lines, strict=True):
        found = re.search(r" (\d+) hits partial=false page=\w+ median ([\d.]+)(ns|µs|ms|s) ", line)
        if not found:
            sys.exit(f"flowGo 没有完整执行查询：{line}")
        results[query] = int(found[1]), float(found[2]) * scale[found[3]]
        # Older probes only print the median and maximum.
        initial = re.search(r" first ([\d.]+)(ns|µs|ms|s)$", line)
        if initial:
            first[query] = float(initial[1]) * scale[initial[2]]
    roots = [int(rows) for rows in re.findall(r"^  root .* rows (\d+)$", output, re.MULTILINE)]
    memory = re.search(r"^after searches .*working set ([\d.]+) MiB  private commit ([\d.]+) MiB", output, re.MULTILINE)
    return results, roots, (float(memory[1]), float(memory[2])), first


def flowgo_version():
    version = re.search(r'^version = "(.+)"', (ROOT / "Cargo.toml").read_text("utf-8"), re.MULTILINE)[1]
    try:
        commit = subprocess.check_output(["git", "rev-parse", "--short", "HEAD"], cwd=ROOT, text=True).strip()
        changed = subprocess.check_output(
            ["git", "status", "--porcelain", "--", "Cargo.toml", "Cargo.lock", "crates"],
            cwd=ROOT, stderr=subprocess.DEVNULL)
    except (OSError, subprocess.CalledProcessError):
        return f"v{version}"
    return f"v{version}（`{commit}`{'，含未提交的改动' if changed else ''}）"


def hardware():
    data = json.loads(subprocess.check_output(
        ["powershell", "-NoProfile", "-NonInteractive", "-Command", HARDWARE], text=True, encoding="utf-8"))
    cpu, sticks = data["cpu"][0], data["memory"]
    name = re.sub(r" \d+-Core Processor", "", cpu["Name"]).strip()
    kinds = {24: "DDR3", 26: "DDR4", 30: "LPDDR4", 34: "DDR5", 35: "LPDDR5"}
    disks = []
    for disk in data["disks"]:
        size = round(disk["Size"] / 1e9)
        size = f"{size} GB" if size < 1000 else f"{size / 1000:.1f}".removesuffix(".0") + " TB"
        disks.append(f"{disk['Bus']} {disk['Media']} {size}")
    return {
        "处理器": f"{name}（{cpu['NumberOfCores']} 核 {cpu['NumberOfLogicalProcessors']} 线程）",
        "内存": f"{sum(stick['Capacity'] for stick in sticks) / 2**30:.0f} GB "
                f"{kinds.get(sticks[0]['SMBIOSMemoryType'], '')}-{sticks[0]['ConfiguredClockSpeed']}",
        "硬盘": " + ".join(disks),
        "系统": data["system"].removeprefix("Microsoft "),
    }


def label(query):
    for prefix, (_, name) in SORTS.items():
        if query.startswith(prefix):
            return f"`{query[len(prefix):]}`，{name}"
    return "`" + query.replace("|", r"\|") + "`"


def report(ev, fg, rows, overhead, options):
    faster = sum(y < x for _, x, _, y in rows.values())
    first = fg["first"]
    initial_column = " flowGo 首次 (ms) |" if first else ""
    close = [label(query) for query, (_, x, _, y) in rows.items() if abs(x - y) < 0.05 * x]
    memory = ["读取失败" if m is None else f"{m[0]:.1f} / {m[1]:.1f} MiB" for m in (ev["memory"], fg["memory"])]
    lines = [
        f"### 与 Everything 同机对比（{date.today()} 实测）", "",
        "| 项目 | Everything | flowGo |", "|---|---|---|",
        f"| **版本** | {ev['version']} | {fg['version']} |",
        f"| **索引条目** | {ev['entries']:,} | {sum(fg['roots']):,}（{len(fg['roots'])} 个索引范围） |",
        f"| **搜索后内存**（工作集 / 私有提交） | {memory[0]} | {memory[1]}（查询测试程序） |",
        *(f"| **{name}** | {value} | 同左 |" for name, value in hardware().items()), "",
        f"按中位耗时比较，{len(rows)} 条查询中 flowGo 有 {faster} 条快于 Everything。"
        + (f"{'、'.join(close)} 相差不到 5%，可视为持平。" if close else "")
        + (f"只看首次耗时，有 {sum(first[q] < rows[q][1] for q in rows)} 条快于 Everything 的中位耗时。" if first else ""), "",
        f"| 类型 | 查询 | Everything (ms) | flowGo (ms) |{initial_column} flowGo 速度倍数 | 命中数（Everything / flowGo） |",
        "|---|---|---:|---:|" + ("---:|" if first else "") + "---:|---:|",
    ]
    for kind, queries in QUERIES.items():
        for query in queries:
            hits, x, ours, y = rows[query]
            left, right = f"{x:.2f}", f"{y:.2f}"
            left, right = (left, f"**{right}**") if y < x else (f"**{left}**", right)
            ratio = f"{x / y:.{0 if x >= 10 * y else 1 if x >= 1.1 * y else 2}f}×"
            initial = f" {first[query]:.2f} |" if first else ""
            lines.append(f"| {kind} | {label(query)} | {left} | {right} |{initial} {ratio} | {hits:,} / {ours:,} |")
            kind = ""
    lines += [
        "",
        f"- 两边都取前 {PAGE} 条结果和总命中数，显式排序查询均为降序。交替测 {options.blocks} 组、每组 {options.rounds} 次，"
        "取各组中位数的中位数。倍数按该中位耗时计算。",
        f"- Everything 的时间含约 {overhead:.1f} ms 的 IPC 往返，每次查询前先发一次空查询。"
        "flowGo 由 `memory_probe` 直接调用索引引擎，不含界面绘制和输入等待。",
        f"- flowGo 的内存不含约 {fg['bytes'] / 1e6:.0f} MB 磁盘索引在 Windows 文件缓存里占用的部分。",
    ]
    if first:
        lines.append("- 首次为每条查询单独启动 flowGo 探针后的第一次耗时，取各组中位数，不含打开索引。"
                     "flowGo 会保留查过的条件的结果，重复查询因此更快。索引文件此时已在系统文件缓存中。")
    return "\n".join(lines) + "\n"


def at_least(least):
    def number(text):
        value = int(text)
        if value < least:
            raise argparse.ArgumentTypeError(f"must be at least {least}")
        return value
    return number


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--instance", help="Everything instance name, if several are running")
    parser.add_argument("--index", type=Path, default=Path(os.environ["LOCALAPPDATA"]) / "flowGo",
                        help="flowGo data directory (default: %(default)s)")
    parser.add_argument("--probe", type=Path, help="use this memory_probe.exe instead of building one")
    # The first run of a query is cold. From three runs on, the median leaves it out.
    parser.add_argument("--rounds", type=at_least(3), default=5, help="runs of each query per block (default: 5)")
    parser.add_argument("--blocks", type=at_least(1), default=3, help="blocks per engine, alternating (default: 3)")
    parser.add_argument("--output", type=Path, help="write the Markdown here instead of printing it")
    options = parser.parse_args()
    sys.stdout.reconfigure(encoding="utf-8")

    everything = Everything(options.instance)
    if not all((options.index / name).exists() for name in INDEX):
        sys.exit(f"{options.index} 里没有 flowGo 文件索引，请先开启文件索引，或用 --index 指定目录。")
    probe = options.probe or build()
    queries = [query for group in QUERIES.values() for query in group]
    ours, theirs, empty, initial = [], [], [], []
    with TemporaryDirectory(prefix="flowgo-compare-") as directory:
        copy = Path(directory)
        try:
            shutil.copy2(options.index / INDEX[0], copy)
            shutil.copytree(options.index / INDEX[1], copy / INDEX[1])
        except (OSError, shutil.Error) as error:
            sys.exit(f"复制索引时文件有变化，请重试：{error}")
        size = sum(path.stat().st_size for path in copy.rglob("*") if path.is_file())
        for block in range(options.blocks):
            print(f"block {block + 1}/{options.blocks}", file=sys.stderr, flush=True)
            results, roots, memory, _ = measure_flowgo(probe, copy, queries, options.rounds)
            ours.append(results)
            # Each in a process of its own, so that no query helps a later one.
            alone = [measure_flowgo(probe, copy, [query], 2)[3] for query in queries]
            initial.append({query: value for first in alone for query, value in first.items()})
            results, overhead = everything.measure(queries, options.rounds)
            theirs.append(results)
            empty.append(overhead)
    rows = {}
    for query in queries:
        # A live Everything can change between blocks, so show its last total.
        rows[query] = (theirs[-1][query][0], median(block[query][1] for block in theirs),
                       ours[-1][query][0], median(block[query][1] for block in ours))
    first = {q: median(group[q] for group in initial) for q in queries} if all(initial) else {}
    text = report(
        dict(version=everything.version, entries=everything.query("")[0], memory=everything.memory()),
        dict(version=flowgo_version(), roots=roots, memory=memory, bytes=size, first=first),
        rows, median(empty), options)
    if options.output:
        options.output.write_text(text, encoding="utf-8")
    else:
        print(text, end="")


if __name__ == "__main__":
    main()
