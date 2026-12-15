// Images on their way out: picked, pasted or dropped, shown small in the composer until sent.

import { assert, EASE, fileSize, h, iconButton, still } from "./dom.js";

/** The daemon refuses with the same limits (src/chat_images.rs). */
const MAX_IMAGES = 8;
const MAX_BYTES = 20e6;
const NAME_CHARS = 80;
const TYPES = ["image/png", "image/jpeg", "image/webp", "image/gif"];

/** The file's name in a reason. One from a website can be any length: its middle is left out. */
function named(file) {
  const chars = Array.from(file.name);
  return `“${chars.length > NAME_CHARS ? `${chars.slice(0, NAME_CHARS - 20).join("")}…${chars.slice(-19).join("")}` : file.name}”`;
}

/** "“a.pdf”, “b.svg”, “c.txt” and 4 more". */
function listed(names) {
  const shown = names.slice(0, 3).join(", ");
  return names.length > 3 ? `${shown} and ${names.length - 3} more` : shown;
}

/** Goes by the first bytes: a name or a type from the system can be wrong. */
async function isImage(file) {
  try {
    const head = String.fromCharCode(...new Uint8Array(await file.slice(0, 12).arrayBuffer()));
    return ["\x89PNG", "\xff\xd8\xff", "GIF8"].some((magic) => head.startsWith(magic)) ||
      (head.startsWith("RIFF") && head.endsWith("WEBP"));
  } catch {
    // A dropped folder arrives as a file that cannot be read: it is refused like one.
    return false;
  }
}

/** Small copies of the image. A worker of its own frees the memory a large photo took. */
async function shrink(file) {
  const worker = new Worker(new URL("shrink.js", import.meta.url));
  try {
    const { error, preview, tile } = await new Promise((resolve, reject) => {
      worker.onmessage = (event) => resolve(event.data);
      worker.onerror = () => reject(new Error("could not be prepared by this browser."));
      worker.postMessage(file);
    });
    if (error) throw new Error(error);
    const canvas = h("canvas", { width: tile.width, height: tile.height });
    canvas.getContext("bitmaprenderer").transferFromImageBitmap(tile);
    return { preview, canvas };
  } finally {
    worker.terminate();
  }
}

/** The images a paste carries. Text copied from an office app brings a picture of itself along. */
function pastedFiles(data) {
  const files = [...data.files];
  const text = data.getData("text/plain").trim();
  return text && !files.some((file) => text.includes(file.name)) ? [] : files;
}

const carriesFiles = (event) => event.dataTransfer?.types.includes("Files") ?? false;

/** Opens the system's file picker and hands over what was chosen. */
export function attachButton(onFiles) {
  const picker = h("input", { type: "file", accept: TYPES.join(","), multiple: true, hidden: true, onchange: () => {
    onFiles([...picker.files]);
    // Choosing the same file again is a change too.
    picker.value = "";
  } });
  return h("span.attach", {}, iconButton("image", "Attach images", { onclick: () => picker.click() }), picker);
}

