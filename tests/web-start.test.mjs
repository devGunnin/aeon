// Opens the app over connections that break: the answer is cut half way, or stops coming.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, it } from "node:test";
import { setTimeout as sleep } from "node:timers/promises";

const LIST = "/api/items?all=true";
const TYPES = { html: "text/html; charset=utf-8", css: "text/css", js: "text/javascript", svg: "image/svg+xml", png: "image/png" };
const REPLIES = {
  "/api/status": { version: "test", last_event_id: 0, max_agents: 3, calm: false },
  "/api/chat?limit=300": { messages: [{ id: 1, role: "operator", text: "Hello from the test", at: 1 }] },
  [LIST]: { items: [{ id: 1, title: "Check the release notes", state: "succeeded", repo: "demo", created_at: 1 }] },
  "/api/items/1": { item: { id: 1, title: "Check the release notes", state: "succeeded", repo: "demo", created_at: 1,
    brief: "The whole brief.", result: "The whole report." } },
  "/api/agents": { agents: [] },
  "/api/cards?all=true": { cards: [] },
  "/api/setup": { state: "completed" },
  "/api/assets": { origin: null, shelves: [], more: false },
};

/** The daemon's stand-in. `faults` holds, by path, what the next requests for it meet: "cut", "stall",
 *  an error `{ status, error }`, or an answer that takes `{ lasts }` ms to come, in small parts. */
async function serve(faults) {
  const requests = [];
  const server = createServer((request, response) => {
    const { method, url } = request;
    requests.push({ method, url, at: Date.now() });
    const fault = faults[url]?.shift();
    let [status, type, body] = [200, "application/json", JSON.stringify(REPLIES[url] ?? { error: `no answer for ${url}` })];
    if (url === "/" || url.startsWith("/assets/")) {
      const name = url === "/" ? "index.html" : url.slice("/assets/".length);
      type = TYPES[name.split(".").pop()] ?? "application/octet-stream";
      body = readFileSync(new URL(`../web/${name}`, import.meta.url));
    } else if (!REPLIES[url]) status = 404;
    if (fault?.error) [status, body] = [fault.status, JSON.stringify({ error: fault.error })];
    // No Content-Length, like the daemon's compressed answers: only the end of the body says that it is whole.
    response.writeHead(status, { "Content-Type": type, "Cache-Control": "no-cache" });
    if (fault?.lasts) return trickle(response, Buffer.from(body), fault.lasts);
    if (fault !== "cut" && fault !== "stall") return response.end(body);
    response.write(body.slice(0, body.length / 2));
    if (fault === "cut") setTimeout(() => request.socket.destroy(), 50);
  });
  server.on("upgrade", (_, socket) => socket.destroy());
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return { server, requests };
}

function trickle(response, body, lasts) {
  const PARTS = 20;
  const size = Math.ceil(body.length / PARTS);
  let sent = 0;
  const timer = setInterval(() => {
    response.write(body.subarray(sent, sent += size));
    if (sent < body.length) return;
    clearInterval(timer);
    response.end();
  }, lasts / PARTS);
  response.on("close", () => clearInterval(timer));
}

/** A browser spoken to over a pipe, so the tests need no package. */
let browser;
let profile;
let lastId = 0;
const waiting = new Map();

function send(method, params = {}, sessionId = undefined) {
  const id = lastId += 1;
  browser.stdio[3].write(`${JSON.stringify({ id, method, params, sessionId })}\0`);
  return new Promise((resolve, reject) => waiting.set(id, { resolve, reject }));
}

function listen(pipe) {
  let text = "";
  pipe.setEncoding("utf8").on("data", (chunk) => {
    const frames = (text + chunk).split("\0");
    text = frames.pop();
    for (const { id, result, error } of frames.map((frame) => JSON.parse(frame))) {
      if (!waiting.has(id)) continue;
      const { resolve, reject } = waiting.get(id);
      waiting.delete(id);
      if (error) reject(new Error(error.message));
      else resolve(result);
    }
  });
}

