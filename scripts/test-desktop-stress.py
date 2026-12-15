"""Repeat the Release desktop tests in fresh processes. Stop at the first failure."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]


def build():
    result = subprocess.run(
        ["cargo", "test", "--locked", "--release", "-j", "1", "-p", "flowgo-app",
         "--bin", "flowgo", "--no-run", "--message-format=json-render-diagnostics"],
        cwd=ROOT, check=True, capture_output=False, stdout=subprocess.PIPE, text=True,
        encoding="utf8")
    artifacts = (json.loads(line) for line in result.stdout.splitlines())
    [binary] = [item["executable"] for item in artifacts
                if item.get("reason") == "compiler-artifact" and item.get("executable")
                and item["target"]["name"] == "flowgo" and item["profile"]["test"]]
    return binary


def run(binary, rounds, threads, timeout):
    output = Path(tempfile.mkdtemp(prefix="desktop-stress-", dir=ROOT / "target"))
    args = [binary, "--format=pretty", "--color=never"]
    if threads:
        args.append(f"--test-threads={threads}")
    listing = subprocess.check_output([binary, "--list", "--color=never"], cwd=ROOT, timeout=timeout)
    tests = set(re.findall(rb"^(.+): test\r?$", listing, re.MULTILINE))
    if not tests:
        raise RuntimeError("Empty desktop suite")
    print(f"{output} | {len(tests)} tests | threads={threads or 'default'}", flush=True)
    for number in range(1, rounds + 1):
        start = time.monotonic()
        try:
            result = subprocess.run(args, cwd=ROOT, stdout=subprocess.PIPE,
                                    stderr=subprocess.STDOUT, timeout=timeout)
            code, log = result.returncode, result.stdout
        except subprocess.TimeoutExpired as error:
            code, log = None, error.output or b""
        passed = set(re.findall(rb"^test (.+?) \.\.\. ok\r?$", log, re.MULTILINE))
        ok = code == 0 and tests == passed and b"test result: ok." in log
        record = dict(round=number, threads=threads, elapsed_ms=round((time.monotonic()-start)*1000),
                      exit="timeout" if code is None else f"0x{code & 0xffffffff:08x}",
                      passed=len(passed), ok=ok,
                      unconfirmed=[name.decode("utf8", "replace") for name in sorted(tests-passed)])
        (output / f"{number}.log").write_bytes(log)
        with (output / "results.jsonl").open("a", encoding="utf8") as stream:
            print(json.dumps(record), file=stream)
        if not ok:
            raise SystemExit(f"Failed round {number}, {record['exit']}. See {output}")
    print(f"{rounds} rounds passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rounds", default=25, type=int)
    parser.add_argument("--threads", type=int, help="Omit to exercise the default parallelism")
    parser.add_argument("--timeout", type=int, default=60, help="Seconds per process")
    options = parser.parse_args()
    if min(options.rounds, options.timeout, options.threads if options.threads is not None else 1) < 1:
        parser.error("Expected positive counts and timeout")
    run(build(), options.rounds, options.threads, options.timeout)
