"use strict";
const capacity = 3;
const items = [
  {
    id: 3, repo: "web", title: "Passkey sign-in", state: "running", phase: "tool",
    brief: "Add WebAuthn passkeys beside the password form. Keep password sign-in available as a fallback.",
    model: "Sonnet", time: "6m 24s", tokens: "18.6k", cost: "$0.42",
    activity: "Running passkey tests", file: "src/auth/passkey.ts",
    log: ["Read: src/auth/login.tsx", "The password form posts to /session. I’ll keep that path as the fallback.",
      "Edit: src/auth/passkey.ts", "Registration is working. Checking the sign-in flow against the WebAuthn mocks.",
      "Bash: npm test -- auth/passkey"],
    diff: ["+export async function registerPasskey(user: User) {", "+  const options = await fetchOptions(user);",
      "+  return navigator.credentials.create({", "+    publicKey: options", "+  });", "+}"],
  },
  {
    id: 4, repo: "api", title: "Configurable rate limits", state: "running", phase: "thinking",
    brief: "Read the per-key rate limits from the config file. Preserve the existing defaults.",
    model: "GPT-6.2 Sol", time: "4m 18s", tokens: "12.1k", cost: null,
    activity: "Tracing defaults in config.rs", file: "src/config.rs",
    log: ["Bash: rg RATE_LIMIT src/", "Read: src/config.rs", "Three constants in two modules. Moving them into one [limits] table with the old values as defaults."],
    diff: ["-const RATE_LIMIT: u32 = 60;", "+const DEFAULT_RATE_LIMIT: u32 = 60;"],
  },
  {
    id: 6, repo: "web", title: "Dark mode for settings", state: "running", phase: "tool",
    brief: "The settings pages ignore the theme. Replace the hard-coded colors with theme variables.",
    model: "Sonnet", time: "2m 09s", tokens: "9.4k", cost: "$0.16",
    activity: "Editing theme.css", file: "src/settings/theme.css",
    log: ["Read: src/settings/theme.css", "The settings pages use fixed colors. Replacing them with the theme variables.", "Edit: src/settings/theme.css"],
    diff: [" .settings {", "-  background: white;", "-  color: #222;", "+  background: var(--surface);", "+  color: var(--text);", " }"],
  },
  {
    id: 5, repo: "web", title: "Session expiry banner", state: "queued", after: 3,
    brief: "Warn people two minutes before their session expires. Wait for the passkey work first.",
    model: "Sonnet", created: "10:32",
  },
  {
    id: 7, repo: "api", title: "API quickstart", state: "queued",
    brief: "Write a ten-minute quickstart in docs/ with an example request.",
    model: "GPT-6.2 Sol", created: "10:33",
  },
  {
    id: 8, repo: "web", title: "Release notes for 2.4", state: "blocked", after: 2,
    brief: "Collect the merged changes into release notes once the sprite migration is ready.",
    model: "Sonnet", created: "10:33",
  },
  {
    id: 1, repo: "api", title: "Audit log export", state: "succeeded", model: "Sonnet",
    brief: "Let an admin download the audit log as CSV.", time: "2m 06s", tokens: "13.8k", cost: "$0.27",
    result: "Added GET /audit/export.csv with a streaming CSV writer and a regression test for quoting.",
    commit: "93a0b71607ae", file: "src/audit/export.rs",
    log: ["Read: src/audit/mod.rs", "Edit: src/audit/export.rs", "Bash: cargo test audit", "Agent finished"],
    diff: ["+pub fn export_csv(rows: &[Row]) -> String {", "+    rows.iter().map(Row::to_csv).collect()", "+}"],
  },
  {
    id: 2, repo: "web", title: "Migrate icons to an SVG sprite", state: "failed", model: "Sonnet",
    brief: "Replace the icon font with one SVG sprite.", time: "3m 51s", tokens: "14.9k", cost: "$0.28",
    error: "Build failed. 14 components still import the icon font.",
    log: ["Bash: rg -l icon-font src/", "Bash: npm run build", "14 components in the legacy admin pages still import the icon font."],
  },
];
const findItem = id => items.find(item => item.id === id);
const active = item => ["running", "shipping"].includes(item.state);
const waiting = item => ["queued", "blocked"].includes(item.state);
const canCancel = item => (waiting(item) || item.state === "running") && !item.stopping;
const canRetry = item => ["failed", "cancelled", "blocked"].includes(item.state);
const worker = item => item.model === "Sonnet" ? "Claude Code" : "Codex";
const hasHelper = () => findItem(3)?.state === "running" && !findItem(3).stopping;
const working = () => items.filter(active).length + Number(hasHelper()) + Number(chat.busy);
const branch = item => "agora/" + item.id + "-" + item.title.toLowerCase().replaceAll(" ", "-");
const quiet = item => item.state === "running" && item.quiet >= 300;
const outcome = item => item.pr ? "Pull request open" : "Committed on " + branch(item);

