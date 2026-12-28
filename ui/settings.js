// The settings page: the accounts, the safe senders, updates, and how the app looks. Every change of the look
// shows at once and is kept in look.json.
import { accountsSection } from "./accounts.js";
import { setLetterSize } from "./letter.js";
import { sendersSection } from "./senders.js";
import { updatesSection } from "./updates.js";
import { $, h, invoke, toast, errorText } from "./util.js";

const root = document.documentElement;
const SYSTEM = '"Segoe UI Variable Text", "Segoe UI", -apple-system, system-ui, sans-serif';

/** Each setting's choices, the standard one first. */
const CHOICES = {
  mode: { system: "Same as computer", light: "Light", dark: "Dark" },
  theme: { standard: "Standard", sand: "Sand", forest: "Forest", ocean: "Ocean", lavender: "Lavender", berry: "Berry", contrast: "High contrast" },
  density: { standard: "Standard", compact: "Compact", roomy: "Roomy" },
  size: { 100: "Standard", 90: "Small", 110: "Large", 125: "Larger", 150: "Largest" },
  letter: { 17: "Standard", 14: "Small", 20: "Large", 23: "Larger", 27: "Largest" },
  font: { standard: "Standard", arial: "Arial", verdana: "Verdana", trebuchet: "Trebuchet", calibri: "Calibri", georgia: "Georgia", mono: "Typewriter" },
  buttons: { colorful: "Colorful", plain: "Plain" },
  glow: { on: "On", off: "Off" },
  preview: { on: "Show", off: "Hide" },
  motion: { on: "On", off: "Off" },
};
/** Where the standard choice is not the first to be shown. */
const ORDER = { density: ["compact", "standard", "roomy"], size: ["90", "100", "110", "125", "150"], letter: ["14", "17", "20", "23", "27"] };

/** With one that looks alike for computers that lack it. */
const FONTS = {
  standard: SYSTEM,
  arial: 'Arial, "Helvetica Neue", sans-serif',
  verdana: "Verdana, Geneva, sans-serif",
  trebuchet: '"Trebuchet MS", "Avenir Next", sans-serif',
  calibri: 'Calibri, Carlito, "Gill Sans", sans-serif',
  georgia: 'Georgia, "Times New Roman", serif',
  mono: 'Consolas, Menlo, "Courier New", monospace',
};
const ACCENTS = { "#1f4fe0": "Blue", "#0b7a75": "Teal", "#1e7a3c": "Green", "#c2410c": "Orange", "#c62828": "Red", "#b4237f": "Pink", "#6d28d9": "Purple", "#ffd43b": "Yellow" };

const first = (name) => ({ size: "100", letter: "17" })[name] ?? Object.keys(CHOICES[name])[0];
const standard = () => ({ ...Object.fromEntries(Object.keys(CHOICES).map((name) => [name, first(name)])), accent: "" });
let look = standard();

