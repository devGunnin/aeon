import sys, zlib, struct, os, random
w, h, mode, out = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3], sys.argv[4]
def chunk(t, d): c = struct.pack(">I", len(d)) + t + d; return c + struct.pack(">I", zlib.crc32(t + d))
rows = []
for y in range(h):
    if mode == "noise": row = os.urandom(w * 3)
    else: row = bytes(((x * 255 // w), (y * 255 // h), 128)[i] for x in range(w) for i in range(3))
    rows.append(b"\0" + row)
open(out, "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(b"".join(rows), 1)) + chunk(b"IEND", b""))
