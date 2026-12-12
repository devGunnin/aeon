// The message field: grows with its text, completes slash commands, sends on Enter.

import { assert, h } from "./dom.js";
import { suggestions } from "./commands.js";

const MAX_FIELD_PX = 220;

function suggestionRow(command, selected, pick) {
  return h(
    "button.suggestion",
    {
      type: "button",
      role: "option",
      "aria-selected": selected ? "true" : "false",
      // mousedown, not click: the field must keep its focus.
      onmousedown: (event) => {
        event.preventDefault();
        pick(command);
      },
    },
    h("span.suggestion-name", {}, [command.name, command.args].filter(Boolean).join(" ")),
    h("span.suggestion-help", {}, command.help),
  );
}

/** The command list above the field: what it offers follows the field's text. */
function createSuggestions(field) {
  const list = h("div.suggestions", { role: "listbox", "aria-label": "Commands", hidden: true });
  let offered = [];
  let selected = 0;

  function offer() {
    offered = suggestions(field.value).filter((command) => command.name !== field.value);
    selected = Math.min(selected, Math.max(0, offered.length - 1));
    list.hidden = offered.length === 0;
    list.replaceChildren(...offered.map((command, index) => suggestionRow(command, index === selected, pick)));
  }

  function pick(command) {
    assert(typeof command.name === "string" && command.name.startsWith("/"), "a command starts with /");
    field.value = command.args ? `${command.name} ` : command.name;
    offer();
    field.focus();
  }

  return {
    list,
    offer,
    isOpen: () => offered.length > 0,
    restart: () => {
      selected = 0;
      offer();
    },
    move: (step) => {
      assert(offered.length > 0, "nothing is offered to move through");
      selected = (selected + step + offered.length) % offered.length;
      offer();
    },
    pickSelected: () => pick(offered[selected]),
    close: () => {
      offered = [];
      list.hidden = true;
    },
  };
}

/** What a key does in the field; true when it was used up. */
function handleKey(event, commands, submit) {
  if (commands.isOpen()) {
    if (event.key === "ArrowDown") commands.move(1);
    else if (event.key === "ArrowUp") commands.move(-1);
    else if (event.key === "Tab" || event.key === "Enter") commands.pickSelected();
    else if (event.key === "Escape") commands.close();
    else return false;
    return true;
  }
  if (event.key !== "Enter" || event.shiftKey || event.isComposing) return false;
  // On a touch keyboard Enter makes a new line; the button sends.
  if (window.matchMedia("(pointer: coarse)").matches) return false;
  submit();
  return true;
}

/** Builds the composer; `send(text)` resolves to whether it went: if not, the text stays. */
export function createComposer(send) {
  assert(typeof send === "function", "the composer needs send()");
  const field = h("textarea.composer-field", {
    rows: "1",
    name: "message",
    placeholder: "Message the orchestrator, or type / for commands",
    "aria-label": "Message the orchestrator",
    autocomplete: "off",
  });
  const commands = createSuggestions(field);
  const button = h("button.composer-send", { type: "submit" }, "Send");
  const form = h("form.composer", {}, commands.list, field, button);

  function grow() {
    field.style.height = "auto";
    field.style.height = `${Math.min(field.scrollHeight, MAX_FIELD_PX)}px`;
  }

  async function submit() {
    const text = field.value.trim();
    if (text === "" || button.disabled) return;
    button.disabled = true;
    field.value = "";
    let sent = false;
    try {
      sent = await send(text);
    } finally {
      // A message that was not sent goes back, in front of what was typed meanwhile.
      if (!sent) field.value = [text, field.value].filter((part) => part !== "").join("\n");
      button.disabled = false;
      grow();
      commands.offer();
    }
  }

  field.addEventListener("input", () => {
    grow();
    commands.restart();
  });
  field.addEventListener("keydown", (event) => {
    if (handleKey(event, commands, submit)) event.preventDefault();
  });
  field.addEventListener("blur", commands.close);
  field.addEventListener("focus", commands.offer);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    submit();
  });
  return { form, field };
}
