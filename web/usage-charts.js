// The Usage tab's two charts, drawn as SVG at the plot's real width.

import { assert, cost, h, tokens } from "./dom.js";

const SVG_NS = "http://www.w3.org/2000/svg";
const PAD = { top: 12, right: 12, bottom: 26, left: 44 };
const GAP_SECS = 3 * 3600;
const SERIES = 4;

function svg(tag, attrs = {}, ...children) {
  const el = document.createElementNS(SVG_NS, tag);
  for (const [key, value] of Object.entries(attrs)) el.setAttribute(key, value);
  el.append(...children);
  return el;
}

function dayLabel(at, long) {
  const date = new Date(at * 1000);
  const options = long ? { weekday: "short", month: "short", day: "numeric" } : { month: "short", day: "numeric" };
  return date.toLocaleDateString([], options);
}

/** Draws with `draw(width, height, tip)` whenever the plot's size changes; the tip shows hover readings. */
function plot(className, draw) {
  const tip = h("div.tip", { role: "status" });
  tip.hidden = true;
  const host = h(`div.plot.${className}`, {}, tip);
  let drawn = "";
  new ResizeObserver(([entry]) => {
    const [width, height] = [Math.floor(entry.contentRect.width), Math.floor(entry.contentRect.height)];
    const size = `${width}×${height}`;
    if (size === drawn || width < 120) return;
    drawn = size;
    host.querySelector("svg")?.remove();
    host.prepend(draw(width, height, (x, lines) => showTip(tip, width, x, lines)));
  }).observe(host);
  return host;
}

function showTip(tip, width, x, lines) {
  if (!lines) {
    tip.hidden = true;
    return;
  }
  tip.replaceChildren(...lines.map((line, index) => h(index ? "span" : "strong", {}, line)));
  tip.hidden = false;
  // Beside the cursor, never over the mark it describes.
  const right = x + 14 + tip.offsetWidth <= width;
  const left = right ? x + 14 : Math.max(0, x - 14 - tip.offsetWidth);
  tip.style.transform = `translateX(${left}px)`;
}

function axis(group, width, height, ticks) {
  for (const { y, label } of ticks) {
    group.append(svg("line", { class: "grid", x1: PAD.left, x2: width - PAD.right, y1: y, y2: y }),
      svg("text", { x: PAD.left - 8, y: y + 4, "text-anchor": "end" }, label));
  }
}

function dayTicks(group, starts, xOf, height) {
  const every = starts.length > 10 ? 7 : 1;
  starts.forEach((at, index) => {
    if ((starts.length - 1 - index) % every) return;
    group.append(svg("text", { x: xOf(at), y: height - 6, "text-anchor": "middle" },
      starts.length > 10 ? dayLabel(at, false) : new Date(at * 1000).toLocaleDateString([], { weekday: "short" })));
  });
}

/** A bar rounded on top only, standing on the baseline. */
function barPath(x, y, width, base) {
  const r = Math.min(4, width / 2, base - y);
  return `M${x},${base}V${y + r}Q${x},${y} ${x + r},${y}H${x + width - r}Q${x + width},${y} ${x + width},${y + r}V${base}Z`;
}

/** Daily spend bars for buckets from `spendByDay`. */
export function spendChart(buckets) {
  assert(buckets.length > 0, "a spend chart has days");
  const top = Math.max(...buckets.map((day) => day.cost));
  if (top <= 0) return h("p.muted.empty", {}, "No priced work finished in this period.");
  return plot("bars", (width, height, tip) => {
    const base = height - PAD.bottom;
    const band = (width - PAD.left - PAD.right) / buckets.length;
    const barWidth = Math.min(28, band * 0.62);
    const yOf = (value) => base - (value / top) * (base - PAD.top);
    const xOf = (at) => PAD.left + band * (buckets.findIndex((day) => day.start === at) + 0.5);
    const root = svg("svg", { width, height, "aria-label": "Spend per day", role: "img" });
    axis(root, width, height, [{ y: base, label: "$0" }, { y: PAD.top, label: cost(top) }]);
    dayTicks(root, buckets.map((day) => day.start), xOf, height);
    buckets.forEach((day, index) => {
      const x = PAD.left + band * index;
      const bar = svg("path", { class: "bar", d: barPath(x + (band - barWidth) / 2, Math.min(yOf(day.cost), base - 1), barWidth, base) });
      const hit = svg("rect", { class: "hit", x, y: PAD.top, width: band, height: base - PAD.top });
      const lines = [dayLabel(day.start, true), day.priced ? cost(day.cost) : "no priced work",
        `${day.items} item${day.items === 1 ? "" : "s"} · ${tokens(day.tokens)} tokens`];
      hit.addEventListener("pointerenter", () => { bar.classList.add("on"); tip(x + band / 2, lines); });
      hit.addEventListener("pointerleave", () => { bar.classList.remove("on"); tip(0, null); });
      root.append(day.cost > 0 ? bar : "", hit);
    });
    return root;
  });
}

