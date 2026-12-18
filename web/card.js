// One card: the decision, the canvas its agent made to show it, the answers, and the talk.

import { post } from "./api.js";
import { canvasView, gapView } from "./canvas.js";
import { cardTalk } from "./card-talk.js";
import { chatAssets } from "./chat-assets.js";
import { assert, cost, EASE, h, icon, nowSecs, present, signal, still, tokens } from "./dom.js";
import { evidencePane } from "./evidence.js";
import { facetStrip, isOwn } from "./facets.js";
import { loadShelf, putCard, state, subscribe } from "./state.js";
import { visionReview } from "./vision.js";
import { span } from "./usage.js";

const KINDS = {
  direction: ["Direction", "direction"], question: ["Question", "chat"],
  merge: ["Merge", "merge"], profile: ["Profile", "profile"], vision: ["Vision", "direction"],
};
/** Opens the whole change, where no facet stands for it. No facet has this key. */
const CHANGE = ":change";

/** What a card is: a kind this version does not know is still a decision to make. */
export function kindOf({ kind }) {
  const [name, glyph] = Object.hasOwn(KINDS, kind) ? KINDS[kind] : ["Decision", "inbox"];
  return h("span.card-kind", {}, icon(glyph, 16), name);
}
export const titleOf = (card) => card.title ?? card.question;

function ago(at) {
  const secs = nowSecs() - at;
  return secs < 60 ? "just now" : `${span(secs)} ago`;
}
export const waited = (card) => ago(card.created_at);

/** How a settled card ended, in a word or two. */
export function outcomeOf(card) {
  if (card.state === "withdrawn") return "Withdrawn";
  if (card.state === "overtaken") return "Overtaken";
  assert(card.resolution, "a resolved card has an answer");
  return card.resolution.label ?? "Answered in words";
}

function consequence(card) {
  const why = card.settled_why;
  if (card.state === "withdrawn") return why ? `The orchestrator took it back: ${why}` : "The orchestrator took it back.";
  if (card.state === "overtaken") return `No answer is needed any more: ${why}`;
  const commit = card.commit_sha?.slice(0, 7);
  return {
    merge: card.taken_back_by
      ? [`You had authorized merging ${commit}. `, h("a.inline", { href: `#/inbox/${card.taken_back_by}` }, "A later answer"), " took that back."]
      : `You authorized merging ${commit}. The orchestrator merges it.`,
    approve: card.kind === "vision" ? "The approved revision is in Vision history." : "The profile is changed.",
    reject: card.kind === "vision" ? "Vision stays as it is." : "The profile stays as it is.",
    defer: "The orchestrator will decide.",
    answer: card.kind === "merge"
      ? "Nothing is merged. This answer also revokes earlier approval."
      : "The orchestrator has your answer.",
  }[card.resolution.effect];
}

/** Where an answer is on its way to one item: the worker has it, or when it will. */
function arrival({ item: id, read }) {
  if (read) return "has read it";
  const item = state.items.get(id);
  if (!item) return "gets it";
  if (item.merged_at || item.state === "cancelled") return "no longer needs it";
  return { queued: "starts with it", blocked: "starts with it", running: "reads it at its next step" }[item.state] ?? "reads it when it runs again";
}

function itemLink(id, { named = true } = {}) {
  const title = named && state.items.get(id)?.title;
  return h("a.item-link", { href: `#/item/${id}` }, h("span.ref", {}, `#${id}`), title && ` ${title}`);
}

/** For work built on other work, what a merge brings beside the item itself. */
function alsoLands({ earlier, with: items }) {
  const commits = `${earlier} earlier ${earlier === 1 ? "commit" : "commits"}`;
  return h("div.card-blocks", {}, h("strong", {}, "Also lands"),
    h("ul", {}, items.map((id) => h("li", {}, itemLink(id))), h("li", {}, commits)));
}

