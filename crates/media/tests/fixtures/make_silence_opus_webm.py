"""Generate silence-opus.webm using original packets and public WebM fields."""

from pathlib import Path
from struct import pack


def element(tag, payload):
    tag_bytes = tag.to_bytes((tag.bit_length() + 7) // 8, "big")
    size = len(payload)
    width = 1 if size < 127 else 2
    return tag_bytes + ((1 << (7 * width)) | size).to_bytes(width, "big") + payload


header = element(
    0x1A45DFA3,
    bytes.fromhex("42868101 42f78101 42f28104 42f38108 4282847765626d 42878104 42858102"),
)
app = b"Studio Fixture"
info = element(
    0x1549A966,
    element(0x2AD7B1, (1_000_000).to_bytes(3, "big"))
    + element(0x4489, pack(">d", 500))
    + element(0x4D80, app)
    + element(0x5741, app),
)
opus_head = b"OpusHead" + pack("<BBHIhB", 1, 1, 312, 48_000, 0, 0)
track = element(
    0xAE,
    bytes.fromhex("d78101 73c58101 838102 9c8100")
    + element(0x86, b"A_OPUS")
    + element(0x63A2, opus_head)
    + element(0x56AA, (6_500_000).to_bytes(3, "big"))
    + element(0x56BB, (80_000_000).to_bytes(4, "big"))
    + element(0xE1, element(0xB5, pack(">d", 48_000)) + element(0x9F, b"\x01")),
)
# One silent Opus frame every 20 ms. There is no video track.
blocks = b"".join(
    element(0xA3, pack(">BhB", 0x81, timestamp, 0x80) + b"\xf8\xff\xfe")
    for timestamp in range(0, 500, 20)
)
cluster = element(0x1F43B675, element(0xE7, b"\0") + blocks)
output = header + element(0x18538067, info + element(0x1654AE6B, track) + cluster)
Path(__file__).with_name("silence-opus.webm").write_bytes(output)
