// A small Markdown renderer for what agents write. It builds DOM nodes and never parses
// HTML, so nothing an agent says can become markup. `#4` links to item 4; `PR #4` and
// `pull request #4` link to the GitHub PR when the repository is known, and never to an item.

import { assert, h } from "./dom.js";
import { state } from "./state.js";

const PR_REF = /^(?:PR|pull\s+request)\s*#(\d+)$/i;
const GITHUB_PR_URL = /^(https?:\/\/[^/\s]+\/[^/\s]+\/[^/\s]+)\/pull\/(\d+)(?:[/?#].*)?$/i;
const GITHUB_PR_URLS = /https?:\/\/[^/\s<>()]+\/[^/\s<>()]+\/[^/\s<>()]+\/pull\/\d+/gi;

// Each pattern has to fail within a bounded number of steps: agents write lines of any length.
// A label therefore ends at the next bracket of either kind, and an address has a longest size.
const INLINE_PATTERNS = [
  "(`[^`\\n]+`)",
  "(!\\[[^\\[\\]\\n]*\\]\\([^\\s)]{1,2000}\\))",
  "(\\*\\*[^*\\n]+\\*\\*)",
  "(\\*[^*\\s][^*\\n]*\\*)",
  "(\\[[^\\[\\]\\n]+\\]\\(https?:\\/\\/[^\\s)]{1,2000}\\))",
  "(https?:\\/\\/[^\\s<>()]*[^\\s<>().,;:!?'\"])",
  "(\\b(?:PR|pull\\s+request)\\s*#\\d+\\b)",
  "((?<![\\w&])#\\d+\\b)",
];
const INLINE = new RegExp(INLINE_PATTERNS.join("|"), "gi");
const BARE_SHELF_PATH = "(?:(?:\\./|/[^\\s<>()`\\[\\]]{1,2000}/)?\\.aeon/assets/"
  + "|(?:\\$AEON_HOME|/[^\\s<>()`\\[\\]]{1,2000})/assets/(?:orchestrator|[1-9]\\d*)/)";
const FILE_CHAR = "\\p{L}\\p{M}\\p{N}_\\-";
const FILE_NAME = `[${FILE_CHAR}][${FILE_CHAR}.]{0,255}\\.[${FILE_CHAR}]{1,32}`;
const NAME_START = "(?<![^\\s([{<>'\"*])";
const NAME_END = "(?=$|[\\s)\\]}<>'\"*]|[.,;:!?]{1,3}(?:$|[\\s)\\]}<>'\"*]))";
const INLINE_ASSETS = new RegExp([
  "!?\\[[^\\[\\]\\n]*\\]\\((?:<[^<>\\n]{1,2000}>|[^)\\n]{0,2000})\\)",
  ...INLINE_PATTERNS,
  NAME_START + BARE_SHELF_PATH + "[^\\s<>()`\\[\\]]{0,1999}[^\\s<>()`\\[\\].,;:!?'\"*]" + NAME_END,
  NAME_START + FILE_NAME + NAME_END,
].join("|"), "giu");

const FENCE = /^\s*```/;
const HEADING = /^(#{1,4})\s+(.*)$/;
const BULLET = /^\s*[-*+]\s+(.*)$/;
const NUMBERED = /^\s*\d+[.)]\s+(.*)$/;
const QUOTE = /^\s*>\s?(.*)$/;
const RULE = /^\s*([-*_])(\s*\1){2,}\s*$/;
const TABLE_ROW = /^\s*\|.*\|\s*$/;
/** For a trimmed line. */
const TABLE_DIVIDER = /^(\|\s*)?:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)*\|?$/;
const MAX_QUOTE_DEPTH = 8;
/** Source that is rendered in one go: some milliseconds of work, whatever it says. */
const PART_CHARS = 8 * 1024;
const LONG_LINE = new RegExp(`.{1,${PART_CHARS}}`, "gsu");

/** A link that leaves the app. Anything but http(s) stays text: no `javascript:` link. */
function external(href, label) {
  assert(typeof href === "string" && typeof label === "string", "a link has a target and a label");
  if (!/^https?:\/\/[^\s]+$/i.test(href)) return document.createTextNode(label);
  return h("a", { href, target: "_blank", rel: "noopener noreferrer" }, label);
}

function parsePrUrl(url) {
  const match = typeof url === "string" ? url.match(GITHUB_PR_URL) : null;
  return match ? { base: match[1], number: match[2], url: `${match[1]}/pull/${match[2]}` } : null;
}

/** Every GitHub PR that the items of `repo` name, or without one those in `text` too. */
function knownPrs(repo, text) {
  const urls = new Map();
  const bases = new Set();
  const repos = new Set();
  const record = (url) => {
    const parsed = parsePrUrl(url);
    if (!parsed) return;
    bases.add(parsed.base);
    if (!urls.has(parsed.number)) urls.set(parsed.number, new Set());
    urls.get(parsed.number).add(parsed.url);
  };
  for (const item of state.items.values()) {
    if (repo !== null && item.repo !== repo) continue;
    if (item.repo) repos.add(item.repo);
    record(item.pr_url);
    record(item.onto_pr?.url);
  }
  if (repo === null) {
    for (const match of text.matchAll(GITHUB_PR_URLS)) record(match[0]);
  }
  return { urls, bases, repos };
}

/** Resolves a PR number to a GitHub PR URL when unambiguous, else null. */
function prUrl(number, context) {
  const repo = context.repo ?? null;
  // Looked up once for a whole text: it can hold any number of references.
  context.prs ??= knownPrs(repo, context.text);
  const { urls, bases, repos } = context.prs;
  const exact = urls.get(number) ?? new Set();
  if (exact.size === 1) return [...exact][0];
  if (exact.size > 1) return null;
  if (bases.size === 1 && (repo !== null || repos.size <= 1)) return `${[...bases][0]}/pull/${number}`;
  return null;
}

/** The options of a whole text, passed on to its parts; made from the caller's at the top. */
function contextOf(text, options) {
  return options.text === undefined ? { ...options, text } : options;
}

/** `options.image` turns a picture's path into an element; without it the picture is a link. */
function picture(token, options) {
  const split = token.indexOf("](");
  const label = token.slice(2, split);
  const target = token.slice(split + 2, -1);
  const path = options.asset ? target.replace(/^<(.*)>$/, "$1") : target;
  const shown = options.image?.(path, label);
  if (shown) return shown;
  const fallback = /^https?:\/\/[^\s]+$/i.test(path)
    ? h("span", {}, "!", external(path, label || path)) : document.createTextNode(token);
  return options.asset?.(path, label, fallback, true) ?? fallback;
}

function inlineToken(token, options) {
  if (token.startsWith("`")) {
    const path = token.slice(1, -1);
    const code = h("code", {}, path);
    return options.asset?.(path, "", code, false) ?? code;
  }
  if (token.startsWith("![")) return picture(token, options);
  if (token.startsWith("**")) return h("strong", {}, inline(token.slice(2, -2), options));
  if (token.startsWith("*")) return h("em", {}, inline(token.slice(1, -1), options));
  if (token.startsWith("[")) {
    // The first `](`: a label holds no `]`, while a URL may hold another `](`.
    const split = token.indexOf("](");
    const path = token.slice(split + 2, -1).replace(/^<(.*)>$/, "$1");
    const label = token.slice(1, split);
    const link = /^https?:\/\//i.test(path) ? external(path, label) : document.createTextNode(token);
    return options.asset?.(path, label, link, true) ?? link;
  }
  const pr = token.match(PR_REF);
  if (pr) {
    const href = prUrl(pr[1], options);
    return href ? external(href, token) : document.createTextNode(token);
  }
  if (token.startsWith("#")) return h("a.item-ref.ref", { href: `#/item/${token.slice(1)}` }, token);
  const link = external(token, token);
  return options.asset?.(token, "", link, /^https?:/i.test(token)) ?? link;
}