function heading(card) {
  const { lands } = card;
  const item = state.items.get(card.item_id);
  const stopped = item && ["failed", "cancelled"].includes(item.state);
  const pr = card.pr_url && /^https:\/\//.test(card.pr_url)
    && h("a.inline", { href: card.pr_url, target: "_blank", rel: "noopener noreferrer" }, "Pull request", icon("link", 13));
  return present([
    h("p.card-about", {}, kindOf(card), card.item_id !== null ? itemLink(card.item_id) : card.repo && h("span", {}, card.repo),
      stopped && h("span.item-stopped", {}, icon(item.state, 14), item.state),
      card.commit_sha && card.kind === "merge" && h("code", { title: card.commit_sha }, card.commit_sha.slice(0, 7)),
      lands && h("span", {}, "into ", h("code", {}, lands.into)), pr, h("span.card-age")),
    h("h1", {}, titleOf(card)),
    lands?.earlier > 0 && alsoLands(lands),
    card.state === "open" && card.blocks.length > 0 && h("div.card-blocks", {}, h("strong", {}, "Waiting for your answer"),
      h("ul", {}, card.blocks.map((id) => h("li", {}, itemLink(id, { named: id !== card.item_id }))))),
    card.state !== "open" && h("p.card-blocks", {}, icon(card.resolution ? "check" : "cancelled", 14), outcomeOf(card)),
  ]);
}

/** Says what is wrong with a card or what moved under it, and offers to have it read again. */
function notice(card, recheck) {
  if (card.state !== "open") return [];
  if (card.work === "composing") return [h("p.card-working", {}, signal("thinking"), card.title ? "Reading it again…" : "Writing this card…")];
  const said = card.problem ? `The card agent could not write this card: ${card.problem}`
    : card.stale ? `This may be out of date: ${card.stale}.` : card.withheld;
  if (!said) return [];
  return [h("p.card-notice", {}, h("span", {}, said), h("button.button", { type: "button", onclick: recheck }, card.problem ? "Try again" : "Check again"))];
}

/** What approving gives away, in Aeon's words: neither the diff nor the card agent has to say it. */
function grantNotice({ repo, grants }) {
  return h("section.card-grant", {},
    h("p", {}, h("strong", {}, `Approving lets the orchestrator merge in ${repo} without asking you.`),
      " This is the authority it gets, in full:"),
    h("pre", {}, grants));
}

function optionRow(option, index, { suggested, earlier }) {
  return h("label.option", {},
    h("input", { type: "radio", name: "answer", value: option.label }),
    h("span.option-key", { "aria-hidden": "true" }, h("span", {}, index + 1), icon("check", 14)),
    h("span.option-text", {}, h("span.option-title", {}, h("strong", {}, option.label),
      earlier && h("span.option-earlier", {}, "Your earlier pick"), suggested && h("span.option-suggested", {}, "Recommended")), option.detail && h("span", {}, option.detail)));
}

/** Says why the choices are not the ones expected: no merge yet, or a pick that was set aside. */
function answersNote(card, earlier) {
  const said = [
    card.withheld && ["Merge is not on offer. ", card.withheld],
    earlier !== null && ["This card changed. ", `“${earlier}” is no longer picked: read it again, then choose.`],
  ].filter(Boolean);
  return said.map(([what, why]) => h("p.answers-note", { role: "status" }, h("strong", {}, what), why));
}

/**
 * The answers as one group of choices: picking one commits nothing, the button under it does.
 * `earlier` is what was picked, and `refusal` what was said, before the card changed under them.
 * `onRefused` is called once an answer could not be given.
 */
function answerForm(card, { resolve, onRefused, earlier = null, refusal = null }) {
  const submit = h("button.button.primary", { type: "submit", disabled: true }, "Choose an answer");
  const problem = h("p.problem", { role: "alert", hidden: refusal === null }, refusal);
  const options = h("div.options", { role: "radiogroup", "aria-label": "Answers" }, card.options.map((option, index) =>
    optionRow(option, index, { suggested: option.label === card.suggest, earlier: option.label === earlier })));
  const picked = () => options.querySelector("input:checked")?.value ?? null;
  const el = h("form.answers", {}, h("h2", {}, "Your decision"), answersNote(card, earlier), options, h("div.answer-commit", {}, submit), problem);
  let sending = false;
  el.addEventListener("change", () => {
    submit.textContent = picked();
    submit.disabled = false;
  });
  el.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (picked() === null || submit.disabled || sending) return;
    sending = true;
    options.inert = true;
    submit.disabled = true;
    problem.hidden = true;
    try {
      await resolve({ choice: { label: picked(), revision: card.revision } });
    } catch (err) {
      sending = false;
      options.inert = false;
      problem.textContent = `Not answered: ${err.message}`;
      problem.hidden = false;
      submit.disabled = false;
      if (document.activeElement === document.body) options.querySelector("input:checked")?.focus();
      onRefused();
    }
  });
  return {
    el,
    sending: () => sending,
    /** What carries over to the form of the changed card. */
    left: () => ({ earlier: picked() ?? earlier, refusal: problem.hidden ? null : problem.textContent }),
    focus() {
      const inputs = [...options.querySelectorAll("input")];
      (inputs.find(({ value }) => value === earlier) ?? inputs[0]).focus({ preventScroll: true });
    },
  };
}

