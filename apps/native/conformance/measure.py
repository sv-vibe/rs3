"""Measure the Linux release against a disposable, already running bench-host.ts.

Build with cargo build --release -p rs3 --features bench. Run on a private
Wayland display with its own session bus and unlocked keyring. Pass the server
CLI (apps/server/dist/bin.mjs), its disposable base directory, and the seeded
project directory. This starts real local/bench-tokens turns on that server.
"""

import argparse
import json
import os
import queue
import re
import shutil
import statistics
import subprocess
import tempfile
import threading
import time
from contextlib import contextmanager
from pathlib import Path


def check_load():
    def ticks():
        fields = list(map(int, Path("/proc/stat").read_text().splitlines()[0].split()[1:9]))
        return sum(fields), fields[3]

    while True:
        total, idle = ticks()
        time.sleep(1)
        end, rest = ticks()
        busy = 100 * (1 - (rest - idle) / (end - total))
        print(f"Load {os.getloadavg()[0]:.2f}, CPU busy {busy:.1f}%", flush=True)
        if busy < 10:
            return


class Client:
    def __init__(self, process, start):
        self.process = process
        self.start = start
        self.proc = Path("/proc") / str(process.pid)
        self.events = queue.Queue()
        self.early = {}
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.process.stdout:
            if line.startswith('{"ev":'):
                self.events.put(json.loads(line))
        self.events.put(None)

    def send(self, command):
        print(command, file=self.process.stdin, flush=True)

    def wait(self, name):
        if name in self.early:
            return self.early.pop(name)
        deadline = time.monotonic() + 30
        while True:
            event = self.events.get(timeout=max(0, deadline - time.monotonic()))
            if event is None:
                raise RuntimeError(f"Client exited before {name}")
            if event["ev"] == name:
                return event
            # With a saved list, the threads can be there before the first frame.
            if event["ev"] == "threads":
                self.early["threads"] = event

    def request(self, command, event=None):
        self.send(command)
        return self.wait(event or command)["data"]

    def until(self, condition):
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            state = self.request("state")
            if condition(state):
                return state
            time.sleep(0.15)
        raise TimeoutError("Client state did not settle")

    def open(self, title):
        elapsed = self.request("open " + title, "content")
        self.until(lambda s: s["title"] == title and "sync: Live" in str(s["details"]))
        return elapsed

    def pss(self):
        for line in (self.proc / "smaps_rollup").read_text().splitlines():
            if line.startswith("Pss:"):
                return int(line.split()[1]) / 1024
        raise RuntimeError("Missing PSS")

    def cpu(self):
        total = 0
        for task in (self.proc / "task").iterdir():
            try:
                total += int((task / "schedstat").read_text().split()[0])
            except FileNotFoundError:
                pass  # Thread exited during the sample.
        return total / 1e6

    def scroll(self):
        before = self.cpu()
        gaps = self.request("scroll 40 300", "scrolled")["gaps"]
        elapsed = self.cpu() - before
        if len(gaps) != 300:
            raise RuntimeError("Incomplete scroll")
        return elapsed, sum(gaps)


def cli(args, *command):
    result = subprocess.run(
        ["node", args.cli, *command, "--base-dir", args.base],
        cwd=args.cli.parent.parent,
        env={"HOME": str(args.base), "PATH": os.environ["PATH"]},
        capture_output=True,
        text=True,
        timeout=60,
        check=True,
    )
    return result.stdout


@contextmanager
def client(args, directory, trace=None):
    env = {
        k: os.environ[k]
        for k in (
            "PATH",
            "LANG",
            "USER",
            "LOGNAME",
            "WAYLAND_DISPLAY",
            "XDG_RUNTIME_DIR",
            "DBUS_SESSION_BUS_ADDRESS",
        )
        if k in os.environ
    }
    env.update(HOME=str(directory.parent), RS3_NATIVE_DIR=str(directory))
    if trace:
        env["WAYLAND_DEBUG"] = "client"
    start = time.time() * 1000
    with subprocess.Popen(
        [args.binary],
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=trace,
        text=True,
    ) as process:
        c = Client(process, start)
        try:
            c.window = c.wait("window")["t"]
            yield c
        finally:
            if process.poll() is None:
                c.send("quit")
                try:
                    process.wait(8)
                except subprocess.TimeoutExpired:
                    process.kill()
                    raise


def pair(args, c):
    url = re.search(r"https?://\S+/pair#token=\S+", cli(args, "pair", "--label", "bench"))
    if not url:
        raise RuntimeError("No pairing URL")
    c.send("pair " + url.group())
    c.wait("threads")
    time.sleep(2)


