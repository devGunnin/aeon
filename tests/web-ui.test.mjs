import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { test } from "node:test";

const page = new URL("./web-ui.html", import.meta.url);
// Headless runs need no desktop services. Unavailable host buses can abort Chromium at startup.
const env = { ...process.env, DBUS_SYSTEM_BUS_ADDRESS: "unix:path=/dev/null", DBUS_SESSION_BUS_ADDRESS: "unix:path=/dev/null" };
// A build's deep TMPDIR can put Chromium's SingletonSocket past the Unix socket path limit.
if (process.platform === "linux") delete env.TMPDIR;

for (const size of ["1440,960", "390,844"]) {
  test(`browser regressions at ${size.replace(",", "×")}`, () => {
    const dom = execFileSync(process.env.CHROMIUM || "chromium", [
      "--headless", "--disable-gpu", "--allow-file-access-from-files", `--window-size=${size}`,
      "--virtual-time-budget=1000", "--dump-dom", page.href,
    ], { env, encoding: "utf8", timeout: 60_000, stdio: ["ignore", "pipe", "pipe"] });
    const results = dom.match(/<pre id="results" data-complete="yes">([\s\S]*?)<\/pre>/)?.[1];
    assert.ok(results, "the browser ran the test page to completion");
    console.log(results.trimEnd());
    assert.doesNotMatch(results, /^FAIL /m);
  });
}