function outcome(card, arrivals, next) {
  const words = card.resolution?.words;
  const given = h("p.outcome-answer", {}, icon(card.state === "resolved" ? "check" : "cancelled", 18), h("strong", {}, outcomeOf(card)));
  return h("div.outcome", { role: "status" }, given, words && h("blockquote", {}, words), h("p.muted", {}, consequence(card)), arrivals, next);
}

/** Close the space between the answer and the discussion. */
function settleInto(host, ended) {
  const height = host.offsetHeight;
  ended.dataset.fresh = "yes";
  host.replaceChildren(ended);
  if (still()) return;
  host.animate([{ height: `${height}px` }, { height: `${host.offsetHeight}px` }], { duration: 240, easing: EASE });
}

/** A written card that has nothing to see for oneself. A profile card shows its change itself. */
function lacksEvidence(card) {
  return card.title !== null && !card.backed && card.kind !== "profile";
}

/** What a card cannot show and the operator would miss, or null. */
function gapOf(card) {
  const { unpictured } = card;
  const writing = card.title === null && card.work === "composing";
  const others = unpictured?.files > 1 ? ` and ${unpictured.files - 1} more` : "";
  const unseen = unpictured && !writing && `This changes the interface (${unpictured.first}${others}), and no comparison shows it before and after.`;
  if (lacksEvidence(card)) {
    return { title: "No evidence", text: present(["Nothing on this card shows that it is so.", unseen]).join(" ") };
  }
  return unseen ? { title: "No before and after", text: unseen } : null;
}

/** Whether there is a change that no facet on the card leads to. */
function hidesChange(card) {
  return card.has_diff && card.kind !== "profile" && card.kind !== "vision" && card.facets.every(isOwn);
}

/** The size of the change, where no facet stands for it: a click shows the change itself. */
function changeButton(card, onclick) {
  return h("button.change-open", { type: "button", onclick, "aria-expanded": "false", dataset: { facet: CHANGE } },
    icon("branch", 15), h("span", {}, "The change"), card.change && h("span.muted", {}, card.change));
}

function spentLine({ model, runs, tokens: used, cost_usd }) {
  if (!runs) return [];
  return [`Written by ${model} in ${runs} ${runs === 1 ? "run" : "runs"}, ${tokens(used)} tokens, ${cost(cost_usd)}. `,
    h("a.inline", { href: "#/profile/cards" }, "Card agent settings")];
}

/** Rebuilds a part of the card only when what it shows has changed: the rest keeps its state. */
function part(tag, shows, build) {
  const el = h(tag);
  let drawn = null;
  return {
    el,
    update(card) {
      const now = JSON.stringify(shows(card));
      if (now === drawn) return;
      drawn = now;
      el.replaceChildren(...build(card));
      el.hidden = el.childElementCount === 0;
    },
  };
}

/**
 * Shows one card and keeps it current until `leave()`. `next` is the button that leads on
 * from a settled card.
 */
