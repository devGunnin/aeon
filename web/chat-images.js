// Images inside a message, and the viewer that shows one large. The bytes come from the asset
// origin; a name is only ever text.

import { assert, h, icon, iconButton } from "./dom.js";
import { state, subscribe } from "./state.js";

/** Past these shapes a picture is cropped in the transcript; the viewer shows it whole. */
const RATIOS = { tall: 0.5, wide: 3 };
/** Pictures not shown yet, with how to try again. */
const missing = new Map();

function picture(image, path, props) {
  return h("img", { alt: image.name, decoding: "async", crossorigin: "anonymous", draggable: "false",
    src: new URL(path, `${state.shelfLink.origin}/`).href, ...props });
}

function load(shot, image) {
  const later = () => missing.set(shot, () => load(shot, image));
  const fail = (why) => {
    shot.disabled = true;
    shot.title = why;
    shot.setAttribute("aria-label", `${image.name}: image unavailable`);
    shot.replaceChildren(icon("image", 22), h("span", {}, "Image unavailable"));
    later();
  };
  const { loaded, origin, error } = state.shelfLink;
  shot.disabled = !origin;
  if (!origin) {
    if (loaded) fail("Images cannot be shown at this address until asset_origin is set; the README has the steps.");
    else if (error) fail(`The address of the images could not be loaded: ${error}`);
    else later();
    return;
  }
  const img = picture(image, image.preview ?? image.src, {
    loading: "lazy",
    onload: () => { img.dataset.loaded = "yes"; },
    onerror: () => fail(`${image.name} could not be loaded.`),
  });
  shot.title = image.name;
  shot.setAttribute("aria-label", `Open ${image.name}`);
  shot.replaceChildren(img);
}

/** The images of one message. Their boxes have their final size before anything is loaded. */
export function messageImages(images) {
  assert(images.length > 0, "a message with images has one");
  const shots = images.map((image, index) => {
    const shot = h("button.shot", { type: "button", onclick: () => openViewer(images, index) });
    const ratio = Math.min(RATIOS.wide, Math.max(RATIOS.tall, image.width / image.height));
    shot.style.setProperty("--ratio", ratio);
    shot.style.setProperty("--width", `${image.width}px`);
    load(shot, image);
    return shot;
  });
  return h("div.shots", { dataset: { many: images.length > 1 ? "yes" : "no" } }, shots);
}

function openViewer(images, index) {
  assert(state.shelfLink.origin, "only a picture with an address can be opened");
  let at = index;
  const stage = h("div.viewer-stage");
  const place = h("span.count");
  const previous = iconButton("back", "Previous image", { onclick: () => step(-1) });
  const next = iconButton("next", "Next image", { onclick: () => step(1) });
  const original = h("a.icon-button", { target: "_blank", rel: "noopener noreferrer", title: "Open the original", "aria-label": "Open the original" }, icon("link"));
  const close = iconButton("close", "Close", { onclick: () => dialog.close() });
  const dialog = h("dialog.viewer", {}, stage, h("div.viewer-tools", {}, previous, place, next, original, close));

  function show() {
    const image = images[at];
    const box = h("div.viewer-picture", {}, image.preview && picture(image, image.preview, { alt: "" }));
    const full = picture(image, image.src, {
      onload: () => { full.dataset.loaded = "yes"; },
      onerror: () => box.append(h("p", {}, "The original could not be loaded.")),
    });
    box.append(full);
    box.style.setProperty("--ratio", image.width / image.height);
    box.style.setProperty("--width", `${image.width}px`);
    stage.replaceChildren(box);
    dialog.setAttribute("aria-label", image.name);
    original.href = full.src;
    place.textContent = `${at + 1} / ${images.length}`;
    for (const control of [previous, place, next]) control.hidden = images.length === 1;
    previous.disabled = at === 0;
    next.disabled = at === images.length - 1;
  }

  function step(by) {
    if (!images[at + by]) return;
    at += by;
    show();
  }

  dialog.addEventListener("keydown", (event) => {
    if (event.key === "ArrowLeft") step(-1);
    else if (event.key === "ArrowRight") step(1);
  });
  // Anywhere beside the picture and the buttons closes.
  dialog.addEventListener("click", (event) => {
    if (!event.target.closest(".viewer-picture, .viewer-tools")) dialog.close();
  });
  dialog.addEventListener("close", async () => {
    await Promise.allSettled(dialog.getAnimations().map((animation) => animation.finished));
    dialog.remove();
  });
  show();
  document.body.append(dialog);
  dialog.showModal();
}

function retry() {
  const waiting = [...missing];
  missing.clear();
  for (const [shot, again] of waiting) if (shot.isConnected) again();
}

subscribe("online", (online) => {
  if (online) retry();
});
let tried = state.shelfLink;
subscribe("assets", () => {
  const now = state.shelfLink;
  if (["loaded", "origin", "error"].some((key) => now[key] !== tried[key])) retry();
  tried = now;
});
