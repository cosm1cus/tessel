"""Draw the program icons (assets/icons/*.ico) with the standard library only.

    python tools/make-icons.py

tessel.ico: three tiles (one tall, two stacked) on a dark rounded square, in the neon accent gradient.
files.ico: a folder in the same colors. Every size is drawn on its own (4x supersampled), stored as PNG.
"""
import os
import struct
import zlib

SIZES = [16, 20, 24, 32, 40, 48, 64, 256]
BG = (22, 22, 32)
EDGE = (60, 60, 86)
C1 = (0, 229, 255)  # cyan
C2 = (178, 102, 255)  # violet


def rrect(x, y, x0, y0, x1, y1, r):
    """Is (x, y) inside the rounded rectangle?"""
    if x < x0 or x > x1 or y < y0 or y > y1:
        return False
    cx = min(max(x, x0 + r), x1 - r)
    cy = min(max(y, y0 + r), y1 - r)
    return (x - cx) ** 2 + (y - cy) ** 2 <= r * r


def mix(a, b, t):
    return tuple(round(a[i] + (b[i] - a[i]) * t) for i in range(3))


def tessel(u, v):
    """Color of the point (u, v) in 0..1, or None (transparent)."""
    if not rrect(u, v, 0.02, 0.02, 0.98, 0.98, 0.2):
        return None
    if not rrect(u, v, 0.05, 0.05, 0.95, 0.95, 0.17):
        return EDGE
    g, r = 0.06, 0.06
    tiles = [(0.17, 0.17, 0.5 - g / 2, 0.83), (0.5 + g / 2, 0.17, 0.83, 0.5 - g / 2), (0.5 + g / 2, 0.5 + g / 2, 0.83, 0.83)]
    for (x0, y0, x1, y1) in tiles:
        if rrect(u, v, x0, y0, x1, y1, r):
            return mix(C1, C2, (u + v) / 2)
    return BG


def files(u, v):
    tab = rrect(u, v, 0.08, 0.16, 0.48, 0.4, 0.07) or (0.08 <= u <= 0.56 and 0.3 <= v <= 0.4)
    body = rrect(u, v, 0.08, 0.28, 0.92, 0.86, 0.09)
    if not (tab or body):
        return None
    front = rrect(u, v, 0.08, 0.38, 0.92, 0.86, 0.09)
    c = mix(C1, C2, (u + v) / 2)
    if front:
        return c
    return mix(c, BG, 0.45)


def render(fn, n):
    ss = 4
    rows = []
    for y in range(n):
        row = bytearray([0])
        for x in range(n):
            acc = [0, 0, 0, 0]
            for sy in range(ss):
                for sx in range(ss):
                    c = fn((x + (sx + 0.5) / ss) / n, (y + (sy + 0.5) / ss) / n)
                    if c is not None:
                        acc[0] += c[0]
                        acc[1] += c[1]
                        acc[2] += c[2]
                        acc[3] += 1
            k = acc[3]
            if k:
                row += bytes([acc[0] // k, acc[1] // k, acc[2] // k, 255 * k // (ss * ss)])
            else:
                row += bytes(4)
        rows.append(bytes(row))
    return png(n, n, b"".join(rows))


def png(w, h, raw):
    def chunk(t, d):
        c = struct.pack(">I", len(d)) + t + d
        return c + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def ico(fn, path):
    images = [render(fn, n) for n in SIZES]
    head = struct.pack("<HHH", 0, 1, len(images))
    off = 6 + 16 * len(images)
    dirs = b""
    for n, data in zip(SIZES, images):
        dirs += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(data), off)
        off += len(data)
    with open(path, "wb") as f:
        f.write(head + dirs + b"".join(images))
    print(path, os.path.getsize(path), "bytes")


if __name__ == "__main__":
    out = os.path.join(os.path.dirname(__file__), "..", "assets", "icons")
    os.makedirs(out, exist_ok=True)
    ico(tessel, os.path.join(out, "tessel.ico"))
    ico(files, os.path.join(out, "files.ico"))
