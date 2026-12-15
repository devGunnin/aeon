// One card: the decision, what the change does, the answers, and the talk under it.

import { post } from "./api.js";
import { cardTalk } from "./card-talk.js";
import { assert, cost, EASE, h, icon, nowSecs, present, signal, still, tokens } from "./dom.js";
import { evidencePane } from "./evidence.js";
import { facetStrip } from "./facets.js";
import { optionSides, proofView, shownFiles, sidesView } from "./proof.js";
import { loadShelf, putCard, state, subscribe } from "./state.js";
import { span } from "./usage.js";

// As in inbox.css: from here on the evidence has a column of its own.
const ROOMY = 1400;
const KINDS = { merge: "Merge", decision: "Decision", question: "Question", profile: "Profile" };

/** What a card is: a kind this version does not know is still a decision to make. */
export const kindOf = (card) => KINDS[card.kind] ?? "Decision";
export const titleOf = (card) => card.title ?? card.question;

export function waited(card) {
  const secs = nowSecs() - card.created_at;
  return secs < 60 ? "just now" : `${span(secs)} ago`;
}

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
    approve: "The profile is changed.",
    reject: "The profile stays as it is.",
    defer: "The orchestrator decides.",
    answer: card.kind === "merge" ? "The orchestrator has your answer. Nothing is merged, and an earlier permission no longer counts." : "The orchestrator has your answer.",
  }[card.resolution.effect];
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
  const pr = card.pr_url && /^https:\/\//.test(card.pr_url)
    && h("a.inline", { href: card.pr_url, target: "_blank", rel: "noopener noreferrer" }, "Pull request", icon("link", 13));
  return present([
    h("p.card-about", {}, h("span", {}, kindOf(card)), card.item_id !== null ? itemLink(card.item_id) : card.repo && h("span", {}, card.repo), lands && h("span", {}, "into ", h("code", {}, lands.into)), pr, h("span.card-age")),
    h("h1", {}, titleOf(card)),
    card.about && h("p.card-what", {}, card.about),
    lands?.earlier > 0 && alsoLands(lands),
    card.blocks.length > 0 && h("div.card-blocks", {}, h("strong", {}, "Waiting for this"), h("ul", {}, card.blocks.map((id) => h("li", {}, itemLink(id, { named: id !== card.item_id }))))),
  ]);
}

/** Says what is wrong with a card or what moved under it, and offers to have it read again. */
function notice(card, recheck) {
  if (card.state !== "open") return [];
  if (card.work === "composing") return [h("p.card-working", {}, signal("thinking"), card.title ? "Reading it again…" : "Reading the change…")];
  const said = card.problem ? `The card agent could not write this card: ${card.problem}` : card.stale && `This may be out of date: ${card.stale}.`;
  if (!said) return [];
  return [h("p.card-notice", {}, h("span", {}, said), h("button.button", { type: "button", onclick: recheck }, card.problem ? "Try again" : "Check again"))];
}

function optionRow(option, index, suggested) {
  return h("label.option", {},
    h("input", { type: "radio", name: "answer", value: option.label, "aria-label": option.label }),
    h("span.option-key", { "aria-hidden": "true" }, h("span", {}, index + 1), icon("check", 14)),
    h("span.option-text", {}, h("strong", {}, option.label), option.detail && h("span", {}, option.detail), optionSides(option)),
    suggested && h("span.option-suggested", {}, "Suggested"));
}

/** The answers as one group of choices: picking one commits nothing, the button under it does. */
function answerForm(card, resolve) {
  const submit = h("button.button.primary", { type: "submit", disabled: true }, "Choose an answer");
  const problem = h("p.problem", { role: "alert", hidden: true });
  const options = h("div.options", { role: "radiogroup", "aria-label": "Answers" },
    card.options.map((option, index) => optionRow(option, index, option.label === card.suggest)));
  const picked = () => options.querySelector("input:checked")?.value ?? null;
  const form = h("form.answers", {}, options, h("div.answer-commit", {}, submit), problem);
  form.addEventListener("change", () => {
    submit.disabled = false;
    submit.textContent = picked();
  });
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (picked() === null || submit.disabled) return;
    submit.disabled = true;
    problem.hidden = true;
    try {
      await resolve({ choice: { label: picked(), revision: card.revision } });
    } catch (err) {
      problem.textContent = `Not answered: ${err.message}`;
      problem.hidden = false;
      submit.disabled = false;
    }
  });
  return form;
}

