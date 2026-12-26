// Text from mail only ever reaches the page through textContent, never innerHTML.

export const $ = (id) => document.getElementById(id);
export const { invoke } = window.__TAURI__.core;
export const { listen } = window.__TAURI__.event;

/** Makes an element: h("button", { class: "x", onclick }, "text", child) */
export function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (value === undefined || value === null || value === false) continue;
    if (key.startsWith("on")) el.addEventListener(key.slice(2), value);
    else if (value === true) el.setAttribute(key, "");
    else el.setAttribute(key, value);
  }
  el.append(...children.filter((c) => c !== null && c !== undefined && c !== false));
  return el;
}

const ICONS = {
  archive: "M2 3h12v3H2zM3 6v7h10V6M6.5 9h3",
  trash: "M2.5 4h11M6 4V2.5h4V4M4 4l.7 9.5h6.6L12 4M6.7 6.5v4.5M9.3 6.5v4.5",
  inbox: "M2 9l2-6h8l2 6v4H2zM2 9h3.5l1 2h3l1-2H14",
  read: "M2 6.5L8 2.5l6 4V13H2zM2 6.5l6 4 6-4",
  unread: "M2 3.5h12v9H2zM2 4l6 5 6-5",
  letter: "M2 3h12L8 7.8zM1.3 4.4L8 9.8l6.7-5.4V13H1.3z", // solid
  home: "M2.5 7.5L8 2.5l5.5 5v6h-4v-4h-3v4h-4z",
  starred: "M8 2l1.8 3.9 4.2.5-3.1 2.9.8 4.2L8 11.4l-3.7 2.1.8-4.2L2 6.4l4.2-.5z",
  sent: "M14 2L7 9M14 2L9.5 14 7 9 2 6.5z",
  drafts: "M10.5 2.5l3 3L6 13H3v-3z",
  all: "M2.5 4h11M2.5 8h11M2.5 12h11",
  spam: "M5.5 2h5L14 5.5v5L10.5 14h-5L2 10.5v-5zM8 5v3.5M8 11h.01",
  search: "M11 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0M10 10l3.5 3.5",
  refresh: "M13 8a5 5 0 1 1-1.6-3.7M13 2v3h-3",
  previous: "M13.5 8h-11M7 3.5 2.5 8 7 12.5",
  next: "M2.5 8h11M9 3.5l4.5 4.5L9 12.5",
  calendar: "M2.5 3.5h11v10h-11zM2.5 6.5h11M5.5 2v2.5M10.5 2v2.5M5.5 9.5h.01M8 9.5h.01M10.5 9.5h.01",
  person: "M8 8a2.8 2.8 0 1 0 0-5.6A2.8 2.8 0 0 0 8 8zM2.5 13.5c.6-2.5 2.8-3.7 5.5-3.7s4.9 1.2 5.5 3.7",
  bill: "M3.5 2v12l1.5-1 1.5 1 1.5-1 1.5 1 1.5-1 1.5 1V2zM6 5.5h4M6 8.5h4",
  news: "M2 3h9v10H3.5A1.5 1.5 0 0 1 2 11.5zM11 6h3v5.5a1.5 1.5 0 0 1-3 0M4.5 6h4M4.5 8.5h4",
  bell: "M4 11V7a4 4 0 0 1 8 0v4l1 1H3zM6.5 14h3",
  check: "M3 8.5l3.5 3.5L13 4.5",
  close: "M4 4l8 8M12 4l-8 8",
  folder: "M2 4h4.5l1.5 2h6v7H2zM5.5 9.5h5M8.7 7.7l1.8 1.8-1.8 1.8",
  move: "M2 5h9M8.5 2.5L11 5 8.5 7.5M14 11H5M7.5 8.5L5 11l2.5 2.5",
  expand: "M9 2.5h4.5V7M13.5 2.5L8.5 7.5M7 13.5H2.5V9M2.5 13.5l5-5",
  bold: "M4.5 3h4a2.4 2.4 0 0 1 0 5h-4zM4.5 8h4.7a2.5 2.5 0 0 1 0 5H4.5z",
  italic: "M7 3h5M4 13h5M9.5 3l-3 10",
  underline: "M4.5 2.5v5a3.5 3.5 0 0 0 7 0v-5M4 13.5h8",
  strike: "M2.5 8h11M11 4.7C10.5 3.5 9.4 3 8 3 6 3 4.8 4 4.8 5.4c0 1 .6 1.7 1.7 2.1M5 11c.4 1.3 1.5 2 3 2 2 0 3.3-1 3.3-2.5",
  textcolor: "M4 10.5L8 2.5l4 8M5.4 7.8h5.2M3 13.5h10",
  highlight: "M9.5 2.5l4 4-6 6h-3l-1-1v-3zM2.5 14h11",
  left: "M2.5 3.5h11M2.5 6.5h7M2.5 9.5h11M2.5 12.5h7",
  center: "M2.5 3.5h11M4.5 6.5h7M2.5 9.5h11M4.5 12.5h7",
  right: "M2.5 3.5h11M6.5 6.5h7M2.5 9.5h11M6.5 12.5h7",
  numbers: "M6.5 4h7M6.5 8h7M6.5 12h7M2.5 3l1-.5v3M2.3 10.7c.3-.8 1.9-.7 1.7.3-.1.7-1.7 1.3-1.7 2.2H4",
  bullets: "M6.5 4h7M6.5 8h7M6.5 12h7M3 4h.01M3 8h.01M3 12h.01",
  indent: "M2.5 3.5h11M8 6.5h5.5M8 9.5h5.5M2.5 12.5h11M2.5 6l2.5 2-2.5 2",
  outdent: "M2.5 3.5h11M8 6.5h5.5M8 9.5h5.5M2.5 12.5h11M5 6L2.5 8 5 10",
  quote: "M6.5 5C4.5 5 3 6.5 3 8.5V11h3.5V8H4.7M13 5c-2 0-3.5 1.5-3.5 3.5V11H13V8h-1.8",
  clear: "M4 3h9M8.5 3L7 9M3 13.5h6M10.5 9.5l3.5 3.5M14 9.5L10.5 13",
  format: "M1.5 12L5 3.5 8.5 12M2.7 9h4.6M14 7.5V12M14 9.7a2.2 2.2 0 1 1-4.4 0 2.2 2.2 0 0 1 4.4 0",
  attach: "M12.5 7L7.7 11.8a2.7 2.7 0 0 1-3.8-3.8l5.3-5.3a1.8 1.8 0 0 1 2.5 2.5L6.5 10.4a.8.8 0 0 1-1.2-1.2L9.8 4.7",
  photo: "M2 3h12v10H2zM2 11l3.5-3.5L8 10l2.5-2.5L14 11M5.5 5.7h.01",
  link: "M6.5 9.5l3-3M7 4.5l1.3-1.3a2.9 2.9 0 0 1 4.3 4.3L11.3 8.8M9 11.5l-1.3 1.3a2.9 2.9 0 0 1-4.3-4.3l1.3-1.3",
  emoji: "M14 8A6 6 0 1 1 2 8a6 6 0 0 1 12 0M5.5 9.5a2.8 2.8 0 0 0 5 0M6 6.3h.01M10 6.3h.01",
  signature: "M2 13.5h12M3 10.5c2-1 5-5.5 4-7.5-.8-1.3-2.7 1-2.3 4.5.3 3 1.8 3.5 3 1.5.4-.7.8-1.5 1.3-1.5.8 0 .3 2 1.2 2 .7 0 1-.8 2.8-1",
  settings: "M2 5h6.6M12 5h2M2 11h2M7.4 11H14M12 5a1.7 1.7 0 1 1-3.4 0 1.7 1.7 0 0 1 3.4 0M7.4 11A1.7 1.7 0 1 1 4 11a1.7 1.7 0 0 1 3.4 0",
  label: "M2 3h7l5 5-5 5H2zM5 8h.01",
  color: "M8 2C5.5 5.2 4 7.4 4 9.7a4 4 0 0 0 8 0C12 7.4 10.5 5.2 8 2zM6.3 10a1.8 1.8 0 0 0 1.7 1.8",
};

