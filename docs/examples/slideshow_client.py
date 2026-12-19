"""Consume or benchmark DeckCraft's binary slideshow stream with Python 3."""
import argparse
import json
import statistics
import subprocess
import sys
import time


def send(proc, method, **params):
    request = {"id": method, "method": method, **params}
    proc.stdin.write(json.dumps(request).encode() + b"\n")
    proc.stdin.flush()


def receive(proc):
    line = proc.stdout.readline()
    if not line:
        raise EOFError("DeckCraft closed the slideshow stream")
    header = json.loads(line)
    if "error" in header:
        raise RuntimeError(header["error"])
    pixels = b""
    if header["type"] == "frame":
        size = header["width"] * header["height"] * 4
        if header["bytes"] != size:
            raise ValueError("invalid frame byte count")
        pixels = proc.stdout.read(size)
        if len(pixels) != size:
            raise EOFError("incomplete RGBA frame")
    return header, pixels


def reply(proc, method, **params):
    send(proc, method, **params)
    while True:
        header, _ = receive(proc)
        if header["type"] == "reply" and header["id"] == method:
            return header["result"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli")
    parser.add_argument("deck", nargs="?")
    parser.add_argument("--width", type=int, default=1920)
    parser.add_argument("--height", type=int, default=1080)
    parser.add_argument("--fps", type=int, default=30)
    parser.add_argument("--frames", type=int, default=150)
    parser.add_argument("--next", action="store_true", help="advance once before sampling")
    args = parser.parse_args()
    if args.frames < 2:
        parser.error("--frames must be at least 2")

    started = time.perf_counter()
    proc = subprocess.Popen([args.cli, "slideshow"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    try:
        hello, _ = receive(proc)
        if hello.get("version") != 1 or hello.get("pixelFormat") != "rgba8-premultiplied":
            raise RuntimeError("unsupported slideshow protocol")
        reply(proc, "load", **({"path": args.deck} if args.deck else {"sample": True}))
        reply(proc, "start", width=args.width, height=args.height, fps=args.fps)
        if args.next:
            reply(proc, "next")
        timestamps = []
        active = 0
        for _ in range(args.frames):
            header, pixels = receive(proc)
            timestamps.append(time.perf_counter())
            state = header["state"]
            active += bool(state["playing"] or state["triggerPlaying"] or state["transition"])
            # Hand pixels to the host application's drawing surface here.
            byte_count = len(pixels)
        reply(proc, "stop")
        reply(proc, "quit")
        if proc.wait(timeout=10):
            raise RuntimeError("DeckCraft exited with an error")
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()

    intervals = [end - start for start, end in zip(timestamps, timestamps[1:])]
    fps = len(intervals) / sum(intervals)
    print(f"{args.width}x{args.height}: {fps:.2f} FPS, {fps * byte_count / 1e6:.1f} MB/s")
    print(f"Frame interval median {statistics.median(intervals) * 1000:.2f} ms, max {max(intervals) * 1000:.2f} ms")
    print(f"Active animation/transition frames: {active}/{args.frames}")
    try:
        import resource
    except ImportError:
        return  # This OS does not expose POSIX child resource usage.
    elapsed = time.perf_counter() - started
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    rss_mib = usage.ru_maxrss / (1024 ** (2 if sys.platform == "darwin" else 1))
    cpu_percent = 100 * (usage.ru_utime + usage.ru_stime) / elapsed
    print(
        f"DeckCraft CPU: {usage.ru_utime:.2f} s user + {usage.ru_stime:.2f} s system "
        f"({cpu_percent:.0f}% of one core), peak RSS {rss_mib:.1f} MiB"
    )


if __name__ == "__main__":
    main()
