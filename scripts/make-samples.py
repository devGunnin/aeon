# Header-only PNGs padded with zeros: the daemon reads only the header.
import struct
def png(w,h,pad=0):
    b=b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"+struct.pack(">II",w,h)+bytes([8,2,0,0,0])
    return b+b"\0"*pad
n=len(png(10,10))
for name,size in (("pv6000000",6000000),("pv6000001",6000001),("pv30m",30_000_000),("img20m",20_000_000),("img20m1",20_000_001)):
    open(name+".png","wb").write(png(10,10,size-n))
open("tiny.png","wb").write(png(10,10)); open("mp120.png","wb").write(png(12000,10000)); open("mp120p1.png","wb").write(png(12001,10000))