/** Takes only what is known, so that a damaged file cannot break the app. */
function read(saved) {
  const clean = standard();
  for (const name of Object.keys(CHOICES)) if (Object.hasOwn(CHOICES[name], saved?.[name])) clean[name] = saved[name];
  if (/^#[0-9a-f]{6}$/.test(saved?.accent)) clean.accent = saved.accent;
  return clean;
}

/** Black or white, whichever reads better on the color. */
function textOn(color) {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(color.slice(i, i + 2), 16) / 255).map((c) => c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.179 ? "#0f1116" : "#ffffff";
}

function set(property, value) {
  if (value) root.style.setProperty(property, value);
  else root.style.removeProperty(property);
}

const computerIsDark = matchMedia("(prefers-color-scheme: dark)");

/** Mail without a design of its own is shown in the app's colors and font. */
export function matchLook(doc) {
  doc.documentElement.style.colorScheme = root.dataset.dark === undefined ? "light" : "dark";
  doc.body.style.fontFamily = look.font === "standard" ? "" : FONTS[look.font];
}

function apply() {
  root.toggleAttribute("data-dark", look.mode === "dark" || look.mode === "system" && computerIsDark.matches);
  for (const name of ["theme", "density", "buttons", "glow", "preview", "motion"]) root.dataset[name] = look[name];
  const font = look.font === "standard" ? "" : FONTS[look.font];
  set("--body", font);
  set("--display", font);
  set("--accent", look.accent);
  set("--on-accent", look.accent && textOn(look.accent));
  setLetterSize(Number(look.letter));
  for (const frame of document.querySelectorAll(".plain-mail iframe")) if (frame.contentDocument?.body) matchLook(frame.contentDocument);
  return invoke("apply_look", { mode: look.mode, zoom: look.size / 100 }).catch((e) => toast(errorText(e)));
}

let saving = 0;
function change(changes) {
  look = { ...look, ...changes };
  apply();
  // Dragging in the color picker changes it many times a second.
  clearTimeout(saving);
  saving = setTimeout(() => invoke("save_look", { look }).catch((e) => toast(`Your settings could not be saved. ${errorText(e)}`)), 250);
  mark();
}

/** Shows what is chosen, without drawing the page again: that would lose the focus. */
function mark() {
  for (const b of $("settings").querySelectorAll("[data-name]")) b.setAttribute("aria-pressed", String(look[b.dataset.name] === b.dataset.value));
  const own = $("settings").querySelector("input[type=color]");
  own.value = look.accent || "#5b7cff";
  own.parentElement.classList.toggle("chosen", Boolean(look.accent) && !ACCENTS[look.accent]);
}

function choice(name, value, content, extra = {}) {
  return h("button", { type: "button", "data-name": name, "data-value": value, onclick: () => change({ [name]: value }), ...extra }, content);
}

function section(title, name, note, content) {
  return h("section", { role: "group", "aria-label": title }, h("h3", {}, title), note && h("p", { class: "quiet" }, note),
    content ?? h("div", { class: "options" }, ...(ORDER[name] ?? Object.keys(CHOICES[name])).map((value) => choice(name, value, CHOICES[name][value]))));
}

export function openSettings() {
  const box = $("settings");
  if (box.open) return;
  const themes = Object.entries(CHOICES.theme).map(([value, name]) => {
    const picture = h("span", { class: "theme-picture", "data-theme": value, "aria-hidden": "true" }, h("i"), h("i"), h("i"));
    const b = choice("theme", value, picture);
    b.append(name);
    return b;
  });
  const fonts = Object.entries(CHOICES.font).map(([value, name]) => {
    const b = choice("font", value, name);
    b.style.fontFamily = FONTS[value];
    return b;
  });
  const accents = Object.entries(ACCENTS).map(([value, name]) => {
    const b = choice("accent", value, null, { class: "swatch", title: name, "aria-label": name });
    b.style.background = value;
    return b;
  });
  const own = h("input", { type: "color", "aria-label": "Your own color", oninput: (e) => change({ accent: e.target.value.toLowerCase() }) });

  box.replaceChildren(
    h("header", {}, h("h2", { id: "settings-title" }, "Settings"), h("button", { type: "button", class: "primary", onclick: () => box.close() }, "Done")),
    h("div", { class: "sections" },
      accountsSection(),
      sendersSection(),
      updatesSection(),
      section("Light or dark", "mode"),
      section("Theme", "theme", null, h("div", { class: "options themes" }, ...themes)),
      section("Main color", "accent", "For buttons and what is selected.",
        h("div", { class: "options accents" }, choice("accent", "", "From the theme"), ...accents, h("label", { class: "own" }, own, "Your own…"))),
      section("Density", "density", "How much fits on the screen."),
      section("Size of everything", "size"),
      section("Size of mail text", "letter", "For the mails you read and write, on top of the size above. Newsletters keep their own design."),
      section("Font", "font", null, h("div", { class: "options" }, ...fonts)),
      section("Action buttons", "buttons"),
      section("Preview line in lists", "preview"),
      section("Color glow behind the mail", "glow"),
      section("Animations", "motion"),
      h("button", { type: "button", class: "link", onclick: () => change(standard()) }, "Back to the standard look")));
  mark();
  box.showModal();
}

export async function setUpSettings() {
  $("open-settings").addEventListener("click", openSettings);
  // A click beside the page closes it.
  $("settings").addEventListener("click", (e) => { if (e.target === $("settings")) $("settings").close(); });
  computerIsDark.addEventListener("change", apply);
  look = read(await invoke("load_look").catch(() => ({})));
  await apply();
}
