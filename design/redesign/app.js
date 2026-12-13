"use strict";
const routes = {chat: renderChat, agents: renderAgents, queue: renderQueue,
  memory: renderMemory, directives: renderDirectives, profile: renderProfile, item: renderItem};
const nav = document.querySelector("nav");
const calmButton = document.querySelector("#calm");
const appearance = document.querySelector(".appearance");
let route = "chat";
let itemId;

function setCalm(on) {
  check(typeof on === "boolean", "Calm is either on or off");
  page.dataset.calm = on ? "on" : "off";
  calmButton.setAttribute("aria-checked",String(on));
  if (on) stopMoves();
}

function stopMoves() {
  for (const animation of document.getAnimations()) animation.cancel();
}

function updateCounts() {
  const waitingCount = items.filter(waiting).length;
  nav.querySelector("[data-name=agents] small").textContent = working() || "";
  nav.querySelector("[data-name=queue] small").textContent = waitingCount || "";
}

function renderRoute() {
  const [,name,id] = location.hash.split("/");
  route = Object.hasOwn(routes,name) ? name : "chat";
  itemId = /^\d+$/.test(id) ? Number(id) : null;
  const previous = nav.querySelector("[aria-current]");
  itemTab = "Log";
  view.scrollTop = 0;
  view.replaceChildren();
  routes[route](itemId);
  const section = route === "item" ? "queue" : route;
  for (const link of nav.children) {
    if (link.dataset.name === section) link.setAttribute("aria-current","page");
    else link.removeAttribute("aria-current");
  }
  check(view.firstElementChild && nav.querySelector("[aria-current]"), "Missing page or navigation");
  const current = nav.querySelector("[aria-current]");
  if (previous && previous !== current && !still() && innerWidth > 760) {
    const distance = previous.offsetTop - current.offsetTop;
    current.animate([{transform: `translateY(${distance}px)`}, {transform: "none"}],
      {pseudoElement: "::after", duration: 260, easing: "cubic-bezier(.2,.75,.2,1)"});
  }
  document.title = section[0].toUpperCase() + section.slice(1) + " · Agora";
}

function refreshWork() {
  updateCounts();
  if (route === "chat") {
    view.querySelector(".live").innerHTML = liveWork();
    updateLog();
  }
  if (route === "queue") moveJobs();
  if (route === "item") renderItem(itemId);
  if (route === "agents") {
    const opened = Array.from(view.querySelectorAll("details"), details => details.open);
    renderAgents();
    view.querySelectorAll("details").forEach((details,i) => details.open = !!opened[i]);
  }
}

function start() {
  check(new Set(items.map(item => item.id)).size === items.length, "Duplicate sample item");
  check(view && nav && calmButton && appearance, "Missing shell elements");
  nav.innerHTML = ["Chat","Agents","Queue","Memory","Directives","Profile"].map(label => {
    const name = label.toLowerCase();
    const count = ["agents","queue"].includes(name) ? "<small></small>" : "";
    return `<a href="#/${name}" data-name="${name}">${icon(name,19)}${label}${count}</a>`;
  }).join("");
  calmButton.innerHTML = `${icon("calm")}<span>Calm</span><i></i>`;
  calmButton.onclick = () => {
    setCalm(page.dataset.calm !== "on");
    notify(page.dataset.calm === "on" ? "Calm on · Outcomes, blockers and decisions only" : "Calm off");
  };
  appearance.innerHTML = themes.map(choice =>
    iconButton(choice,choice === "auto" ? "Follow system" : choice + " theme",`data-choice-button="${choice}"`)).join("");
  for (const button of appearance.children) button.onclick = () => chooseTheme(button.dataset.choiceButton);
  chooseTheme(page.dataset.choice);
  const scenario = new URLSearchParams(location.search).get("scenario");
  if (scenario === "offline") {
    nav.hidden = true;
    calmButton.hidden = true;
    view.innerHTML = `<div class="page">${pageTitle("The daemon didn’t answer.","","Check that agora serve is running.")}
      <a class="button" href="index.html">Reload</a></div>`;
    return;
  }
  loadScenario(scenario);
  updateCounts();
  renderRoute();
  addEventListener("hashchange",renderRoute);
  reduceMotion.addEventListener("change",() => {if (still()) stopMoves()});
}

start();
