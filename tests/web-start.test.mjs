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

/** The daemon's stand-in. `faults` holds, by path, what the next requests for it meet. */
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
    if (typeof fault === "object") [status, body] = [fault.status, JSON.stringify({ error: fault.error })];
    // No Content-Length, like the daemon's compressed answers: only the end of the body says that it is whole.
    response.writeHead(status, { "Content-Type": type, "Cache-Control": "no-cache" });
    if (fault !== "cut" && fault !== "stall") return response.end(body);
    response.write(body.slice(0, body.length / 2));
    if (fault === "cut") setTimeout(() => request.socket.destroy(), 50);
  });
  server.on("upgrade", (_, socket) => socket.destroy());
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return { server, requests };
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

/** The app in a tab of its own, with a server of its own. */
class App {
  /** Opens the app at `hash`, where the paths in `faults` meet theirs first. */
  static async open(t, faults, hash = "") {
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
    // Not awaited: it answers when the page itself has come, which some of the tests hold back.
    send("Page.navigate", { url: `http://127.0.0.1:${server.address().port}/${hash}` }, app.session).catch(() => {});
    return app;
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

describe("the app opens by itself", { concurrency: 4 }, () => {
  it("an item list that is cut half way is asked for again", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { [LIST]: ["cut", "cut"] });
    await app.until(CONNECTING, 5, "the page says that it is connecting");
    await app.until(OPENED, 15, "the app opens by itself");
    assert.equal(app.asked(LIST).length, 3);
    const [first, second, third] = app.asked(LIST).map(({ at }) => at);
    assert.ok(third - second > second - first, "the pause grows");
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
    const app = await App.open(t, { "/api/items/1": ["cut"] }, "#/item/1");
    await app.until(SAYS("The whole report."), 15, "the report comes by itself");
  });

  it("an error the daemon explains is shown and not asked about again", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { [LIST]: [{ status: 500, error: "the database is locked" }] });
    await app.until(SAYS("the database is locked"), 10, "the page shows the daemon's error");
    await sleep(2000);
    assert.equal(app.asked(LIST).length, 1);
  });

  for (const [name, dispatch] of [
    ["the device is back online", 'window.dispatchEvent(new Event("online"))'],
    ["the app is back in front", 'document.dispatchEvent(new Event("visibilitychange"))'],
  ]) {
    it(`${name}: a pause ends at once`, { timeout: 60_000 }, async (t) => {
      const app = await App.open(t, { [LIST]: ["cut", "cut", "cut"] });
      await app.untilAsked(LIST, 3, 10);
      // The third pause is over three seconds long.
      await sleep(300);
      const at = Date.now();
      await app.evaluate(dispatch);
      await app.until(OPENED, 2, "the app opens at once");
      assert.ok(app.asked(LIST)[3].at - at < 1000, "the list was asked for at once");
    });

    it(`${name}: an answer that has stalled is given up at once`, { timeout: 60_000 }, async (t) => {
      const app = await App.open(t, { [LIST]: ["stall"] });
      await app.untilAsked(LIST, 1, 10);
      await sleep(1500);
      await app.evaluate(dispatch);
      await app.until(OPENED, 2, "the app opens at once");
    });
  }

  it("a message is never sent twice by itself", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { "/api/chat": ["cut", "cut"] });
    await app.until(OPENED, 10, "the app opens");
    await app.evaluate('document.getElementById("calm").click()');
    await app.until(SAYS("Calm mode did not change"), 5, "the failure is shown");
    await app.evaluate('window.dispatchEvent(new Event("online"))');
    await sleep(2000);
    assert.deepEqual(app.asked("/api/chat").map(({ method }) => method), ["POST"]);
  });

  for (const file of ["base.css", "theme.js", "state.js"]) {
    for (const fault of ["cut", "stall"]) {
      it(`the app opens by itself after a ${fault} in ${file}`, { timeout: 60_000 }, async (t) => {
        const app = await App.open(t, { [`/assets/${file}`]: [fault], "/api/status": ["cut"] });
        await app.until(CONNECTING, 15, "the page says that it is connecting");
        await app.until(OPENED, 15, "the app opens by itself");
        assert.equal(app.asked("/").length, 2, "after one reload");
        assert.equal(await app.evaluate("getComputedStyle(document.body).margin"), "0px", "with its styles");
      });
    }
  }

  for (const fault of ["cut", "stall"]) {
    it(`the app opens without loading.js after a ${fault}`, { timeout: 60_000 }, async (t) => {
      const app = await App.open(t, { "/assets/loading.js": [fault] });
      await app.until(OPENED, 5, "the app opens");
      await sleep(1000);
      assert.equal(app.asked("/").length, 1, "without a reload");
    });
  }

  it("an app file that never comes is not reloaded in a tight loop", { timeout: 60_000 }, async (t) => {
    const app = await App.open(t, { "/assets/state.js": Array(50).fill("cut") });
    await sleep(6000);
    const loads = app.asked("/").length;
    assert.ok(loads >= 2 && loads <= 4, `${loads} loads in 6 seconds`);
  });
});
