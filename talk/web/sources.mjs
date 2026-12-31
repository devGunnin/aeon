// A read supplies both its excerpt and any numbers we can draw. Never
// extract measurements from generated speech or from a clipped observation.
export function excerpt(view) {
  for (const part of view.sections) {
    const meter = part.meters?.[0];
    if (meter) return [meter.label, meter.used + "% used", meter.note].filter(Boolean).join(" · ");
    if (part.text) return part.text;
    const first = part.rows?.[0];
    if (first) return [first.title, first.detail, first.meta].filter(Boolean).join(" · ");
  }
  const stats = view.sections.find(p => p.stats)?.stats;
  return stats?.map(s => s.value + " " + s.label.toLowerCase()).join(" · ") || view.receipt || view.note;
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
export function sources(signal, render) {
  const reads = new Map();
  return view => {
    if (signal.aborted || !view) return;
    reads.set(JSON.stringify([view.tool, view.id, view.revision]), view);
    // Keep the image or receipt first regardless of parallel HTTP completion order.
    const priority = v => v.tool === "assets" ? 1 : v.result ? 2 : 0;
    const ordered = [...reads.values()].sort((a, b) => priority(b) - priority(a));
    render(ordered.map(item => {
      if (item.tool !== "item") return item;
      const shelf = ordered.find(s => s.tool === "assets" && s.id === item.id);
      const file = shelf?.sections?.flatMap(s => s.rows || []).find(row => row.image);
      return file ? {...item, cover:file.image} : item;
    }));
  };
}
