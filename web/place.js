// The place being read in a Markdown file, carried to its next version.

const LISTS = ".asset-text .prose :is(ol, ul)";
/** Items to try as the reader's anchor, from the top of the view down. */
const CANDIDATES = 8;
/** How far from its old index a step is looked for. An edit above moves it by about its own size. */
const SEARCH_ITEMS = 10_000;

/** What a list says: an unchanged list is the same list wherever an edit moved it. */
const keyOf = (list) => `${list.tagName} ${list.textContent}`;

/** The items of `lists` in order, indexed without copying them: a long file has over a hundred thousand. */
function itemsOf(lists) {
  const ends = [];
  let length = 0;
  for (const list of lists) ends.push((length += list.childElementCount));
  return {
    length,
    at(index) {
      if (index < 0 || index >= length) return null;
      let [low, high] = [0, ends.length - 1];
      while (low < high) {
        const mid = (low + high) >> 1;
        if (ends[mid] > index) high = mid; else low = mid + 1;
      }
      return lists[low].children[index - (ends[low] - lists[low].childElementCount)];
    },
  };
}

/**
 * A skipped list starts at one line per item. Gives the lists of `next` the heights those of
 * `last` were measured at, or a skipped list above the reader shrinks to a fraction of its size.
 * A list that was edited, or cut elsewhere, takes the height of the one at its place, scaled by
 * item count. Returns what `anchorTo` needs, or null where `last` has no lists.
 */
export function carryHeights(last, next) {
  const before = Array.from(last.querySelectorAll(LISTS));
  if (!before.length) return null;
  const after = Array.from(next.querySelectorAll(LISTS));
  const heights = before.map((list) => list.getBoundingClientRect().height);
  const byText = new Map(before.map((list, i) => [keyOf(list), heights[i]]));
  after.forEach((list, i) => {
    const old = before[i];
    const scaled = old?.tagName === list.tagName && old.childElementCount > 0
      ? (heights[i] * list.childElementCount) / old.childElementCount : 0;
    const height = byText.get(keyOf(list)) ?? scaled;
    if (height > 0) list.style.containIntrinsicBlockSize = `auto ${height}px`;
  });
  return { before, items: itemsOf(after) };
}

/** The list items that reach into the visible part of `pane`, topmost first, with where each stands. */
function itemsAtTop(pane, lists) {
  const view = pane.getBoundingClientRect();
  const seen = [];
  let first = 0;
  for (const list of lists) {
    const box = list.getBoundingClientRect();
    if (box.top >= view.bottom) break;
    if (box.bottom > view.top) {
      for (const [at, item] of Array.from(list.children).entries()) {
        const rect = item.getBoundingClientRect();
        if (rect.bottom <= view.top) continue;
        if (rect.top >= view.bottom || seen.length === CANDIDATES) return seen;
        seen.push({
          index: first + at,
          text: item.textContent,
          before: item.previousElementSibling?.textContent ?? null,
          after: item.nextElementSibling?.textContent ?? null,
          offset: rect.top - view.top,
        });
      }
    }
    first += list.childElementCount;
  }
  return seen;
}

/** The item of `items` that `seen` was: the nearest with its text and its neighbours' text, else the nearest with its text. */
function counterpart(seen, items) {
  const at = Math.min(seen.index, items.length - 1);
  const text = (index) => items.at(index)?.textContent ?? null;
  let loose = null;
  for (let distance = 0; distance <= SEARCH_ITEMS && (at - distance >= 0 || at + distance < items.length); distance += 1) {
    for (const index of distance === 0 ? [at] : [at - distance, at + distance]) {
      if (text(index) !== seen.text) continue;
      if (text(index - 1) === seen.before && text(index + 1) === seen.after) return items.at(index);
      loose ??= items.at(index);
    }
  }
  return loose;
}

/** Where `item` stands in its view. A list still skipped has no boxes: draw it just long enough to be measured. */
function topOf(item) {
  if (item.getClientRects().length) return item.getBoundingClientRect().top;
  const skipped = [];
  for (let list = item.parentElement; list?.matches("ol, ul"); list = list.parentElement?.closest("ol, ul")) skipped.push(list);
  for (const list of skipped) list.style.contentVisibility = "visible";
  const { top } = item.getBoundingClientRect();
  for (const list of skipped) list.style.contentVisibility = "";
  return top;
}

/**
 * Scrolls `next` so the list item at the top of `last`, or the first below it that `next` still
 * has, is where it was. Without one, or from the top of the file, the place stays as it was.
 */
export function anchorTo(last, next, carried) {
  const [from, pane] = [last, next].map((view) => view.querySelector(".asset-text"));
  if (!from || !pane || from.scrollTop === 0) return;
  for (const seen of itemsAtTop(from, carried.before)) {
    const item = counterpart(seen, carried.items);
    if (!item) continue;
    const shift = topOf(item) - (pane.getBoundingClientRect().top + seen.offset);
    if (Math.abs(shift) >= 0.5) pane.scrollTop += shift;
    return;
  }
}