export function cardView(id, { back, next }) {
  let card = state.cards.get(id);
  assert(card, "an open view has its card");
  /** The key of the facet whose evidence is open, or `CHANGE`. */
  let opened = null;

  const resolve = async (body) => {
    if (review && body.choice) {
      assert(review.dataset.base && !answers.inert, "read the Vision diff before deciding");
      body = { vision: { ...body.choice, repo: card.repo, base: Number(review.dataset.base) } };
    }
    putCard((await post(`/api/cards/${id}/resolve`, body)).card);
  };
  const recheck = async (event) => {
    const button = event.currentTarget;
    button.disabled = true;
    try {
      putCard((await post(`/api/cards/${id}/recheck`)).card);
    } catch (err) {
      button.after(h("span.problem", { role: "alert" }, `It could not be read again: ${err.message}`));
      button.disabled = false;
    }
  };

  const assets = chatAssets();
  const referencesOf = ({ repo, item_id }) => ({ repo, ...assets.options(item_id) });
  const answers = h("div.card-answers");
  const review = card.kind === "vision" && visionReview(card, answers);
  const talk = cardTalk(card, {
    answer: (text, revision) => resolve({ said: { text, revision } }), references: referencesOf(card), answers, showRevision,
  });
  const evidence = evidencePane(id, { onClose: () => pick(null) });
  const toggle = (key) => look(opened === key ? null : key);

  const head = part("header.card-head", ({ kind, item_id, repo, pr_url, commit_sha, lands, title, question, blocks, state: status }) =>
    [kind, item_id, repo, pr_url, commit_sha, lands, title, question, blocks, status,
      state.items.get(item_id)?.state, [item_id, ...blocks, ...lands?.with ?? []].map((each) => state.items.get(each)?.title)], heading);
  const notices = part("div.card-notices", ({ state: now, work, problem, stale, withheld, title }) => [now, work === "composing", problem, stale, withheld, title === null], (now) => notice(now, recheck));
  const grant = part("div", ({ repo, grants }) => [repo, grants], (now) => (now.grants ? [grantNotice(now)] : []));
  const strip = part("div", ({ facets }) => facets, ({ facets }) => [facetStrip(facets, toggle)]);
  const facets = h("div.card-facets", {}, strip.el);
  const canvas = canvasView(facets, referencesOf);
  const gap = part("div.card-gap", (now) => [gapOf(now), now.state === "open" && !now.work],
    (now) => (gapOf(now) ? [gapView(gapOf(now), now.state === "open" && !now.work ? findProof : null)] : []));
  const changeOpener = part("div", (now) => [hidesChange(now), now.change], (now) => (hidesChange(now) ? [changeButton(now, () => toggle(CHANGE))] : []));
  const change = h("div.card-change", {}, changeOpener.el);
  const shelfProblem = h("p.problem", { role: "alert", hidden: true });
  const arrivals = part("ul.told", ({ told }) => told.map((each) => [each, arrival(each), state.items.get(each.item)?.title]),
    ({ told }) => told.map((each) => h("li", {}, itemLink(each.item), h("span.muted", {}, arrival(each)))));
  const parts = [head, notices, grant, strip, canvas, gap, changeOpener, arrivals];
  const spent = part("p.card-spent.muted", ({ agent }) => agent, ({ agent }) => spentLine(agent));
  const el = h("article.card", { tabindex: "-1", "aria-label": "Card" }, h("div.card-column", {}, back,
    h("div.card-read", {}, head.el, notices.el, grant.el, review, canvas.el, shelfProblem, gap.el, change),
    h("div.card-act", {}, answers, talk.el, spent.el)));

  /** What can be opened: the facets from the weightiest down, then the change. */
  const openers = () => [
    ...[...card.facets].sort((a, b) => (b.level ?? -1) - (a.level ?? -1)).map(({ key }) => key),
    ...(hidesChange(card) ? [CHANGE] : []),
  ];

  function pick(key) {
    opened = openers().includes(key) ? key : null;
    for (const button of el.querySelectorAll("[data-facet]")) button.setAttribute("aria-expanded", String(button.dataset.facet === opened));
    const host = opened === null || opened === CHANGE ? change : facets;
    // Put back where it is, it would lose its place.
    if (evidence.el.parentElement !== host) host.append(evidence.el);
    if (opened === CHANGE) return evidence.showFiles(card.revision);
    if (opened !== null) return evidence.showFacet(card.facets.find((each) => each.key === opened), card.revision, card.state === "open" ? askAbout : null);
    if (card.kind === "profile" && card.has_diff) return evidence.showText(card.revision);
    evidence.hide();
  }

  /** Opens the evidence and brings it into view, but never scrolls what it belongs to out of it. */
  async function look(key) {
    await pick(key);
    const opener = el.querySelector('[data-facet][aria-expanded="true"]');
    if (opened !== key || !opener) return;
    const pane = el.parentElement.getBoundingClientRect();
    const below = evidence.el.getBoundingClientRect().bottom - pane.bottom;
    const above = opener.getBoundingClientRect().top - pane.top;
    const by = Math.min(below + 12, above - 12);
    if (by > 0) el.parentElement.scrollBy({ top: by, behavior: still() ? "auto" : "smooth" });
  }

  /** Leads to the first part the last revision touched, or to the top when it was all of it. */
  function showRevision() {
    const target = canvas.el.querySelector(":scope > [data-revised]") ?? head.el;
    target.scrollIntoView({ block: target === head.el ? "start" : "center", behavior: still() ? "auto" : "smooth" });
  }

  async function askAbout(facet) {
    const question = isOwn(facet) ? `“${facet.label}”: what does that rest on?` : `Check “${facet.label}”: what does the change do there? Put it on the card.`;
    try {
      await talk.ask(question);
    } catch (err) {
      evidence.el.append(h("p.problem", { role: "alert" }, `Not asked: ${err.message}`));
    }
  }

  const findProof = () => talk.ask("Find something I can see for myself: pictures of before and after, a recording, measurements or test output. Put it on the card, or say why there is none.");

  /** The orchestrator's shelf always comes with the page; an old item's has to be asked for. */
  let shelfAsked = false;
  function bringFiles() {
    const owner = card.item_id;
    const needed = owner !== null && !state.shelves.has(owner) && card.canvas.some(({ kind }) => kind === "file" || kind === "pair");
    if (!needed || shelfAsked) return;
    shelfAsked = true;
    loadShelf(owner).catch((err) => {
      shelfProblem.textContent = `Could not load its files: ${err.message}`;
      shelfProblem.hidden = false;
    });
  }

  /** Both the answers and the evidence belong to one revision of one card. */
  let drawn = "";
  let form = null;
  function drawAnswers() {
    const now = JSON.stringify([card.state, card.revision, card.options, card.withheld, card.suggest, card.resolution, card.taken_back_by, card.told.length > 0]);
    // An answer on its way hears back on the form that sent it.
    if (now === drawn || (card.state === "open" && form?.sending())) return;
    const answering = answers.contains(document.activeElement) || !!answers.querySelector(".options[inert]") || talk.sending();
    const first = drawn === "";
    drawn = now;
    if (card.state === "open") {
      const focused = answers.contains(document.activeElement);
      form = answerForm(card, { resolve, onRefused: drawAnswers, ...form?.left() });
      answers.replaceChildren(form.el);
      if (focused) form.focus();
      return;
    }
    const ended = outcome(card, arrivals.el, next());
    if (first) return answers.replaceChildren(ended);
    settleInto(answers, ended);
    if (answering) {
      (ended.querySelector("button") ?? el).focus({ preventScroll: true });
      answers.scrollIntoView({ block: "nearest" });
    }
  }

  function update() {
    const latest = state.cards.get(id);
    const revised = latest.revision !== card.revision;
    const facetsBefore = JSON.stringify(card.facets);
    // Closing a long form at the bottom would otherwise pull the entire canvas down.
    const pane = el.parentElement;
    if (card.state === "open" && latest.state !== "open" && pane?.scrollTop > 0) {
      el.style.minHeight = `max(100%, ${pane.scrollTop + pane.clientHeight}px)`;
    }
    card = latest;
    el.dataset.kind = card.kind;
    el.dataset.state = card.state;
    for (const each of parts) each.update(card);
    drawAnswers();
    talk.update(card);
    bringFiles();
    spent.update(card);
    // The strip was drawn anew, or the diff behind it is another one.
    if (revised || facetsBefore !== JSON.stringify(card.facets)) pick(opened);
    age();
  }

  function age() {
    const revised = card.state === "open" && card.revised ? `. Revised ${ago(card.revised.at)}` : "";
    el.querySelector(".card-age").textContent = `Asked ${waited(card)}${revised}`;
  }

  const stops = [
    subscribe("cards", (changed) => { if (changed === id) update(); }),
    subscribe("items", () => [head, arrivals].forEach((each) => each.update(card))),
    subscribe("assets", () => canvas.update(card)),
  ];
  update();
  pick(null);
  return {
    el, age,
    shown: () => talk.shown(el.parentElement),
    ask: () => talk.focus(),
    choose(number) {
      const input = answers.querySelectorAll(".option input")[number - 1];
      if (!input || input.closest("[inert]")) return false;
      input.click();
      input.focus({ preventScroll: true });
      input.closest(".option").scrollIntoView({ block: "center" });
      return true;
    },
    /** Opens the weightiest facet, then steps through the rest. */
    evidence() {
      const order = openers();
      if (order.length === 0) return;
      look(order[order.indexOf(opened) + 1] ?? null);
      el.querySelector('[data-facet][aria-expanded="true"]')?.focus({ preventScroll: true });
    },
    closeEvidence() {
      if (opened === null) return false;
      pick(null);
      return true;
    },
    leave() {
      canvas.leave();
      talk.leave();
      assets.destroy();
      stops.forEach((stop) => stop());
    },
  };
}