function outcome(card, next) {
  const words = card.resolution?.words;
  const given = h("p.outcome-answer", {}, icon(card.state === "resolved" ? "check" : "cancelled", 18), h("strong", {}, outcomeOf(card)));
  return h("div.outcome", {}, given, words && h("blockquote", {}, words), h("p.muted", {}, consequence(card)), next);
}

/** The chosen answer moves to where the outcome is told; the others are simply gone. */
function settleInto(host, ended) {
  const chosen = host.querySelector(".option:has(:checked) strong")?.getBoundingClientRect();
  const height = host.offsetHeight;
  host.replaceChildren(ended);
  if (still()) return;
  const move = { duration: 280, easing: EASE };
  host.animate([{ height: `${height}px` }, { height: `${host.offsetHeight}px` }], move);
  if (!chosen) return;
  const given = ended.querySelector(".outcome-answer strong");
  const to = given.getBoundingClientRect();
  given.animate([{ transform: `translate(${chosen.x - to.x}px, ${chosen.y - to.y}px)` }, { transform: "none" }], move);
}

function spentLine({ model, runs, tokens: used, cost_usd }) {
  if (!runs) return "";
  return `Written by ${model} in ${runs} ${runs === 1 ? "run" : "runs"}, ${tokens(used)} tokens, ${cost(cost_usd)}.`;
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
  let facet = null;

  const resolve = async (body) => putCard((await post(`/api/cards/${id}/resolve`, body)).card);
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

  const talk = cardTalk(card, { answer: (words) => resolve({ words }) });
  const evidence = evidencePane(id, { onClose: () => pick(null) });
  const parts = [
    part("header.card-head", ({ kind, item_id, repo, pr_url, lands, title, question, about, blocks }) =>
      [kind, item_id, repo, pr_url, lands, title, question, about, blocks, [...blocks, ...lands?.with ?? []].map((each) => state.items.get(each)?.title)], heading),
    part("div.card-notices", ({ state: now, work, problem, stale }) => [now, work === "composing", problem, stale], (now) => notice(now, recheck)),
    part("div.card-facets", ({ facets }) => facets, ({ facets }) => (facets.length > 0 ? [facetStrip(facets, (key) => look(facet === key ? null : key))] : [])),
    part("div.card-proof", (now) => [now.title === null, now.state === "open", now.kind, now.proof, now.proof.length === 0 && now.work, shownFiles(now)], (now) => proofView(now, now.state === "open" ? findProof : null)),
    part("div.card-sides", ({ pros, cons }) => [pros, cons], (now) => present([sidesView(now)])),
  ];
  const [head, notices, strip, proof, sides] = parts;
  const answers = h("div.card-answers");
  const spent = h("p.card-spent.muted");
  const column = h("div.card-column", {}, back, head.el, notices.el, proof.el, sides.el, strip.el, evidence.el, answers, talk.el, spent);
  const el = h("article.card", { tabindex: "-1", "aria-label": "Card" }, column);

  /** The facets from the weightiest down: the order in which their evidence is worth reading. */
  const byWeight = () => [...card.facets].sort((a, b) => (b.level ?? -1) - (a.level ?? -1)).map(({ key }) => key);

  function pick(key) {
    facet = key;
    for (const button of strip.el.querySelectorAll(".facet")) button.setAttribute("aria-expanded", String(button.dataset.facet === key));
    const found = card.facets.find((each) => each.key === key);
    const ask = card.state === "open" ? askAbout : null;
    if (found) return evidence.showFacet(found, card.revision, ask);
    if (card.kind === "profile" && card.has_diff) return evidence.showDiff(card.revision);
    evidence.hide();
  }

  /** Opens the evidence and brings it into view, but never scrolls its facet out of it. */
  async function look(key) {
    await pick(key);
    const opened = strip.el.querySelector('[aria-expanded="true"]');
    if (facet !== key || !opened) return;
    const pane = el.parentElement.getBoundingClientRect();
    const below = evidence.el.getBoundingClientRect().bottom - pane.bottom;
    const above = opened.getBoundingClientRect().top - pane.top;
    const by = Math.min(below + 12, above - 12);
    if (by > 0) el.parentElement.scrollBy({ top: by, behavior: still() ? "auto" : "smooth" });
  }

  async function askAbout({ label }) {
    try {
      await talk.ask(`Check “${label}”: what does the change do there? Put it on the card.`);
    } catch (err) {
      evidence.el.append(h("p.problem", { role: "alert" }, `Not asked: ${err.message}`));
    }
  }

  const findProof = () => talk.ask("Find evidence for this card: pictures of before and after, a recording, measurements or test output. Put it on the card, or say why there is none.");

  /** Both the answers and the evidence belong to one revision of one card. */
  let drawn = "";
  function drawAnswers() {
    const now = JSON.stringify([card.state, card.revision, card.options, card.resolution, card.taken_back_by]);
    if (now === drawn) return;
    const answering = answers.contains(document.activeElement) || talk.sending();
    const first = drawn === "";
    drawn = now;
    if (card.state === "open") return answers.replaceChildren(answerForm(card, resolve));
    const ended = outcome(card, next());
    if (first) return answers.replaceChildren(ended);
    settleInto(answers, ended);
    if (answering) (ended.querySelector("button") ?? el).focus({ preventScroll: true });
  }

  function update() {
    const revised = state.cards.get(id).revision !== card.revision;
    const facetsBefore = JSON.stringify(card.facets);
    card = state.cards.get(id);
    el.dataset.kind = card.kind;
    el.dataset.state = card.state;
    for (const each of parts) each.update(card);
    drawAnswers();
    talk.update(card);
    spent.textContent = spentLine(card.agent);
    // The strip was drawn anew, or the diff behind it is another one.
    if (revised || facetsBefore !== JSON.stringify(card.facets)) pick(facet);
    age();
  }

  function age() {
    el.querySelector(".card-age").textContent = `Asked ${waited(card)}`;
  }

  const stops = [
    subscribe("cards", (changed) => { if (changed === id) update(); }),
    subscribe("items", () => head.update(card)),
    subscribe("assets", () => proof.update(card)),
  ];
  update();
  pick(null);
  // The orchestrator's shelf always comes with the page; an old item's has to be asked for.
  if (shownFiles(card) && card.item_id !== null && !state.shelves.has(card.item_id)) {
    loadShelf(card.item_id).catch((err) => proof.el.append(h("p.problem", { role: "alert" }, `Could not load its files: ${err.message}`)));
  }
  return {
    el, age,
    shown() {
      talk.shown();
      // Its evidence has that column; without any, the weightiest facet has.
      if (facet === null && card.proof.length === 0 && el.clientWidth >= ROOMY) pick(byWeight()[0] ?? null);
    },
    ask: () => talk.focus(),
    choose(number) {
      const input = answers.querySelectorAll(".option input")[number - 1];
      if (!input) return false;
      input.click();
      input.focus({ preventScroll: true });
      input.closest(".option").scrollIntoView({ block: "nearest" });
      return true;
    },
    /** Opens the weightiest facet, then steps through the rest. */
    evidence() {
      const order = byWeight();
      if (order.length === 0) return;
      look(order[order.indexOf(facet) + 1] ?? null);
      strip.el.querySelector('[aria-expanded="true"]')?.focus({ preventScroll: true });
    },
    closeEvidence() {
      if (facet === null) return false;
      pick(null);
      return true;
    },
    leave() {
      talk.leave();
      stops.forEach((stop) => stop());
    },
  };
}