def main_run(args, directory):
    check_load()
    shutil.rmtree(directory / "cache")
    with client(args, directory) as c:
        launch = max(c.window, c.wait("threads")["t"]) - c.start
        time.sleep(4)
        opened = c.request("open Bench long", "content")
        time.sleep(8)
        if c.request("size") == 0:
            raise RuntimeError("Empty long thread")
        memory = c.pss()
        time.sleep(10)
        scroll, duration = c.scroll()
        title = f"Stream {time.time_ns()}"
        cli(
            args,
            "thread",
            "start",
            args.project,
            "hello",
            "--title",
            title,
            "--provider",
            "opencode",
            "--model",
            "local/bench-tokens",
            "--json",
        )
        time.sleep(1.5)
        c.open(title)
        try:
            chars = c.request("state")["chars"]
            time.sleep(3)
            start = c.cpu()
            time.sleep(12)
            stream = c.cpu() - start
            if c.request("state")["chars"] <= chars:
                raise RuntimeError("No streamed reply")
        finally:
            c.send("act stop")
        c.until(lambda s: "active_run: None" in str(s["details"]))
        time.sleep(4)
        c.request("open Bench long", "content")
        time.sleep(4)
    with client(args, directory) as c:
        warm = max(c.window, c.wait("threads")["t"]) - c.start
        time.sleep(2)
        warm_open = c.request("open Bench long", "content")
    return {
        "pss_mib": memory,
        "launch_ms": launch,
        "open_ms": opened,
        "stream_cpu": stream,
        "scroll_cpu": scroll,
        "scroll_ms": duration,
        "warm_ms": warm,
        "warm_open_ms": warm_open,
    }


def extended_run(args, directory):
    check_load()
    with (
        tempfile.TemporaryFile(dir=directory.parent) as trace,
        client(args, directory, trace) as c,
    ):
        pair(args, c)
        c.open("Bench long")
        c.open("Bench medium")
        for i in range(1, 9):
            c.open(f"Task {i}: check the exported helpers")
        time.sleep(4)
        ten = c.pss()
        c.open("Bench long")
        c.send("file README.md")
        time.sleep(3)
        layout = c.request("layout")
        if not layout["sidebar"] or layout["panel"] != "file:README.md":
            raise RuntimeError("Expected the thread list and README.md beside the chat")
        scroll, duration = c.scroll()
        if not c.request("term")["open"]:
            c.request("term do toggle", "term")
        time.sleep(17)  # The focused terminal cursor blinks for up to 15 seconds.
        term = c.request("term")
        if not term["open"] or not term["active"]:
            raise RuntimeError("Terminal did not open")
        offset = trace.tell()
        start = c.cpu()
        time.sleep(30)
        idle = c.cpu() - start
        end = trace.tell()
        lines = os.pread(trace.fileno(), end - offset, offset).splitlines()
        commits = sum(b"wl_surface" in line and b".commit(" in line for line in lines)
        if b"wl_surface" not in os.pread(trace.fileno(), offset, 0):
            raise RuntimeError("Missing Wayland trace")
    return {"ten_mib": ten, "panel_cpu": scroll, "panel_ms": duration, "idle_cpu": idle, "commits": commits}


def report(run, count):
    results = []
    for i in range(count):
        result = run(i)
        print(json.dumps(result), flush=True)
        results.append(result)
    for name in results[0]:
        values = [r[name] for r in results]
        print(f"{name}: {statistics.median(values):.1f} [{min(values):.1f}, {max(values):.1f}]")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("cli", "base", "project"):
        parser.add_argument(name, type=lambda s: Path(s).resolve())
    parser.add_argument("--binary", type=Path, default=Path("target/release/rs3"))
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--series", choices=("main", "extended", "both"), default="both")
    args = parser.parse_args()
    if not os.getenv("WAYLAND_DISPLAY") or not os.getenv("DBUS_SESSION_BUS_ADDRESS"):
        parser.error("Use a private Wayland display and session bus")
    with tempfile.TemporaryDirectory() as scratch:
        root = Path(scratch)
        # Run idle first so server-side detach events from previously streamed
        # turns do not enter the idle interval.
        if args.series != "main":
            report(lambda i: extended_run(args, root / f"extra-{i}"), args.runs)
        if args.series != "extended":
            with client(args, root / "main") as c:
                pair(args, c)
            report(lambda _: main_run(args, root / "main"), args.runs)