/** The closed envelope before the name on unread mail. */
export const unreadMark = (t) => t.unread ? h("span", { class: "new-mark", role: "img", "aria-label": "Unread", title: "Unread" }, icon("letter")) : null;

export function icon(name) {
  const make = (tag, props) => {
    const el = document.createElementNS("http://www.w3.org/2000/svg", tag);
    for (const [key, value] of Object.entries(props)) el.setAttribute(key, value);
    return el;
  };
  const svg = make("svg", { viewBox: "0 0 16 16", "aria-hidden": "true", "data-icon": name });
  svg.append(make("path", { d: ICONS[name] }));
  return svg;
}

// Bright enough for dark text, in both themes.
const PEOPLE = ["#ff7a5c", "#ffa03a", "#ffd43b", "#c6e84a", "#5fe08a", "#35d9c0", "#4fcdf5", "#7fa2ff", "#b99aff", "#e58bff", "#ff86c8", "#ff8a9b"];

/** The same color for the same address, every time. */
export function colorOf(key) {
  let n = 7;
  for (const c of key.trim().toLowerCase()) n = (Math.imul(n, 33) ^ c.codePointAt(0)) >>> 0;
  n = Math.imul(n ^ (n >>> 16), 0x45d9f3b);
  return PEOPLE[((n ^ (n >>> 16)) >>> 0) % PEOPLE.length];
}

