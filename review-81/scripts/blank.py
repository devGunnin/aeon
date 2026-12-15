"""blank.py DIR: frames whose card pane holds (almost) nothing, of all frames."""
import sys, glob, numpy as np
from PIL import Image
for d in sys.argv[1:]:
    ink = []
    for f in sorted(glob.glob(d + '/*.png')):
        a = np.asarray(Image.open(f).convert('L'), dtype=np.int16)[:, 620:1400]
        ink.append((abs(a - np.median(a)) > 24).mean() * 100)
    blank = [i for i, v in enumerate(ink) if v < 0.2]
    print(d.split('/')[-1], f'{len(blank)} of {len(ink)} blank', [round(v, 1) for v in ink])
