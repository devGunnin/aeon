// Runs before first paint so the page never flashes the wrong theme.
// The choice is `light`, `dark` or `auto`; `?theme=` overrides it for one visit.
(function () {
  "use strict";
  var KEY = "agora.theme";
  var CHOICES = ["auto", "light", "dark"];
  var system = window.matchMedia("(prefers-color-scheme: dark)");

  function stored() {
    var asked = new URLSearchParams(window.location.search).get("theme");
    var saved = window.localStorage.getItem(KEY);
    var choice = asked || saved || "auto";
    return CHOICES.indexOf(choice) === -1 ? "auto" : choice;
  }

  function apply(choice) {
    var dark = choice === "dark" || (choice === "auto" && system.matches);
    document.documentElement.dataset.theme = dark ? "dark" : "light";
    document.documentElement.dataset.themeChoice = choice;
  }

  function choose(choice) {
    if (CHOICES.indexOf(choice) === -1) {
      throw new Error("Agora: unknown theme " + choice);
    }
    window.localStorage.setItem(KEY, choice);
    apply(choice);
  }

  system.addEventListener("change", function () {
    apply(stored());
  });
  apply(stored());
  window.agoraTheme = { choose: choose, current: stored, choices: CHOICES };
})();
