// The formatting tools of the compose box.
import { $, h, icon, shortcut } from "./util.js";

const FONTS = { "Sans serif": "Arial, Helvetica, sans-serif", Serif: "Georgia, 'Times New Roman', serif", Mono: "Consolas, Menlo, monospace",
  Tahoma: "Tahoma, sans-serif", Trebuchet: "'Trebuchet MS', sans-serif", Verdana: "Verdana, sans-serif" };
const SIZES = { Small: 2, Normal: 3, Large: 5, Huge: 6 };
const COLORS = ["#000000", "#5f6368", "#9aa0a6", "#ffffff", "#c5221f", "#e8710a", "#f9ab00", "#188038", "#007b83", "#1967d2", "#6936c9", "#b80672",
  "#fad2cf", "#fedfc8", "#feefc3", "#ceead6", "#cbf0f8", "#d2e3fc", "#e9d2fd", "#fdcfe8"];
const EMOJI = "😀😄😂🙂😉😍😘🤔😅😎😢😭😡🙄😴🤗👍👎👏🙏💪👋🤝👌❤️💔🎉🎂🎁🎄⭐🔥✨☀️🌧️❄️🌸☕🍕🍷✈️🚗🏠📅📎📷💡✅❌❗❓💯";

let changed = () => {};
let range = null; // where the cursor was, for tools that take the focus
let popover = null;

function remember() {
  const s = getSelection();
  const here = s.rangeCount > 0 && $("editor").contains(s.anchorNode);
  if (here) range = s.getRangeAt(0).cloneRange();
  return here;
}

function restore() {
  const editor = $("editor");
  editor.focus();
  if (range && editor.contains(range.startContainer)) {
    getSelection().removeAllRanges();
    getSelection().addRange(range);
  }
}

function run(command, value) {
  restore();
  document.execCommand("styleWithCSS", false, true);
  document.execCommand(command, false, value);
  syncToolbar();
  changed();
}

/** Marks the block as a quotation the way mail programs show one. */
function quote() {
  restore();
  const node = getSelection().anchorNode;
  const inside = (node?.nodeType === 1 ? node : node?.parentElement)?.closest("#editor blockquote");
  if (inside) {
    const plain = h("div", {}, ...inside.childNodes);
    inside.replaceWith(plain);
    getSelection().selectAllChildren(plain);
    getSelection().collapseToEnd();
  } else {
    document.execCommand("formatBlock", false, "blockquote");
    const at = getSelection().anchorNode;
    const block = (at?.nodeType === 1 ? at : at?.parentElement)?.closest("#editor blockquote");
    if (block) block.style.cssText = "margin:0 0 0 .8ex;border-left:1px solid #ccc;padding-left:1ex";
  }
  changed();
}

export function showFormatting(on) {
  $("format-bar").hidden = !on;
  $("format").setAttribute("aria-pressed", String(on));
}

export function closePopover() {
  if (!popover) return false;
  popover.box.remove();
  popover.from.setAttribute("aria-expanded", "false");
  popover = null;
  return true;
}

function open(from, ...content) {
  const again = popover?.from === from;
  closePopover();
  if (again) return;
  const box = h("div", { class: "popover" }, ...content);
  $("compose").append(box);
  const [b, c] = [from.getBoundingClientRect(), $("compose").getBoundingClientRect()];
  box.style.bottom = `${c.bottom - b.top + 6}px`;
  box.style.left = `${Math.max(8, Math.min(b.left - c.left, c.width - box.offsetWidth - 8))}px`;
  from.setAttribute("aria-expanded", "true");
  popover = { box, from };
}

const pick = (apply) => () => { closePopover(); apply(); };

function colors(from, command, first) {
  open(from, h("div", { class: "colors" }, ...COLORS.map((c) => {
    const el = h("button", { type: "button", title: c, "aria-label": c, onclick: pick(() => run(command, c)) });
    el.style.background = c;
    return el;
  })), first);
}

function link(from) {
  const node = range?.startContainer;
  const old = (node?.nodeType === 1 ? node : node?.parentElement)?.closest("#editor a");
  const url = h("input", { type: "text", placeholder: "Web address", "aria-label": "Web address", spellcheck: "false" });
  url.value = old?.getAttribute("href") ?? "";
  const apply = () => {
    let to = url.value.trim();
    if (!to) return url.focus();
    if (/^[^\s@/:]+@[^\s@/]+$/.test(to)) to = `mailto:${to}`;
    else if (!/^(https?|mailto):/i.test(to)) to = `https://${to}`;
    closePopover();
    if (old) { old.setAttribute("href", to); restore(); return changed(); }
    restore();
    if (getSelection().isCollapsed) {
      const a = h("a", { href: to }, url.value.trim());
      document.execCommand("insertHTML", false, `${a.outerHTML}&nbsp;`);
    } else document.execCommand("createLink", false, to);
    changed();
  };
  url.addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); e.stopPropagation(); apply(); } });
  open(from, h("div", { class: "link-row" }, url, h("button", { type: "button", onclick: apply }, "Apply"),
    old ? h("button", { type: "button", onclick: pick(() => { const r = document.createRange(); r.selectNodeContents(old); range = r; run("unlink"); }) }, "Remove") : null));
  url.focus();
}

