import { post } from "./api.js";
import { ignoreStrayDrops } from "./attach.js";
import { mountAgentsPage, workingCount } from "./agents.js";
import { mountChat } from "./chat.js";
import { assert, EASE, h, icon, iconButton, pageTitle, restoreScroll, still, toast } from "./dom.js";
import { mountInbox, openCards } from "./inbox.js";
import { mountItem } from "./item.js";
import { mountDirectives, mountMemory } from "./notes.js";
import { mountImport } from "./packs.js";
import { mountProfile } from "./profile.js";
import { mountQueue } from "./queue.js";
import { mountSetup } from "./setup.js";
import { STEPS } from "./setup-draft.js";
import { ask as askSetup, standing as setupStanding, watch as watchSetup } from "./setup-standing.js";
import { mountShelf } from "./shelf.js";
import { mountUsage } from "./usage.js";
import { addMessages, start, state, subscribe } from "./state.js";

const ROUTES = {
  chat: mountChat,
  inbox: mountInbox,
  agents: mountAgentsPage,
  queue: mountQueue,
  memory: mountMemory,
  directives: mountDirectives,
  profile: (view, part) => (part === "import" ? mountImport(view) : mountProfile(view, part)),
  usage: mountUsage,
};

/** Views whose rows can move while the operator is away, and the data key that names a row. */
const ROWS = { queue: "job", memory: "note", directives: "note" };

function parseRoute(hash) {
  const [name, arg] = hash.replace(/^#\/?/, "").split("/");
  const id = /^\d+$/.test(arg) && Number(arg) > 0 && Number.isSafeInteger(Number(arg)) ? Number(arg) : null;
  if (name === "item" && id !== null) return { name, id };
  if (name === "inbox") return { name, id };
  if (name === "profile") return { name, id: ["cards", "import"].includes(arg) ? arg : null };
  if (name === "setup") return { name, id: STEPS.includes(arg) ? arg : null };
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
  /** Setup while it is open: its steps change in place, with its draft and its assistant. */
  let setup = null;
  function show() {
    const route = parseRoute(window.location.hash);
    if (route.name === "setup" && setup) return setup.show(route.id);
    unmount();
    setup = route.name === "setup" ? mountSetup(view, route.id) : null;
    if (!setup) selectSection(nav, route.name === "item" ? "queue" : route.name);
    const leave = setup?.leave ?? (route.name === "item" ? mountItem(view, route.id) : ROUTES[route.name](view, route.id));
    assert(view.firstElementChild, `the ${route.name} view has content`);
    assert(typeof leave === "function", `the ${route.name} view returns its unmount`);
    const key = route.name === "inbox" || !route.id ? route.name : `${route.name}/${route.id}`;
    const stopRestoring = restoreScroll(view, ROWS[route.name] ?? null, places.get(key));
    unmount = () => {
      places.set(key, stopRestoring());
      leave();
    };
    return undefined;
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
  const inbox = h("small");
  const counts = { agents, queue, inbox };
  for (const route of Object.keys(ROUTES)) {
    const label = route[0].toUpperCase() + route.slice(1);
    nav.append(h("a", { href: `#/${route}`, dataset: { route, label } }, icon(route, 19), label, counts[route]));
  }
  assert(Object.values(counts).every((count) => count.isConnected), "every count has a navigation link");
  const countAgents = () => { agents.textContent = workingCount() || ""; };
  const countWaiting = () => {
    const waiting = (item) => item.state === "queued" || item.state === "blocked";
    queue.textContent = [...state.items.values()].filter(waiting).length || "";
  };
  const countCards = () => {
    const before = Number(inbox.textContent);
    const open = openCards().length;
    inbox.textContent = open || "";
    if (open > before && !still()) {
      inbox.animate([{ transform: "scale(.6)", opacity: 0 }, { transform: "none", opacity: 1 }], { duration: 260, easing: EASE });
    }
  };
  // A reconnect publishes the whole inbox in one frame.
  let counting = 0;
  subscribe("cards", () => {
    counting ||= requestAnimationFrame(() => {
      counting = 0;
      countCards();
    });
  });
  subscribe("agents", countAgents);
  subscribe("bus", countAgents);
  subscribe("items", countWaiting);
  countAgents();
  countWaiting();
  countCards();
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
  const lost = document.getElementById("connection-lost");
  assert(view && nav && calm && shelfToggle && link && lost, "index.html has the app's hosts");
  const onLost = () => { lost.hidden = false; };
  wireTheme(document.querySelector(".appearance"));
  try {
    await start(onLost);
  } catch (err) {
    calm.hidden = true;
    shelfToggle.hidden = true;
    nav.hidden = true;
    const advice = `${err.message}. Check that aeon serve is running.`;
    view.replaceChildren(h("div.page", {}, pageTitle("The daemon didn’t answer.", null, advice),
      h("button.button", { onclick: () => window.location.reload() }, "Reload")));
    return;
  }
  // A new home opens setup once by itself; one that was in use is only told where it is.
  if ((await askSetup(onLost)) === "first_run" && ["", "#/", "#/chat"].includes(window.location.hash)) {
    window.history.replaceState(null, "", "#/setup");
  }
  wireCalm(calm);
  wireNavigation(nav);
  const offer = () => nav.querySelector('[data-route="profile"]').toggleAttribute("data-offer", setupStanding() === "offer");
  watchSetup(offer);
  offer();
  mountShelf(document.getElementById("shelf"), shelfToggle, view);
  window.matchMedia("(prefers-reduced-motion: reduce)").addEventListener("change", stopMotion);
  subscribe("online", (online) => {
    link.hidden = online;
  });
  ignoreStrayDrops();
  mountRouter(view, nav);
}

/** Whether the page, theme.js and the app's own stylesheets are there. A browser extension may add others. */
function whole() {
  if (document.readyState === "loading" || !window.aeonTheme) return false;
  const styles = [...document.querySelectorAll('link[rel="stylesheet"][href^="/assets/"]')];
  try {
    return styles.every((link) => link.sheet?.cssRules.length > 0);
  } catch {
    // WebKit does not let a stylesheet that was cut be read; in Chromium it has no rules.
    return false;
  }
}

// No file waits for another. When one is lost, loading.js opens the page again; it may be lost itself.
while (!whole()) await new Promise((resolve) => window.setTimeout(resolve, 20));
window.aeonWhole = true;
if (window.aeonSettle?.() ?? true) boot();