/** One line of text with code, emphasis, links and item references. */
export function inline(text, options = {}) {
  assert(typeof text === "string", "inline() renders a string");
  const context = contextOf(text, options);
  const fragment = document.createDocumentFragment();
  let from = 0;
  for (const match of text.matchAll(context.asset ? INLINE_ASSETS : INLINE)) {
    let start = match.index;
    while (context.asset && text[start - 1] === "\\") start -= 1;
    const escaped = (match.index - start) % 2 === 1;
    fragment.append(text.slice(from, match.index), escaped ? match[0] : inlineToken(match[0], context));
    from = match.index + match[0].length;
  }
  fragment.append(text.slice(from));
  return fragment;
}

function takeWhile(lines, start, test) {
  let end = start;
  while (end < lines.length && test(lines[end])) end += 1;
  return end;
}

function codeBlock(lines, start) {
  const close = takeWhile(lines, start + 1, (line) => !FENCE.test(line));
  const block = h("pre", {}, h("code", {}, lines.slice(start + 1, close).join("\n")));
  return [block, Math.min(close + 1, lines.length)];
}

function list(lines, start, pattern, tag, options) {
  const items = [];
  let index = start;
  while (index < lines.length && lines[index].trim() !== "") {
    const item = lines[index].match(pattern);
    // A line that starts no new item continues the one before it.
    if (item) items.push(item[1]);
    else if (/^\s+\S/.test(lines[index])) items[items.length - 1] += ` ${lines[index].trim()}`;
    else break;
    index += 1;
  }
  const first = tag === "ol" ? Number.parseInt(lines[start], 10) : 1;
  return [h(tag, { start: first === 1 ? null : first }, items.map((text) => h("li", {}, inline(text, options)))), index];
}

function cells(line) {
  return line.trim().replace(/^\||\|$/g, "").split("|").map((cell) => cell.trim());
}

