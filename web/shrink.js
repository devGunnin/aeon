// A worker: turns a picked image into the small copies the app shows, away from the page's
// thread, which a large photo would stall.

const MAX_PIXELS = 120e6;
/** The transcript's copy: sharp at its largest on a dense screen, and cheap to paint. */
const PREVIEW_PX = { long: 1280, short: 480, most: 8192 };
/** Twice the composer tile's size in images.css. */
const TILE_PX = 136;

function draw(picture, width, height, from = [0, 0, picture.width, picture.height]) {
  const canvas = new OffscreenCanvas(Math.max(1, Math.round(width)), Math.max(1, Math.round(height)));
  const context = canvas.getContext("2d");
  context.imageSmoothingQuality = "high";
  context.drawImage(picture, ...from, 0, 0, canvas.width, canvas.height);
  return canvas;
}

async function shrink(file) {
  const full = await createImageBitmap(file).catch((cause) => {
    throw new Error("cannot be opened: it is damaged, or too large for this browser.", { cause });
  });
  if (full.width * full.height > MAX_PIXELS) throw new Error("is too large. Images can have up to 120 megapixels.");
  const [long, short] = [Math.max(full.width, full.height), Math.min(full.width, full.height)];
  const scale = Math.min(1, Math.max(PREVIEW_PX.long / long, PREVIEW_PX.short / short), PREVIEW_PX.most / long);
  const copy = draw(full, full.width * scale, full.height * scale);
  full.close();
  const side = Math.min(copy.width, copy.height);
  // A tall picture is told apart by its top.
  const tile = draw(copy, TILE_PX, TILE_PX, [(copy.width - side) / 2, 0, side, side]);
  return { preview: await copy.convertToBlob({ type: "image/webp", quality: 0.86 }), tile: tile.transferToImageBitmap() };
}

self.onmessage = async ({ data }) => {
  try {
    self.postMessage(await shrink(data));
  } catch (err) {
    self.postMessage({ error: err.message });
  }
};
