// Use the existing 40 ms mic cadence for both input and playback. No second
// audio graph or animation clock. Silent frames settle to a still drawing.
export function waveform(canvas) {
  const ctx = canvas.getContext("2d");
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const theme = matchMedia("(prefers-color-scheme: light)");
  let mode = "idle",
    power = 0,
    w,
    h,
    last = 0,
    time = 0;

  function resize() {
    const ratio = Math.min(devicePixelRatio, 1.5);
    w = canvas.clientWidth;
    h = canvas.clientHeight;
    canvas.width = Math.round(w * ratio);
    canvas.height = Math.round(h * ratio);
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    draw(time);
  }

  function state(next) {
    if (mode === next) return;
    mode = next;
    power = 0;
    draw(time);
  }

  function sample(mic, call) {
    if (mode === "idle" || reduced.matches || document.hidden) return;
    const now = performance.now();
    // Draw on every 40 ms frame. Skipping some shows as a stutter. Drop only late, bunched ones.
    if (now - last < 20) return;
    let level = 0;
    if (mode === "listening") level = mic;
    if (mode === "speaking" && call.source) {
      const buffer = call.source.buffer;
      const samples = buffer.getChannelData(0);
      const end = Math.floor((call.context.currentTime - call.started) * buffer.sampleRate);
      let sum = 0,
        count = 0;
      for (
        let i = Math.max(0, end - Math.floor(buffer.sampleRate * 0.04));
        i < Math.min(samples.length, end);
        i += 8
      ) {
        sum += samples[i] ** 2;
        count++;
      }
      level = Math.sqrt(sum / (count || 1));
    }
    const target = level < 0.008 ? 0 : Math.min(1, Math.sqrt(level * 7));
    if (!target && !power && mode !== "thinking") return;
    power = (power + target) / 2;
    if (power < 0.013) power = 0;
    time += Math.min(100, now - last) / 1000;
    last = now;
    draw(time);
  }

  function draw(t) {
    if (!w || !h) return;
    const light = theme.matches,
      rec = mode === "listening",
      thinking = mode === "thinking",
      silent = mode === "idle";
    // The loudest wave still fits inside the canvas.
    const amp = (silent ? 0.51 : rec ? 0.66 + power * 0.42 : 0.4 + power * 0.4) * Math.min(w * 0.24, h * 0.35);
    const c = ctx;
    c.clearRect(0, 0, w, h);
    c.save();
    c.translate(0, h * 0.5);
    const grad = c.createLinearGradient(0, 0, w, 0);
    let colors = rec
      ? ["#3291e5", "#29bdb7", "#abffe2", "#53cae8", "#4788ff"]
      : ["#fd5523", "#ff6438", "#ffd18b", "#ff8045", "#ec3738"];
    if (light)
      colors = rec
        ? ["#2262a0", "#008886", "#00998d", "#09769d", "#3089be"]
        : ["#cc6826", "#e14208", "#e37a0a", "#d34404", "#b71727"];
    for (let i = 0; i < 5; i++) grad.addColorStop(0.08 + i * 0.21, colors[i]);
    grad.addColorStop(0, colors[0] + "00");
    grad.addColorStop(1, colors[4] + "00");
    c.fillStyle = c.strokeStyle = grad;
    const TAU = Math.PI * 2,
      S = Math.sin,
      C = Math.cos;
    c.globalAlpha = 0.19;
    for (let j = 0; j < w; j += 7) c.fillRect(j, -(j % 35 ? 1 : 3), 1, j % 35 ? 2 : 6);
    if (thinking) {
      for (let k = 0; k < 11; k++) {
        c.beginPath();
        for (let i = 0; i <= 112; i++) {
          const u = i / 112,
            x = (u - 0.5) * 2;
          c.lineTo(u * w, h * 0.066 * S(x * 8 - t * 3 + k * 0.22) * Math.pow(1 - x * x, 4));
        }
        c.globalAlpha = 0.23;
        c.stroke();
      }
      for (let i = 0; i < 3; i++) {
        const p = t * 4 - i * 1.1,
          r = Math.min(w / 55, h / 13, 10) * (1 + 0.17 * S(p));
        const x = w / 2 + (i - 1) * Math.min(36, w * 0.065),
          y = -S(p) * h * 0.078;
        c.globalAlpha = 0.13;
        c.beginPath();
        c.arc(x, y, r * 1.6, 0, TAU);
        c.fill();
        c.globalAlpha = 0.7 + 0.29 * S(p);
        c.beginPath();
        c.arc(x, y, r, 0, TAU);
        c.fill();
      }
    } else {
      const layers = w < 500 ? 24 : 34,
        steps = w < 500 ? 92 : 148;
      const phase = silent ? 0 : t * (rec ? 3.65 : 2.4);
      const sinPhase = S(phase * 0.69);
      if (!light) c.globalCompositeOperation = "lighter";
      for (let j = 0; j < layers; j++) {
        const f = j / (layers - 1),
          v = f * 2 - 1;
        c.beginPath();
        for (let i = 0; i <= steps; i++) {
          const u = i / steps,
            x = u * 2 - 1,
            env = (1 - x * x) ** 3;
          const y = silent
            ? (S(x * 5 + v * 1.3) + 0.35 * C(8 * x - v * 2.4)) * env
            : rec
              ? (0.73 * S(x * 14 + phase + v * 2.25) +
                  0.36 * C(x * 23 - phase * 0.56 + v * 1.2) +
                  0.15 * S(x * 29 + phase * 0.4)) *
                env
              : (S(8 * x + v * 2.05 + 0.83 * sinPhase + phase * 0.33) +
                  0.41 * S(13 * x - 2.1 * v + phase * 0.82 + 0.6) +
                  0.28 * v * C(x * 6 - phase)) *
                env;
          c.lineTo(u * w, amp * y);
        }
        c.lineWidth = j === 0 || j === layers - 1 ? 1.55 : 1.07;
        c.globalAlpha = j === 0 || j === layers - 1 ? 0.94 : 0.25 + 0.43 * (1 - f);
        c.stroke();
      }
      if (h > 100) {
        c.globalCompositeOperation = "source-over";
        for (let j = 0; j < 54; j++) {
          const x = (j * 0.61803398875) % 1;
          c.globalAlpha = 0.25 + 0.17 * S(j + phase);
          const y = (0.14 + 0.28 * ((j * 0.38243) % 1)) * (j % 2 ? 1 : -1) * Math.sin(Math.PI * x) * h;
          c.fillRect(x * w, y + S(j * 8 + phase) * 3, 1.45, 1.45);
        }
      }
    }
    c.restore();
  }

  new ResizeObserver(resize).observe(canvas);
  reduced.onchange = theme.onchange = resize;
  return { state, sample };
}