function table(lines, start, options) {
  const end = takeWhile(lines, start + 2, (line) => TABLE_ROW.test(line));
  const row = (line, tag) => h("tr", {}, cells(line).map((cell) => h(tag, {}, inline(cell, options))));
  const body = lines.slice(start + 2, end).map((line) => row(line, "td"));
  const built = h("table", {}, h("thead", {}, row(lines[start], "th")), h("tbody", {}, body));
  return [h("div.table-scroll", {}, built), end];
}

function isBlockStart(line) {
  const patterns = [FENCE, HEADING, BULLET, NUMBERED, QUOTE, RULE, TABLE_ROW];
  return line.trim() === "" || patterns.some((pattern) => pattern.test(line));
}

function block(lines, index, depth, options) {
  const line = lines[index];
  if (FENCE.test(line)) return codeBlock(lines, index);
  const heading = line.match(HEADING);
  if (heading) return [h(`h${heading[1].length + 1}`, {}, inline(heading[2], options)), index + 1];
  if (RULE.test(line)) return [h("hr"), index + 1];
  if (BULLET.test(line)) return list(lines, index, BULLET, "ul", options);
  if (NUMBERED.test(line)) return list(lines, index, NUMBERED, "ol", options);
  if (TABLE_ROW.test(line) && TABLE_DIVIDER.test((lines[index + 1] ?? "").trim())) return table(lines, index, options);
  // Past the depth limit a quote is shown as it was written: recursion stays bounded.
  if (QUOTE.test(line) && depth < MAX_QUOTE_DEPTH) {
    const end = takeWhile(lines, index, (each) => QUOTE.test(each));
    const quoted = lines.slice(index, end).map((each) => each.match(QUOTE)[1]);
    return [h("blockquote", {}, renderMarkdown(quoted.join("\n"), depth + 1, options)), end];
  }
  const end = takeWhile(lines, index + 1, (each) => !isBlockStart(each));
  return [h("p", {}, inline(lines.slice(index, end).join("\n"), options)), end];
}

function renderMarkdown(text, depth, options) {
  assert(typeof text === "string", "markdown() renders a string");
  assert(depth >= 0 && depth <= MAX_QUOTE_DEPTH, "quotes nest only so deep");
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  const fragment = document.createDocumentFragment();
  let index = 0;
  while (index < lines.length) {
    if (lines[index].trim() === "") {
      index += 1;
      continue;
    }
    const [element, next] = block(lines, index, depth, options);
    assert(next > index, "every block consumes at least one line");
    fragment.append(element);
    index = next;
  }
  return fragment;
}

/** Renders Markdown text as a fragment of block elements. */
export function markdown(text, options = {}) {
  return renderMarkdown(text, 0, contextOf(text, options));
}

/**
 * Cuts `text` between blocks, into parts of some PART_CHARS. A block longer than that is cut
 * between its lines: a table then repeats its head, and code goes on in a block of its own.
 */
function* partsOf(text) {
  const lines = text.replace(/\r\n?/g, "\n").split("\n")
    .flatMap((line) => (line.length > PART_CHARS ? line.match(LONG_LINE) : [line]));
  let part = [];
  let size = 0;
  let fenced = false;
  let head = [];
  const add = (line) => {
    part.push(line);
    size += line.length + 1;
  };
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    const fence = FENCE.test(line);
    const row = !fenced && TABLE_ROW.test(line);
    const full = fenced ? size >= 4 * PART_CHARS && !fence
      : size >= 2 * PART_CHARS || (size >= PART_CHARS && isBlockStart(line));
    if (full) {
      if (fenced) part.push("```");
      yield part.join("\n");
      part = fenced ? ["```"] : row ? [...head] : [];
      size = 0;
    }
    add(line);
    if (fence) fenced = !fenced;
    if (!row) head = [];
    else if (head.length === 0 && TABLE_DIVIDER.test((lines[index + 1] ?? "").trim())) {
      index += 1;
      add(lines[index]);
      head = [line, lines[index]];
    }
  }
  yield part.join("\n");
}

/** Adds Markdown of any length to `host` in steps, for the caller to take one at a time. */
export function* addMarkdown(host, text, options = {}) {
  const context = contextOf(text, options);
  let nextNumber = null;
  for (const part of partsOf(text)) {
    const blocks = renderMarkdown(part, 0, context);
    // Markdown often uses "1." for every item. Keep counting across a cut within a list.
    const first = blocks.firstElementChild;
    if (nextNumber !== null && first?.matches("ol") && NUMBERED.test(part.split("\n", 1)[0])) {
      first.start = nextNumber;
    }
    const last = blocks.lastElementChild;
    nextNumber = last?.matches("ol") && !/\n[^\S\n]*$/.test(part) ? last.start + last.childElementCount : null;
    for (const list of blocks.querySelectorAll("ol, ul")) {
      // Reserve the height and marker width of lists whose layout is deferred.
      list.style.setProperty("--items", list.childElementCount);
      if (list.matches("ol")) list.style.setProperty("--digits", String(list.start + list.childElementCount - 1).length);
    }
    host.append(blocks);
    yield;
  }
}
