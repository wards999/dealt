"""Draws the app icon. Run from the repo root: python tools/make_icons.py"""
import math, struct, zlib

def inside_round(x, y, r):
    cx, cy = min(max(x, r), 1 - r), min(max(y, r), 1 - r)
    return (x - cx) ** 2 + (y - cy) ** 2 <= r * r

def near_line(x, y, a, b, w):
    (ax, ay), (bx, by) = a, b
    t = max(0, min(1, ((x-ax)*(bx-ax) + (y-ay)*(by-ay)) / ((bx-ax)**2 + (by-ay)**2)))
    return (x-ax-t*(bx-ax))**2 + (y-ay-t*(by-ay))**2 <= w*w

ORANGE, PALE, WHITE = (180, 80, 27, 255), (246, 190, 140, 255), (255, 255, 255, 255)

def on_card(x, y, cx, cy, turn, w=.29, h=.205, r=.045):
    """Where a point is on a turned card, from -1 to 1 each way, or None."""
    a = math.radians(turn)
    dx, dy = x - cx, y - cy
    u, v = dx*math.cos(a) + dy*math.sin(a), dy*math.cos(a) - dx*math.sin(a)
    ex, ey = max(abs(u) - w + r, 0), max(abs(v) - h + r, 0)
    return (u/w, v/h) if ex*ex + ey*ey <= r*r and abs(u) <= w and abs(v) <= h else None

def color(x, y):
    """A mail dealt from a pile: an envelope lying across another card."""
    if not inside_round(x, y, .22):
        return (0, 0, 0, 0)
    front = on_card(x, y, .5, .56, -10)
    if front:
        u, v = front
        return ORANGE if near_line(u, v*.7, (-1.1, -.72), (0, .1), .085) or near_line(u, v*.7, (1.1, -.72), (0, .1), .085) else WHITE
    if on_card(x, y, .5, .56, -10, .33, .245, .08):
        return ORANGE
    return PALE if on_card(x, y, .53, .4, 12) else ORANGE

def png(size, s=4, edge=0):
    rows = b""
    for j in range(size):
        rows += b"\0"
        for i in range(size):
            px = [color(*(((k/size) - edge) / (1 - 2*edge) for k in (i+(a+.5)/s, j+(b+.5)/s))) for a in range(s) for b in range(s)]
            alpha = sum(p[3] for p in px)
            rgb = [sum(p[k]*p[3] for p in px)//alpha if alpha else 0 for k in range(3)]
            rows += bytes(rgb + [alpha // len(px)])
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")

images = {n: png(n) for n in (16, 32, 48, 64, 128, 256, 512)}
out = "src-tauri/icons/"
for name, n in (("32x32.png", 32), ("128x128.png", 128), ("128x128@2x.png", 256), ("icon.png", 512)):
    open(out + name, "wb").write(images[n])
open("core/src/sample-logo.png", "wb").write(images[64])
sizes = (16, 32, 48, 256)
offset, head, body = 6 + 16*len(sizes), struct.pack("<HHH", 0, 1, len(sizes)), b""
for n in sizes:
    head += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(images[n]), offset + len(body))
    body += images[n]
open(out + "icon.ico", "wb").write(head + body)
# Mac icons have an empty edge.
mac = {n: png(n, edge=.098) for n in (128, 256, 512)}
parts = b"".join(t + struct.pack(">I", len(mac[n]) + 8) + mac[n] for t, n in ((b"ic07", 128), (b"ic08", 256), (b"ic09", 512)))
open(out + "icon.icns", "wb").write(b"icns" + struct.pack(">I", len(parts) + 8) + parts)
