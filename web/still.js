// Shared by Aeon and Talk. Only the shelf may supply a page, never the app itself.
export function shelfUrl(origin, src) {
  if (!src || !origin || !URL.canParse(src, `${origin}/`)) return null;
  const base = new URL(origin);
  const url = new URL(src, `${origin}/`);
  return url.protocol === base.protocol && url.origin === base.origin ? url.href : null;
}

// Inline pages are drawings. A scriptable view belongs only in the full shelf.
export function stillPage(url, title, mode = "1") {
  const src = new URL(url);
  src.searchParams.set("still", mode);
  const page = document.createElement("iframe");
  page.setAttribute("sandbox", "");
  Object.assign(page, { title, referrerPolicy: "no-referrer", allow: "", loading: "lazy", inert: true, tabIndex: -1 });
  page.src = src.href;
  return page;
}