function emoji(from) {
  const each = [...new Intl.Segmenter(undefined, { granularity: "grapheme" }).segment(EMOJI)].map((s) => s.segment);
  open(from, h("div", { class: "emoji" }, ...each.map((c) =>
    h("button", { type: "button", onclick: pick(() => { restore(); document.execCommand("insertText", false, c); }) }, c))));
}

export function insertPhoto(photo, done) {
  const at = range;
  const probe = new Image();
  probe.onload = probe.onerror = () => {
    const img = h("img", { src: photo.url, alt: photo.name, width: Math.min(probe.naturalWidth || 560, 560) });
    range = range ?? at;
    restore();
    document.execCommand("insertHTML", false, img.outerHTML);
    done();
  };
  probe.src = photo.url;
}

const PRESSED = ["bold", "italic", "underline", "strikeThrough", "insertOrderedList", "insertUnorderedList", "justifyLeft", "justifyCenter", "justifyRight"];

export function syncToolbar() {
  if ($("compose").hidden) return;
  for (const c of PRESSED) $("format-bar").querySelector(`[data-run=${c}]`)?.setAttribute("aria-pressed", String(document.queryCommandState(c)));
}

export function setUpEditor(given) {
  changed = given.changed;
  const tool = (name, label, onclick, extra = {}) =>
    h("button", { type: "button", class: "tool", title: label, "aria-label": label, onmousedown: (e) => { e.preventDefault(); remember(); }, onclick, ...extra }, icon(name));
  const command = (name, label, c) => tool(name, label, () => { closePopover(); run(c); }, { "data-run": c });
  const choice = (label, list, c, chosen) => {
    const el = h("select", { title: label, "aria-label": label }, ...Object.entries(list).map(([k, v]) => h("option", { value: v }, k)));
    el.value = chosen;
    el.addEventListener("change", () => run(c, el.value));
    return el;
  };
  const gap = () => h("span", { class: "gap" });
  $("format-bar").append(
    choice("Font", FONTS, "fontName", FONTS["Sans serif"]), choice("Size", SIZES, "fontSize", 3), gap(),
    command("bold", shortcut("Bold (Ctrl+B)"), "bold"), command("italic", shortcut("Italic (Ctrl+I)"), "italic"), command("underline", shortcut("Underline (Ctrl+U)"), "underline"),
    command("strike", "Strikethrough", "strikeThrough"),
    tool("textcolor", "Text color", (e) => colors(e.currentTarget, "foreColor")),
    tool("highlight", "Highlight", (e) => colors(e.currentTarget, "hiliteColor", h("button", { type: "button", onclick: pick(() => run("hiliteColor", "transparent")) }, "No highlight"))), gap(),
    command("left", "Align left", "justifyLeft"), command("center", "Center", "justifyCenter"), command("right", "Align right", "justifyRight"), gap(),
    command("numbers", "Numbered list", "insertOrderedList"), command("bullets", "Bulleted list", "insertUnorderedList"),
    command("outdent", "Indent less", "outdent"), command("indent", "Indent more", "indent"), tool("quote", "Quote", quote),
    command("clear", "Remove formatting", "removeFormat"));
  const format = tool("format", "Formatting", () => showFormatting($("format-bar").hidden), { id: "format", "aria-pressed": "true" });
  $("compose-tools").append(format, tool("attach", "Attach files", given.attach, { id: "attach" }), tool("photo", "Insert photos in the text", given.photo),
    tool("link", "Link", (e) => link(e.currentTarget)), tool("emoji", "Emoji", (e) => emoji(e.currentTarget)),
    tool("signature", "Insert signature", () => { restore(); document.execCommand("insertHTML", false, given.signature()); changed(); }, { id: "signature" }));

  document.addEventListener("selectionchange", () => {
    if (remember()) syncToolbar();
  });
  document.addEventListener("mousedown", (e) => {
    if (popover && !popover.box.contains(e.target) && !popover.from.contains(e.target)) closePopover();
  });
}
