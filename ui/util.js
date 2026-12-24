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
  label: "M2 3h7l5 5-5 5H2zM5 8h.01",
  color: "M8 2C5.5 5.2 4 7.4 4 9.7a4 4 0 0 0 8 0C12 7.4 10.5 5.2 8 2zM6.3 10a1.8 1.8 0 0 0 1.7 1.8",
};

export function icon(name) {
  const make = (tag, props) => {
    const el = document.createElementNS("http://www.w3.org/2000/svg", tag);
    for (const [key, value] of Object.entries(props)) el.setAttribute(key, value);
    return el;
  };
  const svg = make("svg", { viewBox: "0 0 16 16", "aria-hidden": "true" });
  svg.append(make("path", { d: ICONS[name] }));
  return svg;
}

export const errorText = (e) =>
  e?.kind === "network" ? `Could not reach Google. Check your connection. (${e.message})`
  : e?.kind === "api" ? `Gmail refused the request: ${e.message}`
  : e?.kind === "maybe_sent" ? "The connection dropped while sending. Check Sent before trying again, because the message may have gone out."
  : e?.message ?? String(e);

/** Shows a short message with optional buttons. Returns a function that removes it. */
export function toast(text, { actions = {}, seconds = 6 } = {}) {
  const close = () => { clearTimeout(timer); el.remove(); };
  const el = h("div", { class: "toast" }, h("span", {}, text),
    ...Object.entries(actions).map(([label, run]) =>
      h("button", { type: "button", onclick: () => { close(); run(); } }, label)));
  const timer = seconds ? setTimeout(close, seconds * 1000) : 0;
  $("toasts").append(el);
  while ($("toasts").children.length > 4) $("toasts").firstChild.remove();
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
