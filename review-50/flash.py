import sys,glob,numpy as np; from PIL import Image
def load(f,box): return np.asarray(Image.open(f).convert('L').crop(box) if box else Image.open(f).convert('L'),dtype=np.int16)
d=sys.argv[1]; box=tuple(map(int,sys.argv[2].split(','))) if len(sys.argv)>2 else None
fs=sorted(glob.glob(d+'/*.png')); im=[load(f,box) for f in fs]
for i in range(len(im)):
    ch=(abs(im[i]-im[i-1])>12).mean()*100 if i else 0
    fl=((abs(im[i]-im[i-1])>24)&(abs(im[i]-im[i+1])>24)&(abs(im[i+1]-im[i-1])<12)).mean()*100 if 0<i<len(im)-1 else 0
    ink=(abs(im[i]-np.median(im[i]))>24).mean()*100
    if ch>0.01 or i==0: print(fs[i][-7:-4],f'changed {ch:6.2f}%  one-frame {fl:5.2f}%  ink {ink:5.2f}%')