export function avatar(name, key = name) {
  const letters = name.replace(/[^\p{L}\p{N}\s]/gu, " ").trim().split(/\s+/).filter(Boolean);
  const text = [letters[0], letters.length > 1 ? letters.at(-1) : ""].map((w) => [...(w ?? "")][0] ?? "").join("").toUpperCase();
  const el = h("span", { class: "avatar", "aria-hidden": "true" }, text || "?");
  el.style.setProperty("--c", colorOf(key));
  return el;
}

export const errorText = (e) =>
  e?.kind === "network" ? `Could not reach the mail service. Check your connection. (${e.message})`
  : e?.kind === "api" ? `The mail service refused the request: ${e.message}`
  : e?.kind === "maybe_sent" ? "The connection dropped while sending. Check Sent before trying again, because the message may have gone out."
  : e?.message ?? String(e);

/** Shows a short message with optional buttons. Returns a function that removes it. */
export function toast(text, { actions = {}, seconds = 6 } = {}) {
  const close = () => { clearTimeout(timer); el.remove(); };
  // One failure can stop several requests; saying it once is enough.
  for (const old of [...$("toasts").children]) if (old.textContent === text) old.remove();
  const el = h("div", { class: "toast" }, h("span", {}, text),
    ...Object.entries(actions).map(([label, run]) =>
      h("button", { type: "button", onclick: () => { close(); run(); } }, label)));
  const timer = seconds ? setTimeout(close, seconds * 1000) : 0;
  $("toasts").append(el);
  // Those with an Undo stay longest.
  while ($("toasts").children.length > 4) ([...$("toasts").children].find((t) => !t.querySelector("button")) ?? $("toasts").firstChild).remove();
  return close;
}

const sameDay = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });
const sameYear = new Intl.DateTimeFormat(undefined, { day: "numeric", month: "short" });
const older = new Intl.DateTimeFormat(undefined, { dateStyle: "short" });
const complete = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export function shortDate(ms) {
  const d = new Date(ms), now = new Date();
  if (d.toDateString() === now.toDateString()) return sameDay.format(d);
  return (d.getFullYear() === now.getFullYear() ? sameYear : older).format(d);
}
export const fullDate = (ms) => complete.format(new Date(ms));

export function fileSize(n) {
  if (n < 1024) return `${n} B`;
  return n < 1024 * 1024 ? `${Math.round(n / 1024)} KB` : `${(n / 1024 / 1024).toFixed(1)} MB`;
}

/**
 * Shows cleaned mail. The frame has no allow-scripts, so nothing in it can run;
 * allow-same-origin lets this page measure its height, and allow-popups lets a
 * clicked link reach the app, which opens it in the system browser.
 */
export function mailFrame(html, { onKey, onReady } = {}) {
  const frame = h("iframe", { sandbox: "allow-same-origin allow-popups", referrerpolicy: "no-referrer", title: "Message" });
  let fits = 0;
  let width = 0;
  const fit = () => {
    const body = frame.contentDocument?.body;
    if (frame.clientWidth !== width) {
      width = frame.clientWidth;
      fits = 0;
    }
    // The limit stops mail sized to its own window from growing for ever.
    if (!body || fits++ > 60) return;
    const root = frame.contentDocument.documentElement;
    const height = Math.max(body.scrollHeight, body.getBoundingClientRect().height);
    const bar = root.scrollWidth > root.clientWidth ? 18 : 0;
    frame.style.height = `${Math.min(Math.ceil(height) + bar, 60000)}px`;
  };
  frame.addEventListener("load", () => {
    const doc = frame.contentDocument;
    if (!doc?.body) return;
    onReady?.(doc, () => { fits = 0; fit(); });
    fit();
    new ResizeObserver(fit).observe(doc.body);
    for (const img of doc.images) img.addEventListener("load", fit);
    // In case events from inside the frame do not arrive, as in older WebKit.
    for (const wait of [300, 1500, 5000]) setTimeout(fit, wait);
    if (onKey) doc.addEventListener("keydown", onKey);
  });
  frame.srcdoc = html;
  return frame;
}

const MAC = navigator.platform.startsWith("Mac");
/** Names the shortcut key as this computer does. */
export const shortcut = (text) => MAC ? text.replace(/Ctrl(?=[+ ])/g, "⌘") : text;
