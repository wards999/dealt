// The command box: type to do anything or find any conversation.
import { $, h } from "./util.js";

const SHOWN = 9;

/**
 * Each command is { name, hint, picture, run }. `search` is offered for whatever
 * was typed.
 */
export function openPalette(commands, search) {
  const box = $("palette");
  let found = [];
  let at = 0;
  const input = h("input", { type: "text", placeholder: "What do you want to do?", "aria-label": "Command", role: "combobox",
    "aria-expanded": "true", "aria-controls": "palette-list", autocomplete: "off", spellcheck: "false" });
  const list = h("ul", { id: "palette-list", role: "listbox" });
  const choose = (c) => { box.close(); c.run(); };
  const mark = () => {
    [...list.children].forEach((el, i) => el.setAttribute("aria-selected", String(i === at)));
    list.children[at]?.scrollIntoView({ block: "nearest" });
    if (found.length) input.setAttribute("aria-activedescendant", `command-${at}`);
  };
  const draw = () => {
    const text = input.value.trim();
    const words = text.toLowerCase().split(/\s+/).filter(Boolean);
    found = commands.filter((c) => words.every((w) => `${c.name} ${c.hint ?? ""}`.toLowerCase().includes(w)))
      // What starts with the typed text comes first; otherwise the order stays.
      .sort((a, b) => b.name.toLowerCase().startsWith(text.toLowerCase()) - a.name.toLowerCase().startsWith(text.toLowerCase())).slice(0, SHOWN);
    if (text) found.push(search(text));
    at = 0;
    list.replaceChildren(...found.map((c, i) => h("li", { id: `command-${i}`, role: "option", onclick: () => choose(c),
      onpointermove: () => { if (at !== i) { at = i; mark(); } } }, c.picture(), h("span", {}, c.name), c.hint ? h("small", {}, c.hint) : null)));
    mark();
  };
  input.addEventListener("input", draw);
  input.addEventListener("keydown", (e) => {
    const by = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (by) at = (at + by + found.length) % found.length;
    else if (e.key !== "Enter" || !found[at]) return;
    e.preventDefault();
    if (by) mark();
    else choose(found[at]);
  });
  box.replaceChildren(input, list);
  draw();
  box.showModal();
  input.focus();
}
