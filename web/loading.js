// Opens the page again when one of the app's own files is cut or stops coming: app.js, which asks
// again for everything else, cannot run without them. It needs no other file, and none waits for it.
// Every script in index.html is async: WebKit runs none of those while another holds up the parsing,
// so one that stopped coming would keep this one from running.
(function () {
  "use strict";
  // app.js sets `aeonWhole` once every file is there.
  if (window.aeonWhole) return;
  const KEY = "aeon.reloads";
  const RETRY_MIN_MS = 800;
  const RETRY_MAX_MS = 10000;
  // A reload fetches every file again, so its pause grows longer than the one between two questions.
  const RELOAD_MAX_MS = 60000;
  // How long no file may arrive. It doubles with each reload, so that a slow connection gets through too.
  const SILENCE_MIN_MS = 10000;
  const SILENCE_MAX_MS = 80000;
  const SILENCE_ON_RETURN_MS = 1000;
  const PROBE_MS = 8000;
  // A browser extension may add files of its own, which do not count.
  const OWN_FILES = 'script[src^="/assets/"], link[rel="stylesheet"][href^="/assets/"]';

  const reloads = Number(window.sessionStorage.getItem(KEY)) || 0;
  const doubled = (from, most) => Math.min(from * 2 ** reloads, most);
  let pause = doubled(RETRY_MIN_MS, RELOAD_MAX_MS);
  let heard = performance.now();
  let lost = false;
  /** The question to the daemon under way, and when it was asked. */
  let asking = null;
  let askedAt = 0;
  let timer = 0;

  const files = new PerformanceObserver(() => { heard = performance.now(); });
  files.observe({ type: "resource" });
  const quietFor = (ms) => performance.now() - heard >= ms;
  const watch = window.setInterval(() => {
    if (quietFor(doubled(SILENCE_MIN_MS, SILENCE_MAX_MS))) lose();
  }, 250);

  function say() {
    const hint = document.getElementById("connection-lost");
    if (hint) {
      hint.hidden = false;
      return;
    }
    // The page itself had not come this far.
    const body = document.body ?? document.documentElement.appendChild(document.createElement("body"));
    body.append("Connecting…");
  }

  function lose() {
    if (lost) return;
    lost = true;
    window.clearInterval(watch);
    // A stylesheet that is still to come would keep the page blank.
    window.stop();
    say();
    timer = window.setTimeout(probe, pause);
  }

  /** Reloads once the daemon answers: a reload without a connection would end on the browser's error page. */
  async function probe() {
    window.clearTimeout(timer);
    const mine = asking = new AbortController();
    askedAt = performance.now();
    const limit = window.setTimeout(() => mine.abort(), PROBE_MS);
    try {
      await (await fetch("/api/status", { signal: mine.signal })).json();
      window.sessionStorage.setItem(KEY, String(reloads + 1));
      window.location.reload();
    } catch {
      window.clearTimeout(limit);
      // Given up by a return, which has asked again.
      if (asking !== mine) return;
      asking = null;
      pause = Math.min(pause * 2, RETRY_MAX_MS);
      timer = window.setTimeout(probe, pause);
    }
  }

  function onReturn() {
    if (document.hidden) return;
    if (!lost && quietFor(SILENCE_ON_RETURN_MS)) lose();
    if (!lost || (asking && performance.now() - askedAt < SILENCE_ON_RETURN_MS)) return;
    asking?.abort();
    probe();
  }

  function onError({ target }) {
    if (target instanceof Element && target.matches(OWN_FILES)) lose();
  }

  window.addEventListener("error", onError, true);
  window.addEventListener("online", onReturn);
  document.addEventListener("visibilitychange", onReturn);

  /** For app.js, once every file is there: whether to start. If not, the page is about to reload. */
  window.aeonSettle = () => {
    if (lost) return false;
    window.clearInterval(watch);
    files.disconnect();
    window.removeEventListener("error", onError, true);
    window.removeEventListener("online", onReturn);
    document.removeEventListener("visibilitychange", onReturn);
    window.sessionStorage.removeItem(KEY);
    return true;
  };
})();
