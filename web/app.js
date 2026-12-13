// Boot: load the first picture, route by the URL's hash, wire the top bar.

import { post } from "./api.js";
import { mountAgents, mountAgentsPage, workingCount } from "./agents.js";
import { mountChat } from "./chat.js";
import { assert, h, toast } from "./dom.js";
import { mountItem } from "./item.js";
import { mountDirectives, mountMemory } from "./notes.js";
import { mountProfile } from "./profile.js";
import { mountQueue } from "./queue.js";
import { addMessages, start, state, subscribe } from "./state.js";

const ROUTES = {
  chat: mountChat,
  agents: mountAgentsPage,
  queue: mountQueue,
  memory: mountMemory,
  directives: mountDirectives,
  profile: mountProfile,
};

/** `#/queue` -> ["queue"], `#/item/4` -> ["item", "4"], anything else -> chat. */
function parseRoute(hash) {
  const [name, arg] = hash.replace(/^#\/?/, "").split("/");
  if (name === "item" && /^\d+$/.test(arg ?? "")) return { name: "item", id: Number(arg) };
  return { name: Object.hasOwn(ROUTES, name) ? name : "chat" };
}

function mountRouter(view) {
  let unmount = () => {};
  const show = () => {
    const route = parseRoute(window.location.hash);
    unmount();
    view.scrollTop = 0;
    document.body.dataset.route = route.name;
    unmount = route.name === "item" ? mountItem(view, route.id) : ROUTES[route.name](view);
    assert(typeof unmount === "function", `the ${route.name} view returns its unmount`);
    const section = route.name === "item" ? "queue" : route.name;
    for (const link of document.querySelectorAll(".nav a")) {
      if (link.dataset.route === section) link.setAttribute("aria-current", "page");
      else link.removeAttribute("aria-current");
    }
  };
  window.addEventListener("hashchange", show);
  show();
}

function wireCalm(button) {
  assert(button !== null, "the top bar has the calm switch");
  const paint = () => button.setAttribute("aria-checked", String(state.calm));
  button.addEventListener("click", async () => {
    try {
      const { messages } = await post("/api/chat", { text: state.calm ? "/calm off" : "/calm on" });
      addMessages(messages, { fresh: true });
    } catch (err) {
      toast(`Calm mode did not change: ${err.message}`, "error");
    }
  });
  subscribe("calm", paint);
  paint();
}

function wireCounts() {
  const agents = document.getElementById("count-agents");
  const queue = document.getElementById("count-queue");
  assert(agents !== null && queue !== null, "the nav has its two counts");
  const paint = () => {
    const working = workingCount();
    const waiting = (item) => item.state === "queued" || item.state === "blocked";
    const open = [...state.items.values()].filter(waiting).length;
    agents.textContent = working > 0 ? String(working) : "";
    queue.textContent = open > 0 ? String(open) : "";
  };
  subscribe("agents", paint);
  subscribe("bus", paint);
  subscribe("items", paint);
  paint();
}

function wireTheme(button) {
  button.addEventListener("click", () => {
    const dark = document.documentElement.dataset.theme === "dark";
    window.agoraTheme.choose(dark ? "light" : "dark");
  });
}

async function boot() {
  const view = document.getElementById("view");
  const square = document.getElementById("square");
  const link = document.getElementById("link-state");
  assert(view && square && link, "index.html has the app's hosts");
  wireTheme(document.getElementById("theme-toggle"));
  try {
    await start();
  } catch (err) {
    const advice = `${err.message}. Check that agora serve is running, then reload.`;
    const title = h("h1.page-title", {}, "The daemon did not answer.");
    view.replaceChildren(h("div.page.page-narrow", {}, title, h("p.page-lede", {}, advice)));
    return;
  }
  wireCalm(document.getElementById("calm-toggle"));
  wireCounts();
  subscribe("online", (online) => {
    link.hidden = online;
  });
  mountAgents(square);
  mountRouter(view);
}

boot();
