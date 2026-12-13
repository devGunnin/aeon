import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { test } from "node:test";

test("browser regressions", () => {
  const page = new URL("./web-ui.html", import.meta.url);
  const dom = execFileSync(process.env.CHROMIUM || "chromium", [
    "--headless", "--disable-gpu", "--allow-file-access-from-files",
    "--virtual-time-budget=1000", "--dump-dom", page.href,
  ], { encoding: "utf8", timeout: 15_000, stdio: ["ignore", "pipe", "pipe"] });
  const results = dom.match(/<pre id="results" data-complete="yes">([\s\S]*?)<\/pre>/)?.[1];
  assert.ok(results, "the browser ran the test page to completion");
  console.log(results.trimEnd());
  assert.doesNotMatch(results, /^FAIL /m);
});