function seriesPath(points, xOf, yOf) {
  let d = "";
  points.forEach(([at, used], index) => {
    const jump = index === 0 || at - points[index - 1][0] > GAP_SECS;
    d += `${jump ? "M" : "L"}${xOf(at).toFixed(1)},${yOf(used).toFixed(1)}`;
  });
  return d;
}

function legend(series) {
  return h("ul.legend", {}, series.map((line) => {
    const last = line.points.at(-1);
    return h("li", { dataset: { series: line.slot } }, h("i"), line.name,
      h("span", {}, last ? `${Math.round(last[1])}%` : "–"));
  }));
}

/** Percent-used lines over [from, to], one per series, each `{ name, points: [[at, used]] }`. */
export function lineChart(all, from, to) {
  assert(Array.isArray(all), "the line chart takes a list of series");
  assert(from < to, "the chart covers a time range");
  // Colors repeat past four limits; the legend names each line.
  const series = all.map((line, index) => ({ ...line, slot: (index % SERIES) + 1,
    points: line.points.filter(([at]) => at >= from && at <= to) })).filter((line) => line.points.length);
  if (!series.length) return h("p.muted.empty", {}, "History builds up as Aeon checks usage in the background.");
  const chart = plot("lines", (width, height, tip) => {
    const base = height - PAD.bottom;
    const xOf = (at) => PAD.left + ((at - from) / (to - from)) * (width - PAD.left - PAD.right);
    const yOf = (used) => base - (Math.min(100, used) / 100) * (base - PAD.top);
    const root = svg("svg", { width, height, "aria-label": "Weekly limits over time", role: "img" });
    axis(root, width, height, [0, 50, 100].map((used) => ({ y: yOf(used), label: `${used}%` })));
    const days = Math.round((to - from) / 86400);
    const starts = Array.from({ length: days }, (_, index) => {
      const start = new Date((to - (days - 1 - index) * 86400) * 1000);
      start.setHours(12, 0, 0, 0);
      return start.getTime() / 1000;
    });
    dayTicks(root, starts, xOf, height);
    const cursor = svg("line", { class: "cursor", y1: PAD.top, y2: base, visibility: "hidden" });
    root.append(cursor);
    for (const line of series) {
      const [at, used] = line.points.at(-1);
      root.append(svg("path", { class: "line", "data-series": line.slot, d: seriesPath(line.points, xOf, yOf) }),
        svg("circle", { class: "end", "data-series": line.slot, cx: xOf(at), cy: yOf(used), r: 4 }));
    }
    const hit = svg("rect", { class: "hit", x: PAD.left, y: PAD.top, width: width - PAD.left - PAD.right, height: base - PAD.top });
    hit.addEventListener("pointermove", (event) => {
      const x = event.clientX - root.getBoundingClientRect().left;
      const at = from + ((x - PAD.left) / (width - PAD.left - PAD.right)) * (to - from);
      const readings = series.map((line) => {
        const near = line.points.reduce((best, point) => Math.abs(point[0] - at) < Math.abs(best[0] - at) ? point : best);
        return Math.abs(near[0] - at) <= GAP_SECS ? `${line.name} ${Math.round(near[1])}%` : null;
      }).filter(Boolean);
      cursor.setAttribute("x1", x);
      cursor.setAttribute("x2", x);
      cursor.setAttribute("visibility", readings.length ? "visible" : "hidden");
      const when = new Date(at * 1000).toLocaleString([], { weekday: "short", hour: "2-digit", minute: "2-digit" });
      tip(x, readings.length ? [when, ...readings] : null);
    });
    hit.addEventListener("pointerleave", () => { cursor.setAttribute("visibility", "hidden"); tip(0, null); });
    root.append(hit);
    return root;
  });
  return h("div", {}, legend(series), chart);
}