const SAYS = (text) => `document.body?.innerText.includes(${JSON.stringify(text)})`;
const OPENED = SAYS("Hello from the test");
const CONNECTING = SAYS("Connecting…");
const HINT = SAYS("Aeon keeps trying by itself");
const ONLINE = 'window.dispatchEvent(new Event("online"));';
const IN_FRONT = 'document.dispatchEvent(new Event("visibilitychange"));';
const hidden = (value) => `Object.defineProperty(document, "hidden", { configurable: true, value: ${value} });`;

/** The app in a tab of its own, with a server of its own. */
class App {
  /** Opens the app at `hash`, where the paths in `faults` meet theirs first. `early` runs before the page's own scripts. */
  static async open(t, faults, { hash = "", early = "" } = {}) {
    const app = new App();
    const { server, requests } = await serve(faults);
    app.requests = requests;
    const { targetId } = await send("Target.createTarget", { url: "about:blank" });
    t.after(async () => {
      await send("Target.closeTarget", { targetId });
      server.closeAllConnections();
      server.close();
    });
    app.session = (await send("Target.attachToTarget", { targetId, flatten: true })).sessionId;
    // Tabs opened side by side would hide each other.
    await send("Emulation.setFocusEmulationEnabled", { enabled: true }, app.session);
    if (early) {
      await send("Page.enable", {}, app.session);
      await send("Page.addScriptToEvaluateOnNewDocument", { source: early }, app.session);
    }
    // Not awaited: it answers when the page itself has come, which some of the tests hold back.
    send("Page.navigate", { url: `http://127.0.0.1:${server.address().port}/${hash}` }, app.session).catch(() => {});
    return app;
  }

  /** The time between one request for `url` and the next, in ms. */
  gaps(url) {
    return this.asked(url).slice(1).map(({ at }, index) => at - this.asked(url)[index].at);
  }

  asked(url) {
    return this.requests.filter((request) => request.url === url);
  }

  /** What `expression` gives in the page, or undefined while the page is being replaced. */
  async evaluate(expression) {
    try {
      return (await send("Runtime.evaluate", { expression, returnByValue: true }, this.session)).result.value;
    } catch {
      return undefined;
    }
  }

  async until(expression, seconds, message) {
    const end = Date.now() + seconds * 1000;
    while (Date.now() < end) {
      if (await this.evaluate(expression)) return;
      await sleep(50);
    }
    assert.fail(`${message}; the page says: ${await this.evaluate("document.body?.innerText")}`);
  }

  /** Waits until `url` has been asked for `count` times. */
  async untilAsked(url, count, seconds) {
    const end = Date.now() + seconds * 1000;
    while (this.asked(url).length < count && Date.now() < end) await sleep(20);
    assert.ok(this.asked(url).length >= count, `${url} was asked for ${this.asked(url).length} times, not ${count}`);
  }
}

/** A server that is not the app's: its address, and what it was asked for. */
async function foreign(t) {
  const { server, requests } = await serve({});
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  return { url: `http://127.0.0.1:${server.address().port}`, requests };
}

