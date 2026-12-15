import { post } from "./api.js";
import { ignoreStrayDrops } from "./attach.js";
import { mountAgentsPage, workingCount } from "./agents.js";
import { mountChat } from "./chat.js";
import { assert, h, icon, iconButton, pageTitle, restoreScroll, still, toast } from "./dom.js";
import { mountItem } from "./item.js";
import { mountDirectives, mountMemory } from "./notes.js";
import { mountProfile } from "./profile.js";
import { mountQueue } from "./queue.js";
import { mountShelf } from "./shelf.js";
import { mountUsage } from "./usage.js";
import { addMessages, start, state, subscribe } from "./state.js";

const ROUTES = {
  chat: mountChat,
  agents: mountAgentsPage,
  queue: mountQueue,
  memory: mountMemory,
  directives: mountDirectives,
  profile: mountProfile,
  usage: mountUsage,
};

/** Views whose rows can move while the operator is away, and the data key that names a row. */
const ROWS = { queue: "job", memory: "note", directives: "note" };

function parseRoute(hash) {
  const [name, arg] = hash.replace(/^#\/?/, "").split("/");
  if (name === "item" && /^\d+$/.test(arg) && Number(arg) > 0 && Number.isSafeInteger(Number(arg))) {
    return { name, id: Number(arg) };
  }
  return { name: Object.hasOwn(ROUTES, name) ? name : "chat" };
}

function selectSection(nav, section) {
  const previous = nav.querySelector("[aria-current]");
  const current = nav.querySelector(`[data-route="${section}"]`);
  assert(current && Object.hasOwn(ROUTES, section), "the current section has a navigation link");
  document.title = `${current.dataset.label} · Aeon`;
  if (current === previous) return;
  previous?.removeAttribute("aria-current");
  current.setAttribute("aria-current", "page");
  if (!previous || still() || window.innerWidth <= 760) return;
  const distance = previous.offsetTop - current.offsetTop;
  current.animate([{ transform: `translateY(${distance}px)` }, { transform: "none" }],
    { pseudoElement: "::after", duration: 260, easing: "cubic-bezier(.2,.75,.2,1)" });
}

function mountRouter(view, nav) {
  const places = new Map();
  let unmount = () => {};
  function show() {
    const route = parseRoute(window.location.hash);
    unmount();
    selectSection(nav, route.name === "item" ? "queue" : route.name);
    const leave = route.name === "item" ? mountItem(view, route.id) : ROUTES[route.name](view);
    assert(view.firstElementChild, `the ${route.name} view has content`);
    assert(typeof leave === "function", `the ${route.name} view returns its unmount`);
    const key = route.name === "item" ? `item/${route.id}` : route.name;
    const stopRestoring = restoreScroll(view, ROWS[route.name] ?? null, places.get(key));
    unmount = () => {
      places.set(key, stopRestoring());
      leave();
    };
  }
  window.addEventListener("hashchange", show);
  show();
}

function stopMotion() {
  if (still()) {
    for (const animation of document.getAnimations()) animation.cancel();
  }
}

// Calm mode only changes what the orchestrator posts to chat, never the activity UI.
function wireCalm(button) {
  const paint = () => {
    assert(typeof state.calm === "boolean", "calm mode is on or off");
    button.setAttribute("aria-checked", String(state.calm));
  };
  button.prepend(icon("calm"));
  button.disabled = false;
  button.addEventListener("click", async () => {
    button.disabled = true;
    try {
      const { messages } = await post("/api/chat", { text: state.calm ? "/calm off" : "/calm on" });
      addMessages(messages, { fresh: true });
    } catch (err) {
      toast(`Calm mode did not change: ${err.message}`, "error");
    } finally {
      button.disabled = false;
    }
  });
  subscribe("calm", paint);
  paint();
}

function wireNavigation(nav) {
  const agents = h("small");
  const queue = h("small");
  for (const route of Object.keys(ROUTES)) {
    const label = route[0].toUpperCase() + route.slice(1);
    const count = route === "agents" ? agents : route === "queue" ? queue : null;
    nav.append(h("a", { href: `#/${route}`, dataset: { route, label } }, icon(route, 19), label, count));
  }
  assert(agents.isConnected && queue.isConnected, "both counts have a navigation link");
  const countAgents = () => { agents.textContent = workingCount() || ""; };
  const countWaiting = () => {
    const waiting = (item) => item.state === "queued" || item.state === "blocked";
    queue.textContent = [...state.items.values()].filter(waiting).length || "";
  };
  subscribe("agents", countAgents);
  subscribe("bus", countAgents);
  subscribe("items", countWaiting);
  countAgents();
  countWaiting();
}

function wireTheme(group) {
  assert(group, "the rail has appearance controls");
  const theme = window.aeonTheme;
  assert(theme.choices.includes(theme.current()), "the active appearance is available");
  for (const choice of theme.choices) {
    const label = choice === "auto" ? "Follow system" : `${choice} theme`;
    group.append(iconButton(choice, label, {
      "aria-pressed": String(choice === theme.current()),
      dataset: { choiceButton: choice },
      onclick: () => theme.choose(choice),
    }));
  }
}

async function boot() {
  const view = document.getElementById("view");
  const nav = document.querySelector("nav");
  const calm = document.getElementById("calm");
  const shelfToggle = document.getElementById("shelf-toggle");
  const link = document.getElementById("link-state");
  assert(view && nav && calm && shelfToggle && link, "index.html has the app's hosts");
  wireTheme(document.querySelector(".appearance"));
  try {
    await start();
  } catch (err) {
    calm.hidden = true;
    shelfToggle.hidden = true;
    nav.hidden = true;
    const advice = `${err.message}. Check that aeon serve is running.`;
    view.replaceChildren(h("div.page", {}, pageTitle("The daemon didn’t answer.", null, advice),
      h("button.button", { onclick: () => window.location.reload() }, "Reload")));
    return;
  }
  wireCalm(calm);
  wireNavigation(nav);
  mountShelf(document.getElementById("shelf"), shelfToggle, view);
  window.matchMedia("(prefers-reduced-motion: reduce)").addEventListener("change", stopMotion);
  subscribe("online", (online) => {
    link.hidden = online;
  });
  ignoreStrayDrops();
  mountRouter(view, nav);
}

boot();
