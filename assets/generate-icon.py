"""Regenerate the Performans monitor icon, using Python's standard library only."""
import math
import pathlib
import struct
import zlib

ROOT = pathlib.Path(__file__).parent
SIZES = [16, 24, 32, 48, 64, 128, 256]
POINTS = [(47, 133), (82, 133), (104, 92), (130, 160), (156, 113), (175, 133), (209, 133)]

def distance(x, y, a, b):
    dx, dy = b[0] - a[0], b[1] - a[1]
    t = max(0, min(1, ((x-a[0])*dx + (y-a[1])*dy)/(dx*dx+dy*dy)))
    return (x-a[0]-t*dx)**2 + (y-a[1]-t*dy)**2

def pixel(x, y):
    # Match the main panel's blue monitor / pulse glyph.
    qx, qy = max(abs(x-128)-91, 0), max(abs(y-121)-70, 0)
    outer = math.hypot(qx,qy) <= 22
    ix, iy = max(abs(x-128)-82, 0), max(abs(y-121)-61, 0)
    inner = math.hypot(ix,iy) <= 17
    if outer and not inner:
        return (0, 120, 212, 255)
    if inner:
        if any(distance(x,y,a,b) <= 8**2 for a,b in zip(POINTS,POINTS[1:])):
            return (65, 173, 255, 255)
        return (30, 30, 30, 255)
    return (0, 0, 0, 0)

def chunk(kind, data):
    return struct.pack(">I",len(data))+kind+data+struct.pack(">I",zlib.crc32(kind+data)&0xffffffff)

def png(size):
    rows = bytearray()
    aa = 3
    for y in range(size):
        rows.append(0)
        for x in range(size):
            samples = [pixel((x+(sx+.5)/aa)*256/size,(y+(sy+.5)/aa)*256/size)
                       for sy in range(aa) for sx in range(aa)]
            count = sum(p[3] for p in samples)
            rgb = [round(sum(p[c]*p[3] for p in samples)/count) if count else 0 for c in range(3)]
            rows.extend(rgb + [round(count/(aa*aa))])
    return b"\x89PNG\r\n\x1a\n"+chunk(b"IHDR",struct.pack(">IIBBBBB",size,size,8,6,0,0,0))+chunk(b"IDAT",zlib.compress(rows,9))+chunk(b"IEND",b"")

images = [png(s) for s in SIZES]
(ROOT/"performans.png").write_bytes(images[-1])
offset = 6+16*len(images)
ico = bytearray(struct.pack("<HHH",0,1,len(images)))
for size, data in zip(SIZES, images):
    ico.extend(struct.pack("<BBBBHHII",size%256,size%256,0,0,1,32,len(data),offset))
    offset += len(data)
for data in images:
    ico.extend(data)
(ROOT/"performans.ico").write_bytes(ico)
