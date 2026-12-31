import { titleMatch } from "./audio.mjs";

// A read supplies both its excerpt and any numbers we can draw. Never
// extract measurements from generated speech or from a clipped observation.
// The limit reached first is the one that matters, whichever Aeon lists first.
export function tightest(view) {
  return view.sections.flatMap(p => p.meters || []).reduce((most, m) => most?.used >= m.used ? most : m, undefined);
}

// A list cannot say which of its rows the answer is about, so name the list and
// never quote its first row.
export function excerpt(view) {
  const meter = tightest(view);
  if (meter) return [meter.label, meter.used + "% used", meter.note].filter(Boolean).join(" · ");
  const text = view.sections.find(p => p.text)?.text;
  if (text) return text;
  const stats = view.sections.find(p => p.stats?.length)?.stats;
  if (stats) return stats.map(s => s.value + " " + s.label.toLowerCase()).join(" · ");
  const rows = view.sections.flatMap(p => p.rows || []);
  if (rows.length === 1) return [rows[0].title, rows[0].detail, rows[0].meta].filter(Boolean).join(" · ");
  if (view.receipt && view.receipt !== view.title) return view.receipt;
  return rows.map(r => r.title).join(", ") || view.receipt || view.note;
}

// The pictures to lead with: both sides of a comparison, otherwise the first.
export function covers(parts) {
  const rows = parts.map(p => (p.rows || []).filter(r => r.image)).find(list => list.length) || [];
  return rows.slice(0, rows[0]?.lead === "Before" && rows[1]?.lead === "After" ? 2 : 1);
}

export function comparison({before, after, unit}) {
  const values = Number.isFinite(before) ? [["Before", before], ["After", after]] : [["Value", after]];
  const max = Math.max(...values.map(([, value]) => value));
  return values.map(([label, value]) => ({
    label, value: [value, unit].filter(v => v != null).join(" "),
    percent: max > 0 && values.every(([, n]) => n >= 0) ? 100 * value / max : null,
  }));
}

// State belongs to a single turn. In particular, a late handoff receipt
// still belongs in Activity, never beside a newer answer.
export function sources(signal, render, question = "") {
  const reads = new Map();
  return view => {
    if (signal.aborted || !view) return;
    reads.set(JSON.stringify([view.tool, view.id, view.revision]), view);
    // Keep the image or receipt first regardless of parallel HTTP completion order.
    const priority = v => v.result ? 3 : v.tool === "assets" ? 2 : v.tool === "card" ? 1 : 0;
    const ordered = [...reads.values()].sort((a, b) => priority(b) - priority(a));
    render(ordered.map(item => {
      // Point to the matching row in the Inbox we actually read. Never pick
      // a decision for the model, or infer a topic from its answer.
      if (item.tool === "inbox" && !ordered.some(v => v.tool === "card")) {
        const rows = item.sections[0].rows;
        const topic = question.replace(/\b(cards?|inbox|options?|choices?|decisions?|read|show|tell|which|please|merge)\b/gi, "");
        const row = rows.length === item.total && !/\bcards\b/i.test(question) &&
          titleMatch(topic, rows, /\b(card|decision)\b/i.test(question) ? 1 : 2);
        if (row?.card) return { ...item, title: row.lead, link: "inbox/" + row.card, sections: [{rows:[row]}] };
      }
      if (item.tool !== "item") return item;
      const shelf = ordered.find(s => s.tool === "assets" && s.id === item.id);
      const file = shelf?.sections?.flatMap(s => s.rows || []).find(row => row.image);
      return file ? {...item, cover:file.image} : item;
    }));
  };
}
