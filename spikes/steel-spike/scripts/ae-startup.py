#!/usr/bin/env python3
"""Startup of ae's release binary, for comparison with Steel's cost.

Runs `ae --no-config <file>` in a pseudo-terminal, measures the time to
the first byte on screen and to the end of the first frame (the screen
stays quiet for 100 ms), then kills it and reads its peak RSS from
wait4. Usage: ae-startup.py path/to/ae [runs]
"""
import os, pty, select, signal, statistics, sys, tempfile, time

def once(ae, path):
    start = time.perf_counter()
    pid, fd = pty.fork()
    if pid == 0:
        os.environ["TERM"] = "xterm-256color"
        os.execv(ae, [ae, "--no-config", path])
    first = None
    last = None
    while True:
        ready, _, _ = select.select([fd], [], [], 0.1)
        if not ready:
            if last is not None:
                break
            continue
        try:
            data = os.read(fd, 65536)
        except OSError:
            break
        now = time.perf_counter()
        if data:
            first = first or now
            last = now
    os.kill(pid, signal.SIGKILL)
    _, _, usage = os.wait4(pid, 0)
    os.close(fd)
    return (first - start) * 1e3, (last - start) * 1e3, usage.ru_maxrss / 1024

def main():
    ae = sys.argv[1]
    runs = int(sys.argv[2]) if len(sys.argv) > 2 else 20
    with tempfile.NamedTemporaryFile("w", suffix=".rs", delete=False) as f:
        f.write("fn main() {}\n" * 200)
    results = [once(ae, f.name) for _ in range(runs)]
    os.unlink(f.name)
    for i, name in enumerate(["first byte (ms)", "first frame (ms)", "peak RSS (MiB)"]):
        xs = [r[i] for r in results]
        print(f"{name}: median {statistics.median(xs):.1f}, min {min(xs):.1f}, max {max(xs):.1f}")

main()