function story(item) {
  if (item.stopping) return "Stopping…";
  if (quiet(item)) return "Quiet for 5m · " + item.activity;
  if (active(item)) return item.activity;
  if (item.state === "succeeded") return outcome(item);
  if (item.state === "failed") return item.error;
  if (item.state === "cancelled") return "Cancelled";
  if (item.after) {
    const dependency = findItem(item.after);
    check(dependency && item !== dependency, "Missing or circular dependency");
    if (item.state === "blocked") return `Blocked · #${item.after} ${dependency.state}`;
    if (dependency.state !== "succeeded") return "Waiting for #" + item.after;
  }
  return items.filter(active).length >= capacity ? "All worker slots in use" : "Next in line";
}

function applyAction(item, action) {
  check(items.includes(item), "Action needs a known item");
  check(action === "cancel" || action === "retry", "Unknown action");
  if (action === "retry") {
    if (!canRetry(item)) return "Only failed, blocked or cancelled items can be retried.";
    item.state = "queued";
    item.created = "10:39";
    item.error = "";
    scheduleWorkers();
    return `Retried #${item.id}. ${story(item)}.`;
  }
  if (!canCancel(item)) return "This item can’t be cancelled.";
  if (item.state === "running") {
    item.stopping = true;
    setTimeout(() => {
      check(item.stopping && item.state === "running", "Expected a pending cancellation");
      item.stopping = false;
      item.state = "cancelled";
      item.log.push("Cancelled by operator");
      scheduleWorkers();
    }, 1100);
    refreshWork();
    return `Asked the agent on #${item.id} to stop.`;
  }
  item.state = "cancelled";
  scheduleWorkers();
  return `Cancelled #${item.id}.`;
}

function scheduleWorkers() {
  let slots = capacity - items.filter(active).length;
  check(slots >= 0, "Worker cap exceeded");
  for (const item of items.filter(waiting)) {
    const dependency = item.after && findItem(item.after);
    check(!item.after || dependency, "Missing prerequisite");
    item.state = dependency && canRetry(dependency) ? "blocked" : "queued";
    if (!slots || dependency && dependency.state !== "succeeded") continue;
    item.attempt = (item.attempt ?? Number(!!item.log)) + 1;
    Object.assign(item, {state: "running", phase: "thinking", activity: "Reading the brief",
      quiet: 0, time: "1s", tokens: "820", cost: null, log: [...(item.log ?? []), "Reading the brief"]});
    slots--;
  }
  check(items.filter(active).length <= capacity, "Too many workers started");
  refreshWork();
}

function playUpdate() {
  const item = findItem(3);
  check(item.state === "running" && !item.stopping, "Update needs a working agent");
  Object.assign(item, {state: "shipping", phase: "shipping", activity: "Opening pull request"});
  item.log.push("Passkey tests passed. Opening a pull request.");
  refreshWork();
  setTimeout(() => {
    check(item.state === "shipping", "Delivery cannot be interrupted");
    Object.assign(item, {state: "succeeded", result: "Added passkey registration and sign-in alongside the password form. All 18 authentication tests passed.",
      commit: "76cf03e7a54b", pr: "#42"});
    chat.messages.push(["event", "#3 Passkey sign-in · Pull request open", "10:39"]);
    scheduleWorkers();
  }, 1600);
}

function loadScenario(scenario) {
  if (scenario === "quiet") findItem(3).quiet = 300;
  if (scenario !== "empty") return;
  check(!chat.busy, "Only initialize the demo before the first turn");
  items.length = 0;
  chat.messages.length = 0;
  memories.length = 0;
  directives.length = 0;
  nextDirective = 1;
  for (const profile of Object.values(profiles)) profile.saved = "";
  suggestion.pending = false;
}
