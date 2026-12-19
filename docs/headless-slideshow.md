# Headless slideshow

Run `deckcraft-cli slideshow` as a subprocess with piped stdin and stdout. One process owns one
loaded presentation and at most one active show. You can run independent processes for independent
shows. Playback uses DeckCraft's CPU renderer and slideshow timelines. It requires no window server,
network connection, or AI service.

## Protocol version 1

Write one UTF-8 JSON object per line to stdin. Each line is limited to 64 KiB including its
newline. Set `id` to a client-chosen identifier and `method` to the operation. Other fields are
arguments. The server first sends a hello message with `version: 1` and
`pixelFormat: "rgba8-premultiplied"`.

| Method | Arguments and behavior |
| --- | --- |
| `load` | `path` opens a DeckCraft-supported file, or pass `sample: true`. Returns `{"slides": N}`. Successful load stops the old show and replaces its document. A failed load preserves the previous document. |
| `start` | Optional integer `width`, `height`, and `fps`. Defaults to 1920 × 1080 at 30 FPS. Both sides must be 1–4096 pixels, with total area at most 4096 × 2160. FPS is 1–120. Starts or restarts at the first visible slide in the show order. |
| `pause` | Freezes the show clock and suspends frame delivery. |
| `resume` | Resumes the current show and immediately schedules a frame. |
| `next` | Finishes the active transition or build, starts the next build, or advances to the next slide. On the end screen this exits playback. |
| `previous` | Rewinds the build or goes back in show order. From the end screen it returns to the previous viewable slide. |
| `click` | Omit the target for a background click, pass a slide-local ID as `shape`, or pass both `x` and `y` in slide points (origin at the top left). Find IDs with `deckcraft-cli run --in deck.pptx --print --cmd 'slide.inspect={"index":0}'`. |
| `state` | Returns the active show's state, or `null`. |
| `stop` | Drops the playback session and frame cache. The loaded document can be started again. |
| `unload` | Drops both the session and loaded document. |
| `quit` | Replies and exits. Closing stdin also exits after the queued requests are handled. |

A reply is a single JSON line with `type: "reply"`, the echoed `id`, and either `result` or
`error`. Unless otherwise specified, the result is the show state or `null`. Shape actions that
ask to open a URL return `{"state": {...}, "url": "..."}` so the caller can decide what to do.
If a request exceeds the line limit, the process exits with a diagnostic on stderr.

Frames are asynchronous. Each frame starts with a JSON line containing `type: "frame"`,
`sequence`, `state`, `width`, `height` and `bytes`. Read exactly `bytes` bytes immediately after
the newline, then read the next JSON line. The payload has no trailing delimiter. It is
premultiplied RGBA8, top row first, with `width × 4` bytes per row and no row padding. The slide
fits the requested canvas with black padding. `sequence` counts frames sent across all loads in the process. Use the clock in `state` to detect gaps in presentation time.

State contains the zero-based `slide` and `step`, `slideId`, total main `steps`, `slideWidth` and `slideHeight` in points, clock `seconds`,
`playing`, `stepSeconds`, `triggerPlaying`, individual trigger playheads (`shape`, `step`,
`seconds`), `transition` (kind and progress or null), and the `paused`, `ended` and `exited`
flags. The clock is monotonic within each show. Navigation requests are accepted while paused,
with their results delivered on resume. A black frame represents the end screen.

### Flow control

Keep draining stdout while sending requests. Reply headers and frame payloads share one ordered
pipe. There is no user-space queue of outgoing frames. A blocked reader delays commands and the
in-flight frame, and the next frame samples current playback time when the pipe unblocks. The
server skips missed slots. The stdin reader buffers at most eight requests.
A client should close the read end or terminate the child if it can no longer drain stdout.

At 1920 × 1080 and 30 FPS, raw frames require about 249 MB/s. A local binary pipe avoids PNG encoding,
base64, and additional dependencies. Shared memory could reduce IPC copies at high resolutions,
but would require platform-specific handle and lifetime negotiation. This API uses stdio on native
platforms.

### Example and benchmark

```sh
cargo build --release --locked -p deckcraft-cli
python3 docs/examples/slideshow_client.py target/release/deckcraft-cli
```

For a repeatable entrance workload, generate an original demo deck with DeckCraft:

```sh
target/release/deckcraft-cli run \
  --cmd 'shape.insert={"preset":"rect","rect":[160,120,640,300],"text":"Slideshow benchmark"}' \
  --cmd 'animation.add={"class":"entrance","effect":"fade","duration":12000,"start":"onClick"}' \
  --save slideshow-benchmark.deckcraft
python3 docs/examples/slideshow_client.py target/release/deckcraft-cli slideshow-benchmark.deckcraft --next
```

Run the same deck without `--next` to measure cached frame delivery. To measure fade compositing,
use two slides and start the transition with `--next`:

```sh
target/release/deckcraft-cli run \
  --cmd 'shape.insert={"preset":"rect","rect":[80,80,500,360],"text":"First slide"}' \
  --cmd 'slide.new={"layout":"blank"}' \
  --cmd 'shape.insert={"preset":"ellipse","rect":[420,80,420,360],"text":"Second slide"}' \
  --cmd 'transition.set={"kind":"fade","duration":12000}' \
  --save slideshow-fade.deckcraft
python3 docs/examples/slideshow_client.py target/release/deckcraft-cli slideshow-fade.deckcraft --next
```

The client reports wall-clock frame cadence, transfer throughput, active frames, and the child
process's CPU time, percentage of one core, and peak resident memory on POSIX. CPU and memory
measurements include startup and presentation loading. Use a release build and report the deck,
resolution, requested frame rate, OS, and CPU with the result. The benchmark is separate from CI.

#### Reference measurement

Release build on arm64 macOS 27.0.1, 150 frames at 1920 × 1080 with `--fps 45`, after other build
jobs finished. All frames in the entrance and fade runs were sampled during the active effect.

| Workload | Delivered FPS | Median interval | Max interval | DeckCraft CPU (% of one core) | Peak RSS |
| --- | ---: | ---: | ---: | ---: | ---: |
| Cached slide | 45.29 | 22.15 ms | 30.92 ms | 20% | 52.6 MiB |
| Entrance | 45.31 | 22.35 ms | 26.93 ms | 26% | 60.9 MiB |
| Slide fade | 45.08 | 22.23 ms | 26.17 ms | 30% | 76.9 MiB |

While other builds were running on the same machine, the fade workload delivered 21.38 FPS.
Deck complexity and contention can move playback below the requested rate.

In a 1080p pipe test, suspending the reader for 500 ms left an in-flight frame. Once the
reader caught up, the next delivered frame jumped forward by about 520 ms of show time.
Closing the read end then ended the child process.

## Scope and limitations

The API is for trusted local clients and accepts caller-supplied file paths. For restricted file
automation continue to use MCP with its read and write roots. The MCP, GUI control, and static PNG
interfaces retain their existing protocols. The Rust engine also exposes
`deckcraft_engine::slideshow::Slideshow`, which accepts explicit elapsed time for deterministic
embedding and testing.

Clicks resolve shape actions and animation triggers. Text hyperlinks, audio, video playback,
animated GIF playback, slideshow ink, and presenter tools are outside this stream's scope. Morph
uses the renderer's slide-to-slide shape matching and can differ from the outgoing build state.
Rendering and pipe throughput depend on the deck and machine.
