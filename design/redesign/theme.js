"use strict";
const systemTheme = matchMedia("(prefers-color-scheme: dark)");
const reduceMotion = matchMedia("(prefers-reduced-motion: reduce)");
const themes = ["light", "auto", "dark"];
const page = document.documentElement;
const themeRequest = new URLSearchParams(location.search).get("theme");
const still = () => page.dataset.calm === "on" || reduceMotion.matches;

function chooseTheme(choice) {
  if (!themes.includes(choice)) throw Error("Unknown appearance");
  const dark = choice === "dark" || choice === "auto" && systemTheme.matches;
  page.dataset.theme = dark ? "dark" : "light";
  page.dataset.choice = choice;
  for (const button of document.querySelectorAll("[data-choice-button]")) {
    button.setAttribute("aria-pressed", button.dataset.choiceButton === choice);
  }
}

chooseTheme(themes.includes(themeRequest) ? themeRequest : "auto");
systemTheme.addEventListener("change", () => chooseTheme(page.dataset.choice));
