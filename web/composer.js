import { attachButton, createAttachments } from "./attach.js";
import { suggestions } from "./commands.js";
import { dictation } from "./dictation.js";
import { assert, h, icon } from "./dom.js";

const MAX_FIELD_PX = 180;
const COMMAND_LIST_ID = "commands";

function suggestionRow(command, index, pick) {
  assert(command.name.startsWith("/"), "a command starts with /");
  assert(Number.isInteger(index) && index >= 0, "a suggestion has an option index");
  return h("button.suggestion", {
    type: "button", id: `command-${index}`, role: "option", tabindex: "-1", "aria-selected": "false",
    onmousedown: (event) => event.preventDefault(),
    onclick: () => pick(command),
  },
  h("span.suggestion-name", {}, command.name, command.args && h("small", {}, ` ${command.args}`)),
  h("span.suggestion-help", {}, command.help));
}

function createSuggestions(field, shortcut) {
  const list = h("div.commands", { id: COMMAND_LIST_ID, role: "listbox", "aria-label": "Commands", hidden: true });
  let offered = [];
  let selected = 0;

  function select() {
    const option = list.children[selected];
    assert(option && offered[selected], "the selected command has an option");
    assert(option.parentElement === list, "the selected option belongs to this menu");
    list.querySelector('[aria-selected="true"]')?.setAttribute("aria-selected", "false");
    option.setAttribute("aria-selected", "true");
    field.setAttribute("aria-activedescendant", option.id);
    option.scrollIntoView({ block: "nearest" });
  }

  function show(open) {
    list.hidden = !open;
    shortcut.setAttribute("aria-expanded", String(open));
    if (!open) field.removeAttribute("aria-activedescendant");
  }

  function pick(command) {
    assert(offered.includes(command), "only an offered command can be completed");
    assert(command.name.startsWith("/"), "a command starts with /");
    field.value = command.args ? `${command.name} ` : command.name;
    field.focus({ preventScroll: true });
    field.dispatchEvent(new Event("input"));
  }

  function offer() {
    offered = suggestions(field.value).filter((command) => command.name !== field.value.toLowerCase());
    selected = 0;
    list.replaceChildren(...offered.map((command, index) => suggestionRow(command, index, pick)));
    show(offered.length > 0);
    if (offered.length > 0) select();
  }

  return {
    list, offer,
    isOpen: () => !list.hidden,
    move: (step) => {
      assert(offered.length > 0 && !list.hidden, "the menu must be open to move selection");
      assert(step === 1 || step === -1, "selection moves by one option");
      selected = (selected + step + offered.length) % offered.length;
      select();
    },
    pickSelected: () => pick(offered[selected]),
    close: () => show(false),
  };
}

function handleKey(event, commands, form) {
  assert(event.currentTarget === form.elements.message, "composer shortcuts come from the message field");
  assert(typeof event.key === "string", "a keyboard event has a key");
  if (event.isComposing) return false;
  if (commands.isOpen()) {
    if (event.key === "ArrowDown") commands.move(1);
    else if (event.key === "ArrowUp") commands.move(-1);
    else if (event.key === "Tab" || event.key === "Enter") commands.pickSelected();
    else if (event.key === "Escape") commands.close();
    else return false;
    return true;
  }
  if (event.key !== "Enter" || event.shiftKey || window.matchMedia("(pointer: coarse)").matches) return false;
  form.requestSubmit();
  return true;
}

function bindShortcuts(form, commands, shortcut) {
  const field = form.elements.message;
  assert(field instanceof HTMLTextAreaElement, "the composer has a message field");
  assert(shortcut.form === form, "the shortcut belongs to the composer");
  field.addEventListener("keydown", (event) => {
    if (handleKey(event, commands, form)) event.preventDefault();
  });
  field.addEventListener("blur", commands.close);
  field.addEventListener("focus", commands.offer);
  shortcut.addEventListener("click", () => {
    field.value = field.value ? "" : "/";
    field.focus({ preventScroll: true });
    field.dispatchEvent(new Event("input"));
  });
}

/**
 * Builds the composer around `send(text, images)`. A message is what is there when it is sent;
 * what comes later is for the next. A failed send restores the text in front of any new input,
 * and the images stay in the tray until they are sent.
 */
export function createComposer(send) {
  assert(typeof send === "function", "the composer needs send()");
  const field = h("textarea.composer-field", {
    rows: 1, name: "message", placeholder: "Message the orchestrator…",
    "aria-label": "Message the orchestrator", autocomplete: "off",
    "aria-autocomplete": "list", "aria-controls": COMMAND_LIST_ID,
  });
  const shortcut = h("button.shortcut", {
    type: "button", "aria-controls": COMMAND_LIST_ID, "aria-expanded": "false",
  }, h("kbd", {}, "/"), "Commands");
  const commands = createSuggestions(field, shortcut);
  const button = h("button.send", { type: "submit", "aria-label": "Send message", disabled: true }, icon("up", 19));
  const attachments = createAttachments(field, () => updateButton());
  const voice = dictation(field);
  const tools = h("div.composer-tools", {}, attachButton((files) => attachments.add(files)), shortcut, voice.control);
  const form = h("form.composer", {}, commands.list, attachments.refusals, attachments.tray, field,
    h("div.between", {}, tools, button), voice.note);
  assert(field.form === form && button.form === form, "composer controls belong to the same form");
  let pending = false;

  function updateButton() {
    button.disabled = pending || (!field.value.trim() && attachments.isEmpty());
  }

  function updateField() {
    field.style.height = "auto";
    field.style.height = `${Math.min(field.scrollHeight, MAX_FIELD_PX)}px`;
    shortcut.disabled = field.value !== "" && field.value !== "/";
    updateButton();
    if (document.activeElement === field) commands.offer();
    else commands.close();
  }

  async function submit(event) {
    event.preventDefault();
    assert(event.currentTarget === form, "the send came from this composer");
    // Enter while dictating ends the recording: its words go into the box, to be read first.
    if (voice.busy()) {
      voice.finish();
      return;
    }
    const text = field.value.trim();
    if (pending || (!text && attachments.isEmpty())) return;
    pending = true;
    field.value = "";
    updateField();
    assert(button.disabled, "only one request can be sent at a time");
    if (!window.matchMedia("(pointer: coarse)").matches) field.focus({ preventScroll: true });
    let images = null;
    let sent = false;
    try {
      images = await attachments.take();
      sent = images !== null && await send(text, images);
    } finally {
      pending = false;
      if (sent) {
        attachments.clear(images);
        updateButton();
      } else {
        if (images) attachments.putBack(images);
        field.value = [text, field.value].filter(Boolean).join("\n");
        updateField();
      }
    }
  }

  field.addEventListener("input", updateField);
  bindShortcuts(form, commands, shortcut);
  form.addEventListener("submit", submit);
  return {
    form, field, refresh: updateField,
    cancelDictation: voice.cancel,
    onPaste: attachments.onPaste,
    acceptDrops: (area) => attachments.acceptDrops(area, form),
  };
}
