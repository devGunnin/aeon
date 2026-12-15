"""Contact sheets and slowed loops from the frames of J and K held."""
import glob, os
from PIL import Image, ImageDraw, ImageFont
font = ImageFont.load_default(size=22)
os.makedirs('out/review/motion', exist_ok=True)
for label, d in (('before', 'fr/before/h5plain'), ('after', 'fr/h5plain')):
    fs = sorted(glob.glob(d + '/*.png')); assert len(fs) == 28, len(fs)
    ims = [Image.open(f).convert('RGB') for f in fs]
    w, h, pad = 360, 240, 6
    sheet = Image.new('RGB', (7*(w+pad)+pad, 4*(h+pad)+pad), '#888')
    for i, im in enumerate(ims):
        t = im.resize((w, h), Image.LANCZOS); g = ImageDraw.Draw(t)
        g.rectangle((0, h-28, 34, h), fill='#1c1d1b'); g.text((5, h-27), str(i+1), fill='#fff', font=font)
        sheet.paste(t, (pad+(i % 7)*(w+pad), pad+(i//7)*(h+pad)))
    sheet.save(f'out/review/motion/switch-{label}-28-frames.webp', quality=82)
    half = [im.resize((960, 640), Image.LANCZOS) for im in ims]
    half[0].save(f'out/review/motion/switch-{label}-slowed.webp', save_all=True, append_images=half[1:], duration=125, loop=0, quality=80)
