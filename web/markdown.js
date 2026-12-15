// A small Markdown renderer for what agents write. It builds DOM nodes and never parses
// HTML, so nothing an agent says can become markup. `#4` links to item 4; `PR #4` and
// `pull request #4` link to the GitHub PR when the repository is known, and never to an item.

import { assert, h } from "./dom.js";
import { state } from "./state.js";

const PR_REF = /^(?:PR|pull\s+request)\s*#(\d+)$/i;
const GITHUB_PR_URL = /^(https?:\/\/[^/\s]+\/[^/\s]+\/[^/\s]+)\/pull\/(\d+)(?:[/?#].*)?$/i;
const GITHUB_PR_URLS = /https?:\/\/[^/\s<>()]+\/[^/\s<>()]+\/[^/\s<>()]+\/pull\/\d+/gi;

const INLINE = new RegExp(
  [
    "(`[^`\\n]+`)",
    "(!\\[[^\\]\\n]*\\]\\([^\\s)]+\\))",
    "(\\*\\*[^*\\n]+\\*\\*)",
    "(\\*[^*\\s][^*\\n]*\\*)",
    "(\\[[^\\]\\n]+\\]\\(https?:\\/\\/[^\\s)]+\\))",
    "(https?:\\/\\/[^\\s<>()]*[^\\s<>().,;:!?'\"])",
    "(\\b(?:PR|pull\\s+request)\\s*#\\d+\\b)",
    "((?<![\\w&])#\\d+\\b)",
  ].join("|"),
  "gi",
);

const FENCE = /^\s*```/;
const HEADING = /^(#{1,4})\s+(.*)$/;
const BULLET = /^\s*[-*+]\s+(.*)$/;
const NUMBERED = /^\s*\d+[.)]\s+(.*)$/;
const QUOTE = /^\s*>\s?(.*)$/;
const RULE = /^\s*([-*_])(\s*\1){2,}\s*$/;
const TABLE_ROW = /^\s*\|.*\|\s*$/;
const TABLE_DIVIDER = /^\s*\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)*\|?\s*$/;
const MAX_QUOTE_DEPTH = 8;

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

/** Resolves a PR number to a GitHub PR URL when unambiguous, else null. */
function prUrl(number, { repo = null, text = "" } = {}) {
  const exact = new Set();
  const bases = new Set();
  const repos = new Set();
  const record = (url) => {
    const parsed = parsePrUrl(url);
    if (!parsed) return;
    bases.add(parsed.base);
    if (parsed.number === number) exact.add(parsed.url);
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
  if (exact.size === 1) return [...exact][0];
  if (exact.size > 1) return null;
  if (bases.size === 1 && (repo !== null || repos.size <= 1)) return `${[...bases][0]}/pull/${number}`;
  return null;
}

/** `options.image` turns a picture's path into an element; without it the picture is a link. */
function picture(token, options) {
  const split = token.indexOf("](");
  const [label, path] = [token.slice(2, split), token.slice(split + 2, -1)];
  const shown = options.image?.(path, label);
  if (shown) return shown;
  if (!/^https?:/i.test(path)) return document.createTextNode(token);
  const fragment = document.createDocumentFragment();
  fragment.append("!", external(path, label || path));
  return fragment;
}

function inlineToken(token, options) {
  if (token.startsWith("`")) return h("code", {}, token.slice(1, -1));
  if (token.startsWith("![")) return picture(token, options);
  if (token.startsWith("**")) return h("strong", {}, inline(token.slice(2, -2), options));
  if (token.startsWith("*")) return h("em", {}, inline(token.slice(1, -1), options));
  if (token.startsWith("[")) {
    // The first `](`: a label holds no `]`, while a URL may hold another `](`.
    const split = token.indexOf("](");
    return external(token.slice(split + 2, -1), token.slice(1, split));
  }
  const pr = token.match(PR_REF);
  if (pr) {
    const href = prUrl(pr[1], options);
    return href ? external(href, token) : document.createTextNode(token);
  }
  if (token.startsWith("#")) return h("a.item-ref.ref", { href: `#/item/${token.slice(1)}` }, token);
  return external(token, token);
}

/** One line of text with code, emphasis, links and item references. */
export function inline(text, options = {}) {
  assert(typeof text === "string", "inline() renders a string");
  const context = options.text === undefined ? { ...options, text } : options;
  const fragment = document.createDocumentFragment();
  let from = 0;
  for (const match of text.matchAll(INLINE)) {
    fragment.append(text.slice(from, match.index), inlineToken(match[0], context));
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
  return [h(tag, {}, items.map((text) => h("li", {}, inline(text, options)))), index];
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
  if (TABLE_ROW.test(line) && TABLE_DIVIDER.test(lines[index + 1] ?? "")) return table(lines, index, options);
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
  const context = options.text === undefined ? { ...options, text } : options;
  return renderMarkdown(text, 0, context);
}