before(async () => {
  profile = mkdtempSync(join(process.platform === "linux" ? "/tmp" : tmpdir(), "aeon-start-"));
  // As in web-ui.test.mjs: no desktop services, and no deep TMPDIR.
  const env = { ...process.env, DBUS_SYSTEM_BUS_ADDRESS: "unix:path=/dev/null", DBUS_SESSION_BUS_ADDRESS: "unix:path=/dev/null" };
  if (process.platform === "linux") delete env.TMPDIR;
  browser = spawn(process.env.CHROMIUM || "chromium", ["--headless", "--disable-gpu", "--window-size=390,844", "--remote-debugging-pipe",
    `--user-data-dir=${profile}`], { env, stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"] });
  listen(browser.stdio[4]);
  const ended = (why) => {
    for (const { reject } of waiting.values()) reject(new Error(`the browser is gone: ${why}`));
    waiting.clear();
  };
  browser.on("error", (err) => ended(err.message)).on("exit", (code, signal) => ended(signal ?? `code ${code}`));
  browser.stdio[3].on("error", () => {});
  await send("Browser.getVersion");
});

after(async () => {
  if (browser.pid && browser.exitCode === null && browser.signalCode === null) {
    const gone = new Promise((resolve) => browser.once("exit", resolve));
    send("Browser.close").catch(() => browser.kill());
    await gone;
  }
  rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
});

describe("the app opens by itself", { concurrency: 6 }, () => {
  it("an item list that is cut half way is asked for again", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { [LIST]: ["cut", "cut", "cut"] });
    await app.until(CONNECTING, 5, "the page says that it is connecting");
    await app.until(OPENED, 15, "the app opens by itself");
    assert.equal(app.asked(LIST).length, 4);
    const [first, , third] = app.gaps(LIST);
    assert.ok(third > first + 1000, "the pause grows");
    assert.equal(app.asked("/").length, 1, "without a reload");
    assert.equal(await app.evaluate(CONNECTING), false, "and says so no longer");
  });

  it("an item list that stalls is asked for again", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { [LIST]: ["stall"] });
    await app.until(CONNECTING, 5, "the page says that it is connecting");
    await app.until(OPENED, 25, "the app opens by itself");
    assert.equal(app.asked("/").length, 1, "without a reload");
  });

  for (const path of ["/api/status", "/api/chat?limit=300", "/api/agents", "/api/cards?all=true", "/api/setup", "/api/assets"]) {
    it(`${path} is asked for again after a cut`, { timeout: 60_000 }, async (t) => {
      const app = await App.open(t, { [path]: ["cut"] });
      await app.until(OPENED, 15, "the app opens by itself");
      await app.untilAsked(path, 2, 5);
    });
  }

  it("an item opened from a link gets its texts after a cut", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { "/api/items/1": ["cut"] }, { hash: "#/item/1" });
    await app.until(SAYS("The whole report."), 15, "the report comes by itself");
  });

  it("an error the daemon explains is shown and not asked about again", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { [LIST]: [{ status: 500, error: "the database is locked" }] });
    await app.until(SAYS("the database is locked"), 10, "the page shows the daemon's error");
    await sleep(2000);
    assert.equal(app.asked(LIST).length, 1);
  });

  for (const [name, dispatch] of [
    ["the device is back online", ONLINE],
    ["the app is back in front", IN_FRONT],
  ]) {
    it(`${name}: a pause ends at once`, { timeout: 60_000 }, async (t) => {
      const app = await App.open(t, { [LIST]: ["cut", "cut", "cut", "cut"] });
      await app.untilAsked(LIST, 4, 20);
      // The fourth pause is over six seconds long.
      await sleep(300);
      const at = Date.now();
      await app.evaluate(dispatch);
      await app.until(OPENED, 10, "the app opens");
      assert.ok(app.asked(LIST)[4].at - at < 4000, "the list was asked for at once");
    });

    it(`${name}: an answer that has stalled is given up at once`, { timeout: 60_000 }, async (t) => {
      const app = await App.open(t, { [LIST]: ["stall"] });
      await app.untilAsked(LIST, 1, 10);
      await sleep(1500);
      const at = Date.now();
      await app.evaluate(dispatch);
      await app.until(OPENED, 15, "the app opens");
      assert.ok(app.asked(LIST)[1].at - at < 4000, "the list was asked for at once");
    });
  }

  it("a message is never sent twice by itself", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { "/api/chat": ["cut", "cut"] });
    await app.until(OPENED, 10, "the app opens");
    await app.evaluate('document.getElementById("calm").click()');
    await app.until(SAYS("Calm mode did not change"), 5, "the failure is shown");
    await app.evaluate(ONLINE);
    await sleep(2000);
    assert.deepEqual(app.asked("/api/chat").map(({ method }) => method), ["POST"]);
  });

  for (const file of ["base.css", "theme.js", "state.js"]) {
    for (const fault of ["cut", "stall"]) {
      it(`the app opens by itself after a ${fault} in ${file}`, { timeout: 60_000 }, async (t) => {
        const app = await App.open(t, { [`/assets/${file}`]: [fault], "/api/status": ["cut"] });
        await app.until(CONNECTING, 25, "the page says that it is connecting");
        await app.until(OPENED, 15, "the app opens by itself");
        assert.equal(app.asked("/").length, 2, "after one reload");
        assert.equal(await app.evaluate("getComputedStyle(document.body).margin"), "0px", "with its styles");
      });
    }
  }

  for (const fault of ["cut", "stall"]) {
    it(`the app opens without loading.js after a ${fault}`, { timeout: 60_000 }, async (t) => {
      const app = await App.open(t, { "/assets/loading.js": [fault] });
      await app.until(OPENED, 15, "the app opens");
      await sleep(1000);
      assert.equal(app.asked("/").length, 1, "without a reload");
    });
  }

  // WebKit runs loading.js, like every async script, only once the page is parsed.
  for (const file of ["base.css", "theme.js", "state.js", "app.js", "loading.js"]) {
    it(`the page is parsed while ${file} is silent`, { timeout: 60_000 }, async (t) => {
      const early = 'document.addEventListener("DOMContentLoaded", () => { window.parsed = true; });';
      const app = await App.open(t, { [`/assets/${file}`]: ["stall"] }, { early });
      await app.untilAsked(`/assets/${file}`, 1, 20);
      await app.until("window.parsed", 6, "nothing holds it up");
      assert.equal(app.asked("/").length, 1, "before any reload");
    });
  }

  for (const file of ["base.css", "theme.js"]) {
    it(`the app waits for ${file} when that comes last`, { timeout: 60_000 }, async (t) => {
      const app = await App.open(t, { [`/assets/${file}`]: [{ lasts: 3000 }] });
      await app.until(OPENED, 20, "the app opens");
      assert.equal(await app.evaluate("getComputedStyle(document.body).margin"), "0px", "with its styles");
      assert.equal(app.asked("/").length, 1, "without a reload");
    });
  }

  it("the page is not shown before its theme is known", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { "/assets/theme.js": [{ lasts: 3000 }] });
    await app.until(OPENED, 20, "the app opens");
    const paint = 'performance.getEntriesByType("paint")[0]?.startTime';
    await app.until(paint, 5, "the page is shown");
    const theme = await app.evaluate('performance.getEntriesByName(new URL("/assets/theme.js", location).href)[0].responseEnd');
    assert.ok(await app.evaluate(paint) >= theme, "first the theme, then the page");
  });

  it("the pause between two reloads grows", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { "/assets/state.js": Array(50).fill("cut") });
    await app.untilAsked("/", 4, 30);
    const [first, , third] = app.gaps("/");
    assert.ok(third > first + 1000, `${first} ms, later ${third} ms`);
  });

  it("the pause between two reloads grows past ten seconds", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { "/assets/state.js": ["cut"] }, { early: 'sessionStorage.setItem("aeon.reloads", "6");' });
    await app.until(HINT, 10, "the page says that it keeps trying");
    await sleep(13_000);
    assert.equal(app.asked("/").length, 1);
  });

  for (const path of ["/api/status", LIST, "/api/setup", "/assets/state.js"]) {
    it(`the page says that it keeps trying for ${path}`, { timeout: 60_000 }, async (t) => {
      const app = await App.open(t, { [path]: Array(50).fill("cut") });
      await app.until(HINT, 20, "the hint is there");
    });
  }

  it("a slow answer that keeps coming is not given up", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { [LIST]: [{ lasts: 12_000 }] });
    await app.until(OPENED, 40, "the app opens");
    assert.equal(app.asked(LIST).length, 1);
  });

  it("the second silence is waited out for longer than the first", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { [LIST]: ["stall", "stall"] });
    await app.untilAsked(LIST, 3, 50);
    const [first, second] = app.gaps(LIST);
    assert.ok(second > first + 4000, `${first} ms, then ${second} ms`);
  });

  it("a page that is hidden does not ask on a return", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { [LIST]: ["cut", "cut", "cut", "cut"] });
    await app.untilAsked(LIST, 4, 20);
    await sleep(300);
    await app.evaluate(hidden(true) + ONLINE + IN_FRONT);
    await sleep(1000);
    assert.equal(app.asked(LIST).length, 4);
  });

  it("leaving an item ends the tries for its texts", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { "/api/items/1": Array(50).fill("cut") }, { hash: "#/item/1" });
    await app.untilAsked("/api/items/1", 2, 20);
    await app.evaluate('window.location.hash = "#/"');
    await app.until(OPENED, 10, "the chat is there");
    const tries = app.asked("/api/items/1").length;
    await sleep(5000);
    assert.equal(app.asked("/api/items/1").length, tries);
  });

  it("nothing is asked for behind the error page", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { [LIST]: [{ status: 500, error: "the database is locked" }], "/api/chat?limit=300": Array(50).fill("cut") });
    await app.until(SAYS("the database is locked"), 15, "the page shows the daemon's error");
    const tries = app.asked("/api/chat?limit=300").length;
    await sleep(4000);
    assert.equal(app.asked("/api/chat?limit=300").length, tries);
  });

  it("a lost app file: the page reloads once the daemon answers, and a return asks at once", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { "/assets/state.js": ["cut"], "/api/status": ["cut", "cut", "cut"] });
    await app.untilAsked("/api/status", 3, 30);
    const [first, second] = app.gaps("/api/status");
    assert.ok(second > first + 700, `the pause grows: ${first} ms, then ${second} ms`);
    // The next pause is over six seconds long.
    await sleep(300);
    await app.evaluate(hidden(true) + ONLINE + IN_FRONT);
    await sleep(1000);
    assert.equal(app.asked("/api/status").length, 3, "a hidden page does not ask");
    assert.equal(app.asked("/").length, 1, "no reload without an answer");
    const at = Date.now();
    await app.evaluate(hidden(false) + IN_FRONT);
    await app.until(OPENED, 15, "the app opens");
    assert.ok(app.asked("/api/status")[3].at - at < 4000, "the daemon was asked at once");
    assert.equal(app.asked("/").length, 2);
  });

  it("a lost app file: a daemon that goes silent is asked again", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { "/assets/state.js": ["cut"], "/api/status": ["stall"] });
    await app.until(OPENED, 40, "the app opens by itself");
  });

  it("a lost app file: a return gives up a silent daemon at once", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { "/assets/state.js": ["cut"], "/api/status": ["stall"] });
    await app.untilAsked("/api/status", 1, 20);
    await sleep(1500);
    const at = Date.now();
    await app.evaluate(IN_FRONT);
    await app.until(OPENED, 30, "the app opens");
    assert.ok(app.asked("/api/status")[1].at - at < 4000, "the daemon was asked at once");
  });

  it("with loading.js lost as well, a link opens the page again", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { "/assets/loading.js": ["cut"], "/assets/state.js": ["cut"] });
    await app.until(SAYS("Reload"), 15, "the link is there");
    await sleep(1000);
    await app.evaluate('document.querySelector(".connecting a").click()');
    await app.until(OPENED, 15, "the app opens");
  });

  // What a browser extension may add to the page: files of another origin.
  const link = (url) => `Object.assign(document.createElement("link"), { rel: "stylesheet", href: "${url}" })`;
  const script = (url) => `Object.assign(document.createElement("script"), { src: "${url}" })`;
  for (const [name, element, path] of [
    ["stylesheet that loads", link, "/assets/packs.css"],
    ["stylesheet that is lost", link, "/api/none"],
    ["script that is lost", script, "/api/none"],
  ]) {
    it(`a foreign ${name} does not stop the app`, { timeout: 60_000 }, async (t) => {
      const { url, requests } = await foreign(t);
      // Added once loading.js listens, and well before the app has its own files.
      const early = `const timer = setInterval(() => {
        if (!window.aeonSettle) return;
        clearInterval(timer);
        document.head.append(${element(url + path)});
      }, 5);`;
      const app = await App.open(t, { "/assets/state.js": [{ lasts: 3000 }] }, { early });
      await app.until(OPENED, 20, "the app opens");
      assert.equal(requests.length, 1, "the page asked for the foreign file");
      assert.equal(app.asked("/").length, 1, "without a reload");
    });
  }
});