/** The images the message in `field` carries. `onChange` runs when one comes or goes. */
export function createAttachments(field, onChange) {
  const tray = h("ul.attachments", { "aria-label": "Attached images", hidden: true });
  const reasons = h("div", { role: "alert" });
  const refusals = h("div.refusals", { hidden: true }, reasons, iconButton("close", "Dismiss", { onclick: () => {
    excuse();
    focusField();
  } }));
  /** What was refused so far, and the reasons a held message waits with. */
  let refused = 0;
  let held = [];
  let items = [];
  let adding = Promise.resolve();
  let sorting = 0;
  /** A message waits for its images: a refusal now decides about it and has to stay. */
  let taking = false;
  let preparing = Promise.resolve();

  function changed() {
    tray.hidden = items.length === 0;
    onChange();
  }

  function refuse(reason) {
    refused += 1;
    refusals.hidden = false;
    reasons.append(h("p", {}, reason));
  }

  function excuse() {
    held = [];
    excuseRest();
  }

  /** Attaching more makes way for new reasons, but a held message keeps its own. */
  function excuseRest() {
    for (const reason of [...reasons.children]) if (!held.includes(reason)) reason.remove();
    refusals.hidden = held.length === 0;
  }

  /** Typing goes on after a click or a drop. On touch this would raise the keyboard. */
  function focusField() {
    if (!window.matchMedia("(pointer: coarse)").matches) field.focus({ preventScroll: true });
  }

  function remove(item) {
    items = items.filter((each) => each !== item);
    const drop = () => {
      item.el.remove();
      changed();
    };
    // Still there for its fade, but no longer part of the message.
    item.el.inert = true;
    if (still() || !item.el.isConnected) return drop();
    const fade = item.el.animate([{}, { opacity: 0, transform: "scale(.9)", width: 0, marginRight: "-10px" }], { duration: 160, easing: EASE });
    fade.finished.then(drop, drop);
    onChange();
  }

  /** False when the image was refused. One removed meanwhile is nobody's concern. */
  async function prepare(item) {
    if (!items.includes(item)) return true;
    try {
      const { preview, canvas } = await shrink(item.file);
      if (!items.includes(item)) return true;
      item.preview = preview;
      item.el.prepend(canvas);
      return true;
    } catch (err) {
      if (!items.includes(item)) return true;
      refuse(`${named(item.file)} ${err.message}`);
      remove(item);
      return false;
    }
  }

  /** The browser reads the file again to send it, and fails without saying which one is gone. */
  async function isStillThere(item) {
    try {
      await item.file.slice(-1).arrayBuffer();
      return true;
    } catch {
      refuse(`${named(item.file)} was changed or removed after it was attached. Attach it again to send it.`);
      remove(item);
      return false;
    }
  }

  function place(file) {
    const item = { file, preview: null, going: false };
    item.el = h("li", { title: file.name }, iconButton("close", `Remove ${file.name}`, { onclick: (event) => {
      remove(item);
      // From the keyboard, the next one can go at once.
      const next = event.detail === 0 && tray.querySelector("li:not([inert]) button");
      if (next) next.focus();
      else focusField();
    } }));
    items.push(item);
    tray.append(item.el);
    // One at a time: several large photos decoded at once can exhaust a phone.
    item.ready = preparing.then(() => prepare(item));
    preparing = item.ready;
  }

  async function sort(files) {
    const known = await Promise.all(files.map(isImage));
    const left = { type: [], size: [], count: [] };
    files.forEach((file, index) => {
      if (!known[index]) left.type.push(named(file));
      else if (file.size > MAX_BYTES) left.size.push(`${named(file)} (${fileSize(file.size)})`);
      else if (items.filter((item) => !item.going).length < MAX_IMAGES) place(file);
      else left.count.push(named(file));
    });
    if (left.type.length > 0) refuse(`Only PNG, JPEG, WebP and GIF images can be attached, not ${listed(left.type)}.`);
    if (left.size.length > 0) refuse(`An image can have up to 20 MB. Too large: ${listed(left.size)}.`);
    if (left.count.length > 0) refuse(`A message takes up to ${MAX_IMAGES} images. Left out: ${listed(left.count)}.`);
  }

  function add(files) {
    if (files.length === 0) return;
    if (!taking) excuseRest();
    focusField();
    sorting += 1;
    adding = adding.then(() => sort(files)).finally(() => {
      sorting -= 1;
      changed();
    });
  }

  /** Shows `going` as on their way, or as waiting in the tray again. */
  function mark(going, on) {
    for (const item of going) {
      item.going = on;
      item.el.inert = on;
      item.el.toggleAttribute("data-sending", on);
    }
  }

  /**
   * The images attached by now, once they are ready to send; those added later wait for the next
   * message. Null when one of these is refused: whether to send the rest is the operator's choice.
   */
  async function take() {
    // What was refused so far has been read.
    excuse();
    taking = true;
    const before = refused;
    try {
      await adding;
      // Images back from a failed send can meet others attached meanwhile.
      const extra = items.length - MAX_IMAGES;
      if (extra > 0) refuse(`A message takes up to ${MAX_IMAGES} images. Remove ${extra} to send this one.`);
      const accepted = refused === before;
      const going = [...items];
      mark(going, true);
      const ready = await Promise.all(going.map(async (item) => await item.ready && await isStillThere(item)));
      if (accepted && ready.every(Boolean)) return going;
      mark(going.filter((item) => items.includes(item)), false);
      held = [...reasons.children];
      return null;
    } finally {
      taking = false;
    }
  }

  return {
    tray, refusals, add, take,
    isEmpty: () => items.length === 0 && sorting === 0,
    /** Back from a failed send. */
    putBack: (images) => mark(images, false),
    clear(sent) {
      items = items.filter((item) => !sent.includes(item));
      for (const { el } of sent) el.remove();
      changed();
    },
    /** For pastes anywhere on the page. Another field's are its own, and a covered chat takes none.
     *  A modal dialog covers the chat without making it inert. */
    onPaste(event) {
      const other = event.target.closest?.("input, textarea, select, [contenteditable]") ?? field;
      if (other !== field || field.closest("[inert]") || document.querySelector("dialog:modal")) return;
      const files = pastedFiles(event.clipboardData);
      if (files.length === 0) return;
      event.preventDefault();
      add(files);
    },
    /** Takes files dropped anywhere on `area`; `mark` shows where they will land. */
    acceptDrops(area, mark) {
      const lit = (on) => mark.toggleAttribute("data-drop", on);
      area.addEventListener("dragover", (event) => {
        if (!carriesFiles(event)) return;
        event.preventDefault();
        event.dataTransfer.dropEffect = "copy";
        lit(true);
      });
      area.addEventListener("dragleave", (event) => {
        if (!area.contains(event.relatedTarget)) lit(false);
      });
      area.addEventListener("drop", (event) => {
        lit(false);
        if (!carriesFiles(event)) return;
        event.preventDefault();
        add([...event.dataTransfer.files]);
      });
    },
  };
}

/** The message as the daemon takes it: each image followed by its small copy. */
export function imageForm(text, images) {
  assert(images.length > 0 && images.every((image) => image.preview), "every image is ready to send");
  const form = new FormData();
  form.append("text", text);
  for (const { file, preview } of images) {
    form.append("image", file, file.name);
    form.append("preview", preview, "preview");
  }
  return form;
}

/** A file dropped beside the target would otherwise replace the app, and the draft with it. */
export function ignoreStrayDrops() {
  for (const type of ["dragover", "drop"]) {
    window.addEventListener(type, (event) => {
      if (event.defaultPrevented || !carriesFiles(event)) return;
      event.preventDefault();
      event.dataTransfer.dropEffect = "none";
    });
  }
}
