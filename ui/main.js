import { $, h, invoke as call, toast, errorText, shortDate, fullDate, fileSize, mailFrame, icon, unreadMark, avatar, colorOf, shortcut } from "./util.js";
import { compose, editDraft, flushDrafts, leaveDock, setUpCompose, setComposeAccounts } from "./compose.js";
import { viewPhotos } from "./viewer.js";
import { drawHome, partOf, PLACES, unfold } from "./home.js";
import { openPalette } from "./palette.js";
import { calendar, dayName, drawCalendar, loadDays, onSomeDay, sameDay, searchFor, showToday, turnWeek } from "./calendar.js";
import { markPlaces, setUpDragging } from "./drag.js";
import { dropWork, labelNow, moveNow, setUpWork, startWork, workChanged, workKey, working, pileIds, workTurn, workGone, workRedraw } from "./work.js";
import { sizeLetter } from "./letter.js";
import { setUpLayout } from "./layout.js";
import { addAccount, setUpAccounts } from "./accounts.js";
import { openSettings, matchLook, setUpSettings } from "./settings.js";

const VIEWS = { home: "Home", calendar: "Week", inbox: "Inbox", starred: "Starred", sent: "Sent", drafts: "Drafts", all: "All mail", spam: "Spam", trash: "Bin" };
const REFRESH_SECONDS = 30;

// Every open mailbox, and what is known of it. Conversations and messages carry the
// number of theirs as `mailbox`; `account`, `labels` and `counts` are the current one's.
let accounts = [];
let labelsOf = [];
let usedOf = []; // the labels put on last in each mailbox, newest first
let countsOf = [];
let mailbox = 0;
let account = null;
let view = "home"; // or "label:<ID>"
let homeMore = false;
let labels = null; // null until Gmail has answered
let labelRun = 0;
let search = "";
let dayShown = null; // the name of the day `search` stands for, if it does
let threads = [];
let next = null;
let pages = 0;
let cursor = -1;
const checked = new Set();
let open = null; // { thread, summary }
let listRun = 0; // newer loads make older answers void
let threadRun = 0;
let opening = null; // the conversation being loaded
let lastUndo = null;
let counts = { unread: 0, total: 0 }; // the whole inbox, from Gmail
/** New mail stays under "new" on the home screen until that is left, also once read. */
const fresh = new Map(); // conversation → its newest message

// ---------- Mailboxes ----------

const ask = (box, command, args = {}) => call(command, { mailbox: box, ...args });
const invoke = (command, args) => ask(mailbox, command, args);
const mark = (box, list) => { for (const t of list) t.mailbox = box; return list; };
const several = (list) => new Set(list.map((t) => t.mailbox)).size > 1;
/** What to call a mailbox: Gmail or Outlook, or by its address if there are more of the same. */
function boxName(a) {
  const alike = (part) => accounts.filter((b) => part(b) === part(a)).length > 1;
  const user = (b) => b.email.split("@")[0];
  return !alike((b) => b.service) ? a.service : alike(user) ? a.email : user(a);
}
const serviceOf = (t) => accounts[t.mailbox]?.service;
const boxNameOf = (t) => accounts[t.mailbox] && boxName(accounts[t.mailbox]);

/** The mailboxes whose mail is on screen. Only the calendar has more than one. */
const shown = () => view === "calendar" && calendar.box === null ? accounts.map((_, i) => i) : [mailbox];

/** Makes a mailbox the current one: its places in the sidebar, its labels, its address for writing. */
function select(box = mailbox) {
  if (box === mailbox || !accounts[box]) return;
  mailbox = box;
  account = accounts[box];
  labels = labelsOf[box];
  counts = countsOf[box];
  setComposeAccounts(accounts, box);
  drawViews();
}

/** Shows the same place in another mailbox. */
function openMailbox(box) {
  closeThread();
  const to = labelId() ? "home" : view;
  select(box);
  if (to === "calendar") calendar.box = box;
  return go(to);
}

function keepLabels(list, box = mailbox) {
  labelsOf[box] = list;
  if (box === mailbox) labels = list;
}

const NOTHING = { unread: 0, total: 0 };
function keepCounts(list) {
  countsOf = accounts.map((_, i) => list[i] ?? countsOf[i] ?? NOTHING);
  counts = countsOf[mailbox];
}
const allUnread = () => countsOf.reduce((n, c) => n + c.unread, 0);

/** Outlook keeps a mail in one folder and marks it with categories. Gmail's labels are both. */
const outlook = () => account?.service === "Outlook";
const folders = () => labels?.filter((l) => l.kind !== "category");
const stickers = () => labels?.filter((l) => l.kind !== "folder");
const words = () => outlook() ? { place: "folder", sticker: "category", stickers: "categories", change: "Categories" } : { place: "label", sticker: "label", stickers: "labels", change: "Labels" };

function drawMailboxes() {
  $("boxes").hidden = accounts.length < 2;
  $("boxes").replaceChildren(...accounts.map((a, i) => h("button", { type: "button", title: a.email, "aria-pressed": String(i === mailbox), onclick: () => openMailbox(i) },
    h("span", { class: "name" }, boxName(a)), countsOf[i]?.unread ? h("span", { class: "count" }, String(countsOf[i].unread)) : null)));
}

// ---------- Signing in ----------

function showWelcome(status, error, ended = false) {
  account = null;
  accounts = [];
  dropWork();
  announced = [];
  drawArrived();
  open = null;
  threads = [];
  labels = null;
  checked.clear();
  $("label-menu").close();
  $("color-menu").close();
  $("sort-menu").close();
  $("settings").close();
  setComposeAccounts(null);
  document.title = "Dealt";
  $("app").hidden = true;
  $("welcome").hidden = false;
  $("client-ready").hidden = !status.has_client;
  $("choose-client").textContent = status.has_client ? "Choose another…" : "Choose file…";
  $("sign-in").disabled = !status.has_client;
  $("cancel-sign-in").hidden = true;
  // Not offered when the service itself ended the sign-in.
  $("saved-sign-in").hidden = !status.has_sign_in || ended;
  $("welcome-error").textContent = error ?? "";
  $("welcome-error").hidden = !error;
}

function showMailboxes(list) {
  accounts = list;
  mailbox = Math.max(0, list.findIndex((a) => !a.ended));
  labelsOf = list.map(() => null);
  countsOf = list.map(() => NOTHING);
  counts = NOTHING;
  calendar.box = null;
  const a = account = list[mailbox];
  setComposeAccounts(list, mailbox);
  $("welcome").hidden = true;
  $("app").hidden = false;
  $("sample-badge").hidden = !a.sample;
  $("sign-out").hidden = !a.sample;
  closeThread();
  labels = null;
  known = list.map(() => null);
  go("home");
  loadLabels();
  watch();
}

async function enter(command) {
  let status;
  try {
    status = await invoke(command);
  } catch (e) {
    const fallback = await invoke("status").catch(() => ({ has_client: false, accounts: [] }));
    return showWelcome(fallback, errorText(e), e?.kind === "signed_out");
  }
  if (!status.accounts.length) return showWelcome(status);
  showMailboxes(status.accounts);
  if (status.closed.length) toast(`${status.closed.map((c) => c.email).join(" and ")} could not be opened.`, { seconds: 20, actions: { Settings: openSettings } });
}

/** After signing in: the same mailboxes with new ones at the end, or others altogether. */
function added(status) {
  const list = status.accounts;
  const same = !account?.sample && accounts.every((a, i) => list[i]?.email === a.email);
  if (!same) setComposeAccounts(null); // What was being written belonged to a sample.
  if (!same || list.length !== accounts.length) return showMailboxes(list);
  accounts = list;
  account = list[mailbox];
  setComposeAccounts(list, mailbox);
  refresh();
}

/** Whether everything being written is safe in Drafts. */
async function mayLeave() {
  if (await flushDrafts()) return true;
  throw { message: "A message you are writing could not be saved to Drafts, or is still being sent. Save or discard it first." };
}

async function signedOut(warning) {
  const status = await invoke("status");
  setComposeAccounts(null);
  if (status.accounts.some((a) => !a.ended)) showMailboxes(status.accounts);
  else showWelcome(status, warning);
}

/** Reports a problem, and returns to the sign-in page when the service ended the session. */
async function failed(e) {
  if (e?.kind === "signed_out") {
    const status = await invoke("status").catch(() => ({ has_client: true, accounts: [] }));
    const ended = status.accounts.filter((a) => a.ended);
    if (ended.length === status.accounts.length) return showWelcome(status, e.message, true);
    // The other mailboxes stay as they are.
    accounts.forEach((a, i) => { a.ended = status.accounts[i]?.ended; });
    toast(`The sign-in to ${ended.map((a) => a.email).join(" and ")} has ended.`, { seconds: 20, actions: { Settings: openSettings } });
  } else toast(errorText(e));
}

// ---------- The list ----------

const row = (id) => threads.find((t) => t.id === id);
const inTrash = () => search ? /in:(trash|anywhere)/i.test(search) : view === "trash";

const labelId = () => view.startsWith("label:") ? view.slice(6) : null;
const labelOf = (id) => labels?.find((l) => l.id === id);
const title = () => dayShown ?? (search ? "Search" : viewName());
const viewName = () => VIEWS[view] ?? labelOf(labelId())?.name ?? "Label";
/** The current view as the core knows it. */
const listView = () => labelId() ? { label: labelId() } : view === "home" ? "inbox" : view === "calendar" ? "all" : view;
const atHome = () => view === "home" && !search;
const atCalendar = () => view === "calendar" && !search;
/** Archived mail does not belong here any more. */
const onlyInbox = () => !search && (view === "inbox" || view === "home" || view === "calendar" && calendar.scope === "inbox");

const byDate = (a, b) => b.date_ms - a.date_ms;

/** `page` is what an earlier answer gave as `next`: the page to get of each mailbox. */
async function fetchPage(page = null) {
  if (atHome()) {
    const box = mailbox;
    const [home, now] = await Promise.all([invoke("home"), invoke("inbox_counts").catch(() => null)]);
    const all = [];
    all[box] = now;
    keepCounts(all);
    return { threads: mark(box, home.threads), next: null, more: home.more };
  }
  const boxes = shown();
  const pages = await Promise.all(boxes.map((box, i) => page && !page[i] ? { threads: [], next: null }
    : ask(box, "list", { view: listView(), search, page: page?.[i] ?? null })));
  const threads = pages.flatMap((p, i) => mark(boxes[i], p.threads));
  if (boxes.length > 1) threads.sort(byDate);
  return { threads, next: pages.some((p) => p.next) ? pages.map((p) => p.next) : null };
}

/** The newest mail for a search in all the mailboxes shown. */
async function peek(text, show) {
  const boxes = shown();
  const found = await Promise.all(boxes.map((box) => ask(box, "peek", { search: text, show })));
  return {
    threads: found.flatMap((f, i) => mark(boxes[i], f.threads)).sort(byDate).slice(0, show),
    total: found.reduce((n, f) => n + f.total, 0), more: found.some((f) => f.more),
  };
}

/** Orders labels by name, parents first, and works out how to show nesting. */
function arrange(list) {
  const parts = (l) => l.name.split("/");
  const names = new Set(list.map((l) => l.name));
  const compare = (a, b) => {
    const [x, y] = [parts(a), parts(b)];
    for (let i = 0; i < Math.min(x.length, y.length); i++) {
      const order = x[i].localeCompare(y[i], undefined, { numeric: true });
      if (order) return order;
    }
    return x.length - y.length;
  };
  const rank = { folder: 0, label: 0, category: 1 };
  return [...list].sort((a, b) => rank[a.kind] - rank[b.kind] || compare(a, b)).map((l) => {
    const path = parts(l);
    const parents = path.map((_, i) => path.slice(0, i).join("/")).filter((p) => p && names.has(p));
    return { ...l, depth: parents.length, short: parents.length ? l.name.slice(parents.at(-1).length + 1) : l.name };
  });
}

async function loadLabels() {
  const run = ++labelRun;
  const from = accounts;
  // The next refresh tries again what fails; the list itself reports trouble.
  const all = await Promise.all(accounts.map((_, i) => ask(i, "labels").catch(() => null)));
  const used = await Promise.all(accounts.map((_, i) => ask(i, "used_labels").catch(() => null)));
  if (from !== accounts || run !== labelRun) return;
  usedOf = used.map((list, i) => list ?? usedOf[i]);
  all.forEach((list, i) => list && keepLabels(arrange(list), i));
  if (!labels) return;
  if (labelId() && !labelOf(labelId())) {
    toast("That label no longer exists");
    closeThread();
    return go("inbox");
  }
  drawAllLabels();
}

function drawAllLabels() {
  drawViews();
  drawList($("list-note").textContent);
  drawThreadLabels();
  workChanged();
}

function dot(l) {
  if (l.kind === "folder") return icon("folder");
  const el = h("span", { class: "dot" });
  if (l.background_color) el.style.background = l.background_color;
  return el;
}

function tags(t) {
  return (labelsOf[t.mailbox ?? mailbox] ?? []).filter((l) => l.in_list && l.id !== labelId() && t.labels.includes(l.id)).map((l) => {
    const el = h("span", { class: "tag", title: l.name }, l.name);
    if (l.background_color && l.text_color) {
      el.style.background = l.background_color;
      el.style.color = l.text_color;
    }
    return el;
  });
}

function rowTags(t) {
  const all = tags(t);
  if (shown().length > 1) all.unshift(h("span", { class: "tag service" }, boxNameOf(t)));
  return all.length ? h("span", { class: "tags" }, ...all) : null;
}

function drawThreadLabels() {
  if (open) $("thread-labels")?.replaceChildren(...tags(row(open.thread.id) ?? open.summary));
}

function drawLabels() {
  const shown = (labels ?? []).filter((l) => l.in_sidebar);
  $("labels").hidden = !shown.length;
  $("labels").replaceChildren(...shown.map((l) => {
    const to = `label:${l.id}`;
    const el = h("button", { type: "button", title: l.name, "aria-current": !search && to === view ? "page" : null,
      onclick: () => go(to) }, dot(l), h("span", {}, l.short));
    el.style.paddingLeft = `${10 + 14 * l.depth}px`;
    const name = `Color of ${l.name}`;
    return h("li", { "data-to": to, oncontextmenu: (e) => { e.preventDefault(); if (l.kind !== "folder") chooseColor(l); } }, el,
      l.kind === "folder" ? null : h("button", { type: "button", class: "recolor", title: "Change color", "aria-label": name, onclick: () => chooseColor(l) }, icon("color")));
  }));
  markPlaces();
}

// A choice from the list Gmail allows: light, medium and dark of each.
const COLORS = {
  red: ["#f2b2a8", "#fb4c2f", "#8a1c0a"], orange: ["#ffc8af", "#ff7537", "#7a2e0b"], amber: ["#ffdeb5", "#ffad47", "#7a4706"],
  yellow: ["#fbe983", "#fad165", "#594c05"], green: ["#b3efd3", "#16a766", "#0b4f30"], teal: ["#98d7e4", "#2da2bb", "#0d3b44"],
  blue: ["#b6cff5", "#4986e7", "#0d3472"], purple: ["#e3d7ff", "#a479e2", "#3d188e"], pink: ["#fbd3e0", "#f691b3", "#711a36"],
  gray: ["#e7e7e7", "#999999", "#464646"],
};

/** Black or white, whichever is easier to read on the color. */
function textOn(background) {
  const [r, g, b] = [1, 3, 5].map((i) => {
    const c = parseInt(background.slice(i, i + 2), 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.179 ? "#000000" : "#ffffff";
}

function chooseColor(l) {
  const menu = $("color-menu");
  const pick = (color) => { menu.close(); setColor(l, color); };
  const swatch = (background, name) => {
    const text = textOn(background);
    const el = h("button", { type: "button", class: "swatch", title: name, "aria-label": name,
      "aria-pressed": String(background === l.background_color), onclick: () => pick({ text, background }) }, "a");
    el.style.background = background;
    el.style.color = text;
    return el;
  };
  const tones = [(n) => `Light ${n}`, (n) => n[0].toUpperCase() + n.slice(1), (n) => `Dark ${n}`];
  menu.replaceChildren(h("h2", { id: "color-title" }, `Color of ${l.name}`),
    h("div", { class: "swatches" }, ...tones.flatMap((tone, i) => Object.entries(COLORS).map(([n, c]) => swatch(c[i], tone(n))))),
    h("p", { class: "quiet" }, `This changes the ${words().sticker} in ${account.service} too.`),
    h("footer", {}, l.background_color ? button("No color", () => pick(null)) : null, button("Cancel", () => menu.close())));
  menu.showModal();
}

async function setColor(l, color, undoing = false) {
  const from = account;
  let now;
  try {
    now = await invoke("set_label_color", { id: l.id, color });
  } catch (e) { return failed(e); }
  if (from !== account) return;
  labelRun++; // A list asked for earlier may still have the old color.
  keepLabels(labels?.map((x) => x.id === l.id ? { ...x, text_color: now.text_color, background_color: now.background_color } : x));
  drawAllLabels();
  if (!color && now.background_color) return toast(`${account.service} kept the old color. You can remove it on the ${account.service} website.`);
  if (undoing) return;
  const before = l.background_color && l.text_color ? { text: l.text_color, background: l.background_color } : null;
  const undo = () => { lastUndo = null; setColor(l, before, true); };
  lastUndo?.close();
  lastUndo = { close: toast("Color changed", { seconds: 8, actions: { Undo: undo } }), run: undo };
}

function drawViews() {
  const count = counts.unread;
  const all = allUnread();
  drawMailboxes();
  $("email").textContent = account.email;
  $("views").replaceChildren(...Object.entries(VIEWS).map(([id, name]) =>
    h("li", { "data-to": id }, h("button", { type: "button", "aria-current": !search && id === view ? "page" : null, onclick: () => go(id) },
      h("span", {}, name), id === "inbox" && count ? h("span", { class: "count" }, String(count)) : null, icon(id)))));
  document.title = `${all ? `(${all}) ` : ""}${title()} · Dealt`;
  drawLabels();
}

function who(t) {
  const sent = view === "sent" && !search;
  if (sent) return `To: ${t.recipients.join(", ")}`;
  const names = t.senders.map((s) => isMe(s) ? "me" : t.senders.length > 1 ? s.name.split(/[\s@]/)[0] : s.name);
  return names.join(", ") + (t.message_count > 1 ? ` (${t.message_count})` : "");
}

const marks = (t) => [open?.thread.id === t.id && "open", threads[cursor]?.id === t.id && "cursor", checked.has(t.id) && "checked"].filter(Boolean);

/**
 * They turn up where a click may just be on its way to open the mail. So they work
 * only once the pointer has rested on them; until then the click is for the mail.
 */
const REST_MS = 350;
function quickActions(t) {
  let timer = 0;
  const box = h("span", { class: "quick", onpointerenter: () => { timer = setTimeout(() => box.classList.add("ready"), REST_MS); },
    onpointerleave: () => { clearTimeout(timer); box.classList.remove("ready"); } },
  ...actionsFor([t]).map((a) => h("button", { type: "button", "aria-label": a.name, onclick: (e) => {
    const byKeyboard = e.detail === 0;
    if (!byKeyboard && !box.classList.contains("ready")) return;
    e.stopPropagation();
    a.run([t.id]);
  } }, icon(a.icon))));
  return box;
}

/** Whose color a conversation has: the last person in it who is not the user. */
function personOf(t) {
  const other = t.senders.find((s) => s.email.toLowerCase() === t.last_sender?.toLowerCase()) ?? t.senders.findLast((s) => !isMe(s));
  const name = other?.name ?? t.recipients[0] ?? account.email;
  return { name, key: t.person ?? other?.email ?? name };
}

function drawRow(t) {
  const classes = ["row", t.unread && "unread", ...marks(t)].filter(Boolean).join(" ");
  const box = h("input", { type: "checkbox", "aria-label": `Select ${t.subject}`, onclick: (e) => { e.stopPropagation(); pick(t.id, e.shiftKey); } });
  box.checked = checked.has(t.id);
  return h("li", { class: classes, "data-id": t.id,
    onmousedown: (e) => { if (e.shiftKey) e.preventDefault(); }, // Would mark the text in between.
    onclick: (e) => e.shiftKey || e.ctrlKey || e.metaKey ? pick(t.id, e.shiftKey) : openThread(t) },
    avatar(personOf(t).name, personOf(t).key), box,
    h("button", { type: "button", class: t.starred ? "star on" : "star", "aria-label": t.starred ? "Remove star" : "Star",
      onclick: (e) => { e.stopPropagation(); act(t.starred ? "unstar" : "star", [t.id]); } }, t.starred ? "★" : "☆"),
    h("span", { class: "who" }, unreadMark(t), t.only_draft ? null : who(t), t.labels.includes("DRAFT") ? h("span", { class: "draft" }, t.only_draft ? "Draft" : " · Draft") : null),
    h("span", { class: "date" }, shortDate(t.date_ms)),
    h("span", { class: "subject" }, t.subject || "(no subject)"),
    h("span", { class: "snippet" }, t.snippet),
    rowTags(t),
    quickActions(t));
}

const isFresh = (t) => t.in_inbox && fresh.get(t.id) === t.last_message_id;

function drawList(note) {
  // Until the first answer there is nothing to say about home.
  $("threads").classList.toggle("home", atHome());
  $("threads").classList.toggle("calendar", atCalendar());
  $("threads").classList.remove("enter");
  $("app").classList.toggle("at-home", atHome() || atCalendar());
  for (const t of threads) if (atHome() && t.unread && t.in_inbox) fresh.set(t.id, t.last_message_id);
  const pile = atHome() || atCalendar() || view === "drafts" && !search ? [] : threads.filter((t) => !t.only_draft);
  $("list-head").replaceChildren(...(pile.length ? [h("h2", {}, title()), button("Work through", workHere, "w")] : []));
  if (dayShown) $("list-head").prepend(h("button", { type: "button", class: "back", title: "Back to the week (Esc)", "aria-label": "Back to the week", onclick: leaveDay }, icon("previous")));
  $("threads").replaceChildren(...(atCalendar() ? drawCalendar({ row, marks, person: personOf, open: openThread, day: showDay, peek, got: takeDays, has: (id) => !!row(id), redraw: () => drawList(), failed, reload: () => { if (calendar.box !== null) select(calendar.box); return go("calendar"); },
    services: accounts.length > 1 ? accounts.map(boxName) : [], service: (t) => shown().length > 1 ? boxNameOf(t) : null })
    : !atHome() ? threads.map(drawRow) : note && !threads.length ? [] : drawHome(threads, homeMore, {
    marks, open: openThread, tags: rowTags, quick: quickActions, row: drawRow, redraw: () => drawList(),
    reply: answer, archive: (ids) => act("archive", ids), inbox: () => go("inbox"), work: workFrom, workInbox, workNew, counts,
    fresh: isFresh, isOpen: (t) => t.id === (open?.thread.id ?? opening),
  })));
  for (const el of $("threads").querySelectorAll("[data-id]")) el.draggable = true;
  $("more").hidden = !next;
  $("list-note").textContent = atCalendar() ? calendar.note : note ?? (threads.length || next || atHome() ? "" : search ? "Nothing found" : "Nothing here");
  const n = checked.size;
  $("bulk").hidden = !n;
  if (n) $("bulk").replaceChildren(h("span", {}, `${n} selected`), ...selectMore(), ...actionsFor(targets().map(row).filter(Boolean)).map((a) =>
    h("button", { type: "button", class: "colored", title: a.key ? `${a.name} (${a.key})` : null, onclick: () => a.run(targets()) }, icon(a.icon), h("span", {}, a.name))), button("Clear", () => { checked.clear(); drawList(); }));
}

/** Ways to select many at once. Not at home, where groups can be closed. */
function selectMore() {
  if (atHome() || atCalendar()) return [];
  const more = (label, list) => h("button", { type: "button", class: "many", title: label, onclick: () => { for (const t of list) checked.add(t.id); drawList(); } }, label);
  const who = (t) => { const { name, key } = personOf(t); return `${key} ${name}`; };
  const people = new Set([...checked].map(row).filter(Boolean).map(who));
  const theirs = people.size === 1 ? threads.filter((t) => people.has(who(t))) : [];
  return [
    theirs.length > checked.size && theirs.length < threads.length ? more(`All ${theirs.length} from ${personOf(theirs[0]).name}`, theirs) : null,
    threads.length > checked.size ? more(`Select all ${threads.length}`, threads) : next ? h("span", { class: "quiet" }, "All that are loaded") : null,
  ].filter(Boolean);
}

const button = (label, run, key) => h("button", { type: "button", title: key ? `${label} (${key})` : null, onclick: run }, label);

/** What can be done with these conversations here. `run` takes their IDs. */
function actionsFor(chosen) {
  const place = search ? "" : view;
  const make = (name, icon, action, key) => ({ name, icon, key, run: (ids) => act(action, ids) });
  // Labels and folders belong to one mailbox.
  const label = !several(chosen) && { name: chosen.some((t) => serviceOf(t) === "Outlook") ? "Categories…" : "Label…", icon: "label", key: "l", run: chooseLabels };
  const home = place === "home" && chosen.length > 0;
  const open = home && chosen.every((t) => t.place === "reply" || t.place === "waiting");
  if (chosen.length && chosen.every((t) => t.only_draft) && place !== "trash") return [make("Bin", "trash", "trash", "#"), label].filter(Boolean);
  return [
    open && { name: chosen.every((t) => t.place === "waiting") ? "Stop waiting" : "No reply needed", icon: "check", key: "d", run: settle },
    home && chosen.some((t) => !t.in_inbox) ? null
    : place === "trash" ? make("Move to inbox", "inbox", "untrash")
    : place === "spam" ? make("Not spam", "inbox", "move_to_inbox")
    : chosen.some((t) => t.in_inbox) ? make("Archive", "archive", "archive", "e")
    : make("Move to inbox", "inbox", "move_to_inbox"),
    place !== "trash" && make("Bin", "trash", "trash", "#"),
    chosen.some((t) => t.unread) ? make("Mark read", "read", "mark_read", "Shift+I") : make("Mark unread", "unread", "mark_unread", "Shift+U"),
    label,
    canMove() && !several(chosen) && { name: "Move to…", icon: "folder", key: "v", run: chooseMove },
    home && chosen.length === 1 && { name: "Sort…", icon: "move", run: ([id]) => chooseSorting(row(id)) },
  ].filter(Boolean);
}

/** Takes rows out of the list, keeping the cursor on its conversation. */
function dropRows(ids) {
  const at = threads[cursor]?.id;
  threads = threads.filter((t) => !ids.has(t.id));
  const now = threads.findIndex((t) => t.id === at);
  cursor = now === -1 ? Math.min(cursor, threads.length - 1) : now;
}

/**
 * What to read when done with the open conversation beside a list: the one below, else above. On the home screen from
 * the same part, in the week from the same day. To be asked before anything about the conversation changes.
 */
function nextAfter(gone) {
  const now = row(open?.thread.id ?? opening);
  if (!now || !$("list-pane").getClientRects().length || working()) return null;
  const list = atHome() ? partOf(now, threads, isFresh) : atCalendar() ? sameDay(now.id).map(row).filter(Boolean) : threads;
  const at = list.indexOf(now);
  const stays = (t) => !gone.has(t.id) && !t.only_draft;
  return list.slice(at + 1).find(stays) ?? list.slice(0, Math.max(at, 0)).findLast(stays) ?? null;
}

function readNext(next) {
  if (!next) return closeThread();
  openThread(next);
  $("threads").querySelector(".cursor")?.scrollIntoView({ block: "nearest" });
}

function go(to, text = "", day = null) {
  dropWork();
  fresh.clear();
  if (to === "calendar" && view !== "calendar") { showToday(); calendar.box = null; }
  dayShown = day;
  calendar.days.clear();
  calendar.wide = new Map();
  calendar.note = "";
  view = to;
  search = text;
  $("search").value = day ? "" : text;
  cursor = -1;
  checked.clear();
  threads = [];
  next = null;
  drawViews();
  drawList("Loading…");
  return load();
}

/** Everything of one day, as a list. */
const showDay = (d) => { closeThread(); go("calendar", searchFor(d), dayName.format(d)); };
const leaveDay = () => { closeThread(); go("calendar"); };

/** Takes in the mail of a day that was loaded. */
let drawing;
function takeDays(list) {
  const at = threads[cursor]?.id;
  const came = new Map(list.map((t) => [t.id, t]));
  threads = [...threads.filter((t) => !came.has(t.id) && (onSomeDay(t.id) || t.id === open?.thread.id)), ...list];
  cursor = threads.findIndex((t) => t.id === at);
  drawing ??= setTimeout(() => { drawing = null; if (atCalendar()) drawList(); }, 40);
}

async function loadCalendar({ quiet = false, today = false } = {}) {
  const run = ++listRun;
  const alive = () => run === listRun;
  try {
    await loadDays({
      alive, peek, got: takeDays, has: (id) => !!row(id),
    }, today);
    if (alive()) countUnread();
  } catch (e) {
    if (!alive()) return;
    calendar.note = threads.length ? "" : errorText(e);
    drawList();
    if (!quiet && threads.length || e.kind === "signed_out") failed(e);
  }
}

async function load(more = false) {
  if (atCalendar()) return loadCalendar();
  const run = ++listRun;
  $("more").disabled = true;
  try {
    const page = await fetchPage(more ? next : null);
    if (run !== listRun) return;
    const known = new Set(threads.map((t) => t.id));
    threads = more ? [...threads, ...page.threads.filter((t) => !known.has(t.id))] : page.threads;
    if (more && shown().length > 1) {
      const at = threads[cursor]?.id;
      threads.sort(byDate);
      cursor = threads.findIndex((t) => t.id === at);
    }
    pages = more ? pages + 1 : 1;
    homeMore = page.more;
    next = page.next;
    drawList();
    workChanged();
    if (atHome() && !open) {
      $("threads").classList.add("enter");
      if (threads[0]) $("app").style.setProperty("--who", colorOf(personOf(threads[0]).key));
    }
    countUnread();
  } catch (e) {
    if (run !== listRun) return;
    drawList(threads.length ? "" : errorText(e));
    if (e.kind === "signed_out" || threads.length) failed(e);
  } finally {
    $("more").disabled = false;
  }
}

async function countUnread(arrived = false) {
  const before = counts;
  const [from, box] = [accounts, mailbox];
  const all = await Promise.all(accounts.map((_, i) => ask(i, "inbox_counts").catch(() => null)));
  if (from !== accounts || !accounts.length) return;
  keepCounts(all);
  drawViews();
  if (box !== mailbox) return;
  if (atHome() && threads.length && (before.unread !== counts.unread || before.total !== counts.total)) drawList();
  invoke("announce", { unread: allUnread(), arrived }).catch(() => {});
}

// ---------- New mail ----------

let known = []; // by mailbox: the newest message of every inbox conversation seen, by conversation
let watched = 0;

/** Looks for new mail, whatever is on screen, and shows who it is from. */
async function watch() {
  const from = accounts;
  if (!from.length) return;
  // The refresh reports trouble.
  const pages = await Promise.all(from.map((_, i) => ask(i, "list", { view: "inbox", search: "", page: null }).catch(() => null)));
  if (from !== accounts) return;
  // Older ones turn up here too, when those above them are archived.
  const since = watched - 10 * 60000;
  const came = pages.flatMap((page, i) => {
    if (!page) return [];
    const seen = known[i];
    const list = seen ? page.threads.filter((t) => t.unread && seen.get(t.id) !== t.last_message_id && t.date_ms > since) : [];
    known[i] ??= new Map();
    for (const t of page.threads) known[i].set(t.id, t.last_message_id);
    return mark(i, list);
  });
  watched = Date.now();
  // Read, moved or deleted somewhere else, such as on a phone.
  dealtWith(announced.filter((t) => {
    const page = pages[t.mailbox]?.threads;
    if (!page?.length) return false;
    const now = page.find((p) => p.id === t.id);
    return now ? !now.unread : t.date_ms > page.at(-1).date_ms;
  }).map((t) => t.id));
  if (!came.length) return;
  countUnread(true);
  announced = [...came, ...announced.filter((t) => !came.some((c) => c.id === t.id))];
  drawArrived();
}

let announced = []; // new mail the notice at the top speaks of

/** Takes conversations out of that notice. */
function dealtWith(ids) {
  const left = announced.filter((t) => !ids.includes(t.id));
  if (left.length === announced.length) return;
  announced = left;
  drawArrived();
}

function drawArrived() {
  const box = $("arrived");
  const list = announced;
  const hide = () => { announced = []; box.hidden = true; };
  if (!list.length) return hide();
  const [first] = list;
  const people = [...new Set(list.map((t) => personOf(t).name))];
  box.style.setProperty("--c", colorOf(personOf(first).key));
  box.replaceChildren(avatar(personOf(first).name, personOf(first).key),
    h("button", { type: "button", class: "what", onclick: () => {
      hide();
      if (list.length > 1) { closeThread(); select(first.mailbox); return go("home"); }
      if (!shown().includes(first.mailbox)) { closeThread(); select(first.mailbox); go("home"); }
      dropWork();
      openThread(row(first.id) ?? first);
    } }, h("b", {}, list.length > 1 ? `${list.length} new mails` : people[0]), h("span", {}, list.length > 1 ? people.join(", ") : first.subject || "(no subject)")),
    h("button", { type: "button", class: "tool", title: "Dismiss", "aria-label": "Dismiss", onclick: hide }, "×"));
  box.hidden = false;
}

async function check() {
  await watch();
  // Reading all the days again and again would use up what Gmail allows.
  if (atCalendar()) return calendar.loading ? undefined : loadCalendar({ quiet: true, today: true });
  await refresh(true);
  dropGone().catch(() => {}); // The refresh reports trouble.
}

/** Takes out what was archived or deleted somewhere else, where a refresh does not show it: in a pile, and after the first page. */
async function dropGone() {
  const inbox = atHome() || view === "inbox" && (!search || search.startsWith("in:inbox"));
  const pile = pileIds();
  if (!inbox || !pile && pages <= 1) return;
  const [from, run, turn] = [accounts, listRun, workTurn()];
  const maybe = threads.filter((t) => t.in_inbox && (!pile || pile.includes(t.id)));
  const gone = [];
  for (const box of new Set(maybe.map((t) => t.mailbox))) {
    const ids = await ask(box, "inbox_ids");
    if (!ids) continue;
    const there = new Set(ids);
    gone.push(...maybe.filter((t) => t.mailbox === box && !there.has(t.id)));
  }
  // What the user did meanwhile may be the reason. There is a next time.
  if (!gone.length || from !== accounts || run !== listRun || turn !== workTurn()) return;
  const ids = gone.map((t) => t.id);
  const at = threads[cursor]?.id;
  for (const t of gone) t.in_inbox = false;
  const keep = workGone(ids);
  threads = threads.filter((t) => !ids.includes(t.id) || t.id === keep);
  cursor = threads.findIndex((t) => t.id === at);
  for (const id of ids) checked.delete(id);
  dealtWith(ids);
  drawList();
  workRedraw();
}

// ---------- Working through a pile ----------

function workFrom(name, list) {
  const ids = list.filter((t) => !t.only_draft).map((t) => t.id);
  if (!ids.length) return toast("There is nothing here to work through");
  const home = view;
  checked.clear();
  closeThread();
  startWork({ name, ids, leave: () => { closeThread(); go(home); } });
}

/** Everything in the current list, also what is not loaded yet. */
function workHere() {
  if (atHome() || atCalendar()) return workInbox();
  const ids = threads.filter((t) => !t.only_draft).map((t) => t.id);
  if (!ids.length || view === "drafts" && !search) return;
  const [to, text, day] = [view, search, dayShown];
  checked.clear();
  closeThread();
  const inbox = view === "inbox" && !search;
  startWork({ name: title(), ids, paged: true, total: inbox ? counts.total : null, takes: () => true, leave: () => { closeThread(); go(to, text, day); } });
}

const workInbox = () => workInboxFor("", "Inbox", counts.total);
const workNew = () => workInboxFor("in:inbox is:unread", "New mail", counts.unread);

async function workInboxFor(text, name, total) {
  closeThread();
  await go("inbox", text);
  if (view !== "inbox" || search !== text || working()) return;
  const ids = threads.filter((t) => !t.only_draft).map((t) => t.id);
  if (!ids.length) return go("home");
  startWork({ name, ids, paged: true, total, takes: () => true, leave: () => { closeThread(); go("home"); } });
}

/** Brings in new mail without losing the place, the selection or loaded pages. */
async function refresh(quiet, sent = false) {
  if (!account) return;
  loadLabels();
  if (atCalendar()) return loadCalendar({ quiet });
  const run = ++listRun;
  try {
    const page = await fetchPage();
    if (run !== listRun) return;
    homeMore = page.more;
    const at = threads[cursor]?.id;
    const fresh = new Set(page.threads.map((t) => t.id));
    const oldest = accounts.map((_, i) => page.threads.findLast((t) => t.mailbox === i)?.date_ms ?? 0);
    // Rows newer than this page's end that are not in it have left this view.
    const rest = pages > 1 ? threads.filter((t) => !fresh.has(t.id) && t.date_ms <= oldest[t.mailbox]) : [];
    if (pages <= 1) next = page.next;
    threads = [...page.threads, ...rest];
    if (shown().length > 1) threads.sort(byDate);
    cursor = threads.findIndex((t) => t.id === at);
    for (const id of checked) if (!row(id)) checked.delete(id);
    drawList();
    drawThreadLabels();
    workChanged(next ? Math.max(...oldest) : 0);
    countUnread();
    const now = open && row(open.thread.id);
    if (now && now.message_count > open.thread.messages.filter((m) => !m.labels.includes("DRAFT")).length) {
      if (sent && $("compose").hidden) openThread(now);
      else showNewMessageNotice(now);
    }
  } catch (e) {
    if (run === listRun && (!quiet || e.kind === "signed_out")) failed(e);
  }
}

// ---------- Actions ----------

/** The selected conversations, else the open one, else the one at the cursor. */
function targets() {
  if (checked.size) return [...checked];
  if (open) return [open.thread.id];
  return threads[cursor] ? [threads[cursor].id] : [];
}

const send = (action, list) => Promise.all([...new Set(list.map((t) => t.mailbox))].map((box) =>
  ask(box, "act", { action, targets: list.filter((t) => t.mailbox === box).map((t) => ({ id: t.id, last_message_id: t.last_message_id })) })
    .then((r) => { if (r.error) throw r.error; })));

const DONE = { archive: "Archived", trash: "Moved to the bin", untrash: "Moved to inbox", move_to_inbox: "Moved to inbox" };

/**
 * Resolves to a function that undoes it if that is possible, or to false if it
 * failed. With `quiet`, showing and undoing it is up to the caller.
 */
async function act(action, ids = targets(), quiet = false) {
  let list = ids.map((id) => row(id) ?? (open?.thread.id === id ? open.summary : null)).filter(Boolean);
  if (action === "archive") list = list.filter((t) => t.in_inbox);
  if (!list.length) return;
  if (action === "move_to_inbox" && !several(list) && serviceOf(list[0]) === "Outlook") {
    // Out of its folder, so that undoing it puts it back there.
    const all = (labelsOf[list[0].mailbox] ?? []).filter((l) => l.kind === "folder").map((l) => l.id);
    if (list.every((t) => t.labels.some((l) => all.includes(l)))) return setLabels(list, ["INBOX"], all, quiet, DONE[action]);
  }
  const before = list.map((t) => ({ ...t }));
  const place = search ? "" : view;
  const leaves = action === "trash" || (action === "archive" && onlyInbox()) || (DONE[action] && (place === "trash" || place === "spam"));
  const gone = new Set(list.map((t) => t.id));
  const reading = gone.has(open?.thread.id ?? opening);
  const next = reading && (leaves || action === "mark_unread") ? nextAfter(gone) : null;

  for (const t of list) {
    if (action === "star" || action === "unstar") t.starred = action === "star";
    if (action === "mark_read" || action === "mark_unread") t.unread = action === "mark_unread";
    if (action === "archive" || action === "trash") t.in_inbox = false;
    if (action === "move_to_inbox" || action === "untrash") t.in_inbox = true;
  }
  if (leaves) dropRows(gone);
  if (DONE[action] || action === "mark_read") dealtWith([...gone]);
  if (DONE[action]) for (const id of gone) checked.delete(id);
  if (reading) {
    if (leaves || action === "mark_unread") readNext(next);
    else drawThreadBar();
  }
  drawList();

  try {
    await send(action, list);
    if (action === "untrash") await send("move_to_inbox", list);
  } catch (e) {
    await failed(e);
    await refresh(true);
    return false;
  }
  countUnread();
  if (!DONE[action]) return null;
  if (atCalendar()) refresh(true); // Others of that day take the free places.
  const undo = async () => {
    lastUndo = null;
    try {
      const inboxed = before.filter((t) => t.in_inbox);
      if (action === "trash") {
        await send("untrash", before);
        if (inboxed.length) await send("move_to_inbox", inboxed);
      } else if (action === "archive") await send("move_to_inbox", before);
      else if (action === "untrash") await send("trash", before);
      else await send("archive", before);
    } catch (e) { await failed(e); }
    return refresh(true);
  };
  if (quiet) return undo;
  // Leaving spam cannot be undone here: this version does not mark spam.
  const canUndo = place !== "spam";
  lastUndo?.close();
  const close = toast(before.length > 1 ? `${DONE[action]}: ${before.length} conversations` : DONE[action],
    { seconds: 8, actions: canUndo ? { Undo: undo } : {} });
  lastUndo = canUndo ? { close, run: undo } : null;
}

// ---------- Sorting by hand ----------

/** Takes conversations off the reply and waiting lists until something new arrives. */
async function settle(ids = targets()) {
  const list = ids.map(row).filter((t) => t?.place === "reply" || t?.place === "waiting");
  if (!list.length) return;
  const set = (value) => Promise.all(list.map((t) => invoke("sort_thread", { id: t.id, last: t.last_message_id, needsReply: value })));
  await sortWith(() => set(false), () => set(null), list[0].place === "waiting" ? "No longer waiting" : "No reply needed");
}

async function sortWith(change, back, text) {
  try { await change(); } catch (e) { return failed(e); }
  checked.clear();
  await refresh(true);
  if (open) drawThreadBar();
  const undo = async () => {
    lastUndo = null;
    try { await back(); } catch (e) { return failed(e); }
    refresh(true);
  };
  lastUndo?.close();
  lastUndo = { close: toast(text, { seconds: 8, actions: { Undo: undo } }), run: undo };
}

function chooseSorting(t) {
  if (!t) return;
  const menu = $("sort-menu");
  const pick = (name, run, on) => h("button", { type: "button", "aria-pressed": on === undefined ? null : String(on), onclick: () => { menu.close(); run(); } }, name);
  const { sender } = t;
  const always = (place) => {
    let before = null;
    return sortWith(async () => {
      before = await invoke("sort_sender", { email: sender.email, place });
      if (place) unfold(place);
    }, () => invoke("sort_sender", { email: sender.email, place: before }),
    place ? `Mail from ${sender.name} now goes under “${PLACES[place][0]}”` : `Mail from ${sender.name} is sorted automatically`);
  };
  const needs = () => sortWith(() => invoke("sort_thread", { id: t.id, last: t.last_message_id, needsReply: true }),
    () => invoke("sort_thread", { id: t.id, last: t.last_message_id, needsReply: null }), "Moved to “Reply”");
  menu.replaceChildren(h("h2", { id: "sort-title" }, "Where does this belong?"),
    h("p", { class: "quiet" }, "This conversation, until a new message arrives:"),
    h("div", { class: "choices" }, t.place === "reply" || t.place === "waiting"
      ? pick(t.place === "waiting" ? "Stop waiting" : "No reply needed", () => settle([t.id])) : t.in_inbox && sender ? pick("Needs my reply", needs) : null),
    ...(sender ? [h("p", { class: "quiet" }, `Always put mail from ${sender.name} under:`),
      h("div", { class: "choices" }, ...Object.entries(PLACES).map(([p, [name]]) => pick(name, () => always(p), t.place === p)), pick("Decide automatically", () => always(null)))] : []),
    h("footer", {}, button("Cancel", () => menu.close())));
  menu.showModal();
}

/** Mail in spam or trash has to be taken out of there first. */
const canMove = () => !inTrash() && (search || view !== "spam");

/** Opens the list of labels to move conversations into: that label on, out of where they are. */
function chooseMove(ids = targets()) {
  const chosen = ids.map((id) => row(id) ?? (open?.thread.id === id ? open.summary : null)).filter((t) => t && !t.only_draft);
  if (!chosen.length || !canMove() || several(chosen)) return;
  select(chosen[0].mailbox);
  const word = words().place;
  const menu = $("label-menu");
  const from = account;
  const move = (l) => {
    menu.close();
    if (working()) moveNow(l, chosen.map((t) => t.id));
    else moveTo(chosen, l);
  };
  const here = search ? null : labelId();
  const places = (folders() ?? []).filter((l) => l.id !== here).map((l) => ({ name: l.name.toLowerCase(), l, el: h("li", {}, h("button", { type: "button", onclick: () => move(l) }, dot(l), l.name)) }));
  const make = h("button", { type: "button", onclick: async () => {
    make.disabled = true;
    try {
      const made = await invoke("create_label", { name: filter.value.trim(), kind: word });
      if (from !== account) return;
      labelRun++; // A list asked for earlier does not have it yet.
      keepLabels(arrange([...(labels ?? []), made]));
      drawAllLabels();
      // Closing the box while it was being made means not to move.
      if (menu.open && make.isConnected) move(made);
    } catch (e) { menu.close(); failed(e); } finally { make.disabled = false; }
  } });
  const narrow = () => {
    const text = filter.value.trim();
    for (const p of places) p.el.hidden = !p.name.includes(text.toLowerCase());
    make.hidden = !text || (folders() ?? []).some((l) => l.name.toLowerCase() === text.toLowerCase());
    make.textContent = `Create “${text}” and move`;
  };
  const filter = h("input", { type: "search", placeholder: "Find or create a label", "aria-label": "Find or create a label", autocomplete: "off", spellcheck: "false" });
  filter.addEventListener("input", narrow);
  filter.addEventListener("keydown", (e) => {
    if (e.key !== "Enter" && e.key !== "ArrowDown") return;
    e.preventDefault();
    const text = filter.value.trim().toLowerCase();
    const fits = places.find((p) => p.name === text) ?? places.find((p) => !p.el.hidden);
    // Enter moves only to what was typed for.
    if (e.key === "Enter" && text && fits) return move(fits.l);
    (fits?.el.firstChild ?? make).focus();
  });
  narrow();
  menu.replaceChildren(h("h2", { id: "label-title" }, chosen.length > 1 ? `Move ${chosen.length} conversations to` : "Move to"),
    ...(labels ? [filter, h("ul", {}, ...places.map((p) => p.el)), make] : [h("p", {}, "Your labels have not loaded. Refresh, then try again.")]),
    h("footer", {}, button("Cancel", () => menu.close())));
  menu.showModal();
}

/** Resolves as `act` does. */
function moveTo(chosen, to, quiet = false) {
  const here = search ? null : labelId();
  if (to.kind === "category") return setLabels(chosen, [to.id], [], quiet, `Marked as ${to.name}`);
  const others = to.kind === "folder" ? folders().map((l) => l.id).filter((id) => id !== to.id) : here ? [here] : [];
  return setLabels(chosen, [to.id], ["INBOX", ...others], quiet, `Moved to ${to.name}`);
}

/** What dropping conversations on a place in the sidebar does, or null if nothing. */
function dropOn(to, ids) {
  const list = ids.map(row).filter(Boolean);
  const some = (which, run) => { const fit = list.filter(which); return fit.length ? () => run(fit) : null; };
  const doing = (action) => (fit) => act(action, fit.map((t) => t.id));
  if (to === "trash") return inTrash() ? null : some(() => true, doing("trash"));
  if (to === "inbox") return some((t) => !t.in_inbox && !t.only_draft, doing(inTrash() ? "untrash" : "move_to_inbox"));
  const l = to?.startsWith("label:") && labelOf(to.slice(6));
  if (!l || !canMove() || to === view && !search || list.some((t) => t.mailbox !== mailbox)) return null;
  return some((t) => !t.only_draft && (t.in_inbox && l.kind !== "category" || !t.labels.includes(l.id)), (fit) => moveTo(fit, l));
}

/** Opens the label list for the conversations an action would apply to. */
function chooseLabels(ids = targets()) {
  // Kept from here on, so a refresh behind the box cannot change what it is for.
  const chosen = ids.map((id) => row(id) ?? (open?.thread.id === id ? open.summary : null)).filter(Boolean);
  if (!chosen.length || several(chosen)) return;
  select(chosen[0].mailbox);
  const word = words();
  const menu = $("label-menu");
  const boxFor = (l) => {
    const count = chosen.filter((t) => t.labels.includes(l.id)).length;
    const input = h("input", { type: "checkbox" });
    input.checked = count === chosen.length;
    input.indeterminate = count > 0 && count < chosen.length;
    return { l, input, before: input.indeterminate ? null : input.checked, el: h("li", {}, h("label", {}, input, dot(l), l.name)) };
  };
  const boxes = (stickers() ?? []).map(boxFor);
  const all = h("ul", {}, ...boxes.map((b) => b.el));
  const make = h("button", { type: "button", onclick: async () => {
    const from = account;
    make.disabled = true;
    try {
      const made = await invoke("create_label", { name: filter.value.trim(), kind: word.sticker });
      if (from !== account) return;
      labelRun++; // A list asked for earlier does not have it yet.
      keepLabels(arrange([...(labels ?? []), made]));
      const b = boxFor(made);
      b.input.checked = true;
      boxes.unshift(b);
      all.prepend(b.el);
      filter.value = "";
      narrow();
      drawAllLabels();
      b.input.focus();
    } catch (e) { menu.close(); failed(e); } finally { make.disabled = false; }
  } });
  const narrow = () => {
    const text = filter.value.trim();
    for (const b of boxes) b.el.hidden = !b.l.name.toLowerCase().includes(text.toLowerCase());
    make.hidden = !text || boxes.some((b) => b.l.name.toLowerCase() === text.toLowerCase());
    make.textContent = `Create “${text}”`;
  };
  const filter = h("input", { type: "search", placeholder: "Find or create a label", "aria-label": "Find or create a label", autocomplete: "off", spellcheck: "false" });
  filter.addEventListener("input", narrow);
  filter.addEventListener("keydown", (e) => {
    if (e.key !== "Enter" && e.key !== "ArrowDown") return;
    e.preventDefault();
    (boxes.find((b) => !b.el.hidden)?.input ?? make).focus();
  });
  const apply = (e) => {
    e.preventDefault();
    menu.close();
    const changed = boxes.filter((b) => !b.input.indeterminate && b.input.checked !== b.before);
    const ids = (on) => changed.filter((b) => b.input.checked === on).map((b) => b.l.id);
    if (!changed.length) return;
    if (working()) labelNow(ids(true), ids(false));
    else setLabels(chosen, ids(true), ids(false));
  };
  narrow();
  menu.replaceChildren(h("form", { onsubmit: apply },
    h("h2", { id: "label-title" }, outlook() ? "Categories" : chosen.length > 1 ? `Label ${chosen.length} conversations` : "Label conversation"),
    ...(labels ? [filter, all, make] : [h("p", {}, "Your labels have not loaded. Refresh, then try again.")]),
    h("footer", {}, labels ? h("button", { class: "primary" }, "Apply") : null, button("Cancel", () => menu.close()))));
  menu.showModal();
}

/** Resolves as `act` does. */
async function setLabels(chosen, add, remove, quiet = false, done = null) {
  const list = chosen.map((t) => row(t.id) ?? t);
  const has = (t, l) => l === "INBOX" ? t.in_inbox : t.labels.includes(l);
  // What each one needs to get back to how it was, one request per kind.
  const back = new Map();
  for (const t of list) {
    const change = { add: remove.filter((l) => has(t, l)), remove: add.filter((l) => !has(t, l)) };
    const key = JSON.stringify(change);
    if (change.add.length || change.remove.length) back.set(key, { change, list: [...(back.get(key)?.list ?? []), t] });
  }
  if (!back.size) return null;
  const ids = new Set(list.map((t) => t.id));
  const reading = ids.has(open?.thread.id ?? opening);
  const next = reading ? nextAfter(ids) : null;
  for (const t of list) t.labels = [...new Set([...t.labels, ...add])].filter((l) => !remove.includes(l));
  if (open && ids.has(open.thread.id)) open.summary.labels = list.find((t) => t.id === open.thread.id).labels;
  const leavesInbox = remove.includes("INBOX");
  if (leavesInbox) {
    for (const t of list) t.in_inbox = false;
    dealtWith([...ids]);
  }
  if (add.includes("INBOX")) for (const t of list) t.in_inbox = true;
  if (!search && (remove.includes(labelId()) && (done || !working()) || leavesInbox && onlyInbox())) {
    dropRows(ids);
    if (reading) readNext(next);
  }
  for (const id of ids) checked.delete(id);
  drawList();
  if (open) { drawThreadBar(); drawThreadLabels(); }

  try {
    await send({ label: { add, remove } }, list);
  } catch (e) {
    await failed(e);
    await refresh(true);
    return false;
  }
  const box = list[0].mailbox;
  usedOf[box] = [...new Set([...add.filter((l) => l !== "INBOX"), ...(usedOf[box] ?? [])])];
  if (leavesInbox || add.includes("INBOX")) countUnread();
  if (atCalendar()) refresh(true);
  const undo = async () => {
    lastUndo = null;
    try {
      for (const b of back.values()) await send({ label: b.change }, b.list);
      for (const b of back.values()) for (const t of b.list) {
        const now = row(t.id);
        if (!now) continue;
        now.labels = [...new Set([...now.labels, ...b.change.add])].filter((l) => !b.change.remove.includes(l));
        if (b.change.add.includes("INBOX")) now.in_inbox = true;
        if (b.change.remove.includes("INBOX")) now.in_inbox = false;
      }
    } catch (e) { await failed(e); }
    return refresh(true);
  };
  if (quiet) return undo;
  lastUndo?.close();
  const text = done ?? `${serviceOf(list[0]) === "Outlook" ? "Categories" : "Labels"} changed`;
  const close = toast(list.length > 1 ? `${text}: ${list.length} conversations` : text, { seconds: 8, actions: { Undo: undo } });
  lastUndo = { close, run: undo };
}

function toggle(id) {
  if (!checked.delete(id)) checked.add(id);
  drawList();
}

/** Selects one, or with `through` everything from the last one picked, or the open one, to here. */
function pick(id, through) {
  const ids = [...$("threads").querySelectorAll(".row")].map((r) => r.dataset.id);
  const [from, to] = [ids.indexOf([...checked].at(-1) ?? open?.thread.id), ids.indexOf(id)];
  if (!through || from === -1 || to === -1) return toggle(id);
  for (const between of ids.slice(Math.min(from, to), Math.max(from, to) + 1)) checked.add(between);
  checked.delete(id); // So that it is the last one picked.
  checked.add(id);
  drawList();
}

// ---------- Reading ----------

function closeThread() {
  leaveDock();
  open = opening = null;
  drawDock();
  threadRun++;
  $("app").classList.remove("reading");
  $("thread").replaceChildren(h("div", { class: "empty" }, "Choose a conversation to read it"));
}

/** The newest message that is not a draft: what a reply answers. */
const newest = () => open?.thread.messages.findLast((m) => !m.labels.includes("DRAFT"));
const isMe = (a) => accounts.flatMap((x) => x.send_as).some((s) => s.email.toLowerCase() === a.email.toLowerCase());

/** Everyone a reply to all would reach. */
function audience(m) {
  const all = isMe(m.from ?? { email: "" }) ? [...m.to, ...m.cc] : [...(m.reply_to.length ? m.reply_to : [m.from]), ...m.to, ...m.cc];
  const seen = new Set();
  return all.filter((a) => a && !isMe(a) && !seen.has(a.email.toLowerCase()) && seen.add(a.email.toLowerCase()));
}

/** To the sender alone. Writing to everyone is always a choice of its own. */
function reply() {
  const m = newest();
  if (m) return compose("reply", m);
}

/** Who a plain reply goes to. */
const answered = (m) => isMe(m.from ?? { email: "" }) ? m.to : m.reply_to.length ? m.reply_to : [m.from].filter(Boolean);

/** Opens a conversation, ready to write. */
async function answer(t) {
  await openThread(t);
  if (open?.thread.id === t.id) await reply();
}

/** The line under a conversation that starts a reply. */
function drawDock() {
  const m = newest();
  $("dock").hidden = !m;
  const writing = !$("compose").hidden && $("compose").classList.contains("docked");
  // The box takes room from the message being answered.
  if (writing && !$("dock-bar").hidden) requestAnimationFrame(() => { $("thread").scrollTop = $("thread").scrollHeight; });
  $("dock-bar").hidden = writing;
  if (!m) return;
  const people = answered(m);
  // Shops and machines keep their whole name.
  const names = people.map((a) => people.length > 1 ? (a.name ?? a.email).split(/[\s@]/)[0] : a.name ?? a.email);
  const shown = names.length > 3 ? [...names.slice(0, 2), `${names.length - 2} others`] : names.length ? names : ["yourself"];
  $("dock-bar").replaceChildren(
    h("button", { type: "button", class: "write", onclick: reply }, `Write to ${new Intl.ListFormat("en", { type: "conjunction" }).format(shown)}`),
    ...(audience(m).length > 1 ? [button("Reply to all", () => compose("reply_all", m), "a")] : []), button("Forward", () => compose("forward", m), "f"));
}

/** Lets a tile on the home screen grow into its conversation, and back. */
async function morph(id, change) {
  const tile = () => $("threads").querySelector(`.tile[data-id="${CSS.escape(id)}"]`);
  const opening = !$("app").classList.contains("reading");
  if (!atHome() || working() || !document.startViewTransition || document.documentElement.dataset.motion === "off" || matchMedia("(prefers-reduced-motion: reduce)").matches) return change();
  if (opening && tile()) tile().style.viewTransitionName = "focus";
  const transition = document.startViewTransition(() => {
    change();
    if (!$("app").classList.contains("reading") && tile()) tile().style.viewTransitionName = "focus";
  });
  transition.ready.catch(() => {}); // Skipped, for example because another one began.
  // While it runs, the browser gives clicks to the page as a whole. Pass them on.
  const click = (e) => {
    transition.skipTransition();
    requestAnimationFrame(() => {
      const target = document.elementFromPoint(e.clientX, e.clientY)?.closest("button, input, li, a");
      target?.focus();
      target?.click();
    });
  };
  const root = document.documentElement;
  const early = (e) => { if (e.target === root && !e.button) click(e); };
  root.addEventListener("pointerdown", early);
  transition.finished.finally(() => {
    root.removeEventListener("pointerdown", early);
    if (tile()) tile().style.viewTransitionName = "";
  }).catch(() => {});
  await transition.updateCallbackDone;
}

const hero = (subject) => h("header", { class: subject?.length > 60 ? "hero long" : "hero" }, h("h2", {}, subject || "(no subject)"), h("div", { class: "tags", id: "thread-labels" }));

/** Back to the list, or to the whole home screen. */
function leaveThread() {
  const id = open?.thread.id;
  if (!id && dayShown) return leaveDay();
  if (!id) { closeThread(); return drawList(); }
  morph(id, () => { closeThread(); drawList(); });
}

/** `loading` is the conversation, if it was already asked for. */
async function openThread(summary, loading) {
  select(summary.mailbox);
  if (summary.only_draft && !inTrash()) {
    cursor = threads.findIndex((t) => t.id === summary.id);
    drawList();
    return editDraft(summary.last_message_id, summary.mailbox);
  }
  const run = ++threadRun;
  if (open?.thread.id !== summary.id) leaveDock();
  // Until the new one is here, actions must not reach the previous one.
  open = null;
  opening = summary.id;
  const at = threads.findIndex((t) => t.id === summary.id);
  if (at !== -1) cursor = at;
  await morph(summary.id, () => {
    drawDock();
    drawList();
    $("app").classList.add("reading");
    $("app").style.setProperty("--who", colorOf(personOf(summary).key));
    $("thread").replaceChildren(h("div", { class: "bar" }), hero(summary.subject), h("p", { class: "empty" }, "Loading…"));
  });
  if (run !== threadRun) return;
  let thread;
  const slow = setTimeout(() => {
    const text = $("thread").querySelector(".empty");
    if (run === threadRun && text) text.textContent = "Still loading. Gmail allows only so much per minute, so this can take a moment.";
  }, 4000);
  try {
    thread = await (loading ?? fetchThread(summary)).finally(() => clearTimeout(slow));
  } catch (e) {
    if (run !== threadRun) return;
    closeThread();
    return failed(e);
  }
  if (run !== threadRun) return;
  open = { thread, summary };
  opening = null;
  dealtWith([summary.id]);
  drawDock();
  drawThread();
  if (summary.unread) act("mark_read", [summary.id]);
  else drawList();
}

const fetchThread = (t) => ask(t.mailbox, "open_thread", { id: t.id, inTrash: inTrash() }).then((thread) => { mark(t.mailbox, thread.messages); return thread; });

function drawThreadBar() {
  const bar = $("thread").querySelector(".bar");
  const actions = checked.size ? [] : actionsFor(targets().map(row).filter(Boolean));
  // Beside the list it closes; in a small window, where it hides the list, it goes back.
  const leave = { key: "Esc", run: leaveThread };
  bar?.replaceChildren(...[{ ...leave, name: "Back", icon: "previous", kind: "to-list" }, { ...leave, name: "Close", icon: "close", kind: "to-close" }, ...actions].map((a) =>
    h("button", { type: "button", class: a.kind ? `tool ${a.kind}` : "tool", title: a.key ? `${a.name} (${a.key})` : a.name, onclick: () => a.run(targets()) }, icon(a.icon), h("span", {}, a.name))));
}

function showNewMessageNotice(summary) {
  if ($("new-message")) return;
  $("thread").querySelector(".hero")?.after(h("div", { class: "notice", id: "new-message" },
    "There is a new message in this conversation.", button("Show it", () => openThread(summary))));
}

function drawThread() {
  const { thread } = open;
  const last = thread.messages.findLastIndex((m) => !m.labels.includes("DRAFT"));
  const parts = thread.messages.map((m, i) =>
    drawMessage(m, i === last || thread.messages.length === 1 || m.labels.includes("UNREAD") || m.labels.includes("DRAFT")));
  $("thread").replaceChildren(h("div", { class: "bar" }), hero(thread.subject), ...parts);
  drawThreadBar();
  drawThreadLabels();
  if (last > 0) parts[last].scrollIntoView();
  else $("thread").scrollTop = 0;
  $("thread").focus({ preventScroll: true });
}

function drawMessage(m, expanded) {
  const names = (list) => list.map((a) => a.name ? `${a.name} <${a.email}>` : a.email).join(", ");
  const detail = h("span", { class: "detail" });
  const content = h("div", { class: "content" });
  const from = m.from ?? { name: null, email: "(unknown sender)" };
  const head = h("button", { type: "button", class: "head" }, avatar(from.name ?? from.email, from.email),
    h("span", { class: "from" }, h("b", {}, m.from?.name ?? m.from?.email ?? "(unknown sender)"),
      m.from?.name ? h("span", { class: "address" }, ` ${m.from.email}`) : null,
      m.labels.includes("DRAFT") ? h("span", { class: "address" }, " · Draft") : null),
    h("time", {}, fullDate(m.date_ms)), detail);
  const box = h("article", { class: isMe(from) ? "message mine" : "message" }, head, content);

  const set = (value) => {
    box.toggleAttribute("data-open", value);
    head.setAttribute("aria-expanded", value);
    content.hidden = !value;
    detail.textContent = value
      ? [["To", m.to], ["Cc", m.cc], ["Bcc", m.bcc]].filter(([, l]) => l.length).map(([n, l]) => `${n}: ${names(l)}`).join(" · ")
      : m.snippet;
    if (value && !content.firstChild) fill();
  };
  const fill = () => {
    const body = h("div", {}, "Loading…");
    const files = m.attachments.filter((a) => !a.inline);
    if (m.labels.includes("DRAFT")) content.append(h("div", { class: "reply-row" }, button("Continue writing", () => editDraft(m.id, m.mailbox))));
    content.append(body, drawFiles(m, files));
    showBody(m, body, false);
  };
  head.addEventListener("click", () => set(content.hidden));
  set(expanded);
  return box;
}

const PICTURE = /^image\/(png|jpe?g|gif|webp|bmp)$/;
const OPENS = /\.(pdf|txt|csv|md|docx|xlsx|pptx|od[tsp]|png|jpe?g|gif|webp|bmp|tiff?|heic|mp3|m4a|wav|ogg|mp4|m4v|mov|webm)$/i; // as in files.rs
const THUMB_LIMIT = 5 * 1024 * 1024;

function drawFiles(m, files) {
  const pictures = files.filter((a) => PICTURE.test(a.mime));
  const show = async (a) => {
    try {
      const urls = await Promise.all(pictures.map((p) => ask(m.mailbox, "attachment_picture", { messageId: m.id, partId: p.part_id })));
      viewPhotos(pictures.map((p, i) => ({ url: urls[i], name: p.filename, save: () => saveFile(m, p) })), pictures.indexOf(a));
    } catch (e) { failed(e); }
  };
  const run = async (el, work) => {
    el.disabled = true;
    try { await work(); } catch (e) { failed(e); }
    el.disabled = false;
  };
  const link = (text, label, onclick) => h("button", { type: "button", class: "link", "aria-label": label, onclick }, text);
  const list = h("ul", { class: "files" }, ...files.map((a) => {
    const picture = pictures.includes(a);
    const thumb = picture ? h("button", { type: "button", class: "thumb", "aria-label": `View ${a.filename}`, onclick: () => show(a) }, icon("photo")) : null;
    if (picture && a.size < THUMB_LIMIT) {
      ask(m.mailbox, "attachment_picture", { messageId: m.id, partId: a.part_id }).then((src) => thumb.replaceChildren(h("img", { src, alt: "" })), () => {});
    }
    return h("li", {}, thumb, h("span", { class: "name", title: a.filename }, a.filename), h("span", { class: "quiet" }, fileSize(a.size)),
      picture ? link("View", `View ${a.filename}`, () => show(a))
      : OPENS.test(a.filename) ? link("Open", `Open ${a.filename}`, (e) => run(e.target, () => ask(m.mailbox, "open_attachment", { messageId: m.id, partId: a.part_id }))) : null,
      link("Save…", `Save ${a.filename}`, (e) => saveFile(m, a, e.target)));
  }));
  if (files.length > 1) {
    list.append(h("li", { class: "all" }, link(`Save all ${files.length}…`, "Save all files", (e) => run(e.target, async () => {
      const done = await ask(m.mailbox, "save_all", { messageId: m.id });
      if (done) toast(`Saved ${done[0]} files in ${done[1]}`);
    }))));
  }
  return list;
}

/** Lets the pictures that came inside a message be opened and saved. */
function clickablePhotos(doc, m, photos) {
  const known = new Map(photos);
  const shown = [...doc.images].filter((i) => known.has(i.src) && !i.closest("a") && i.naturalWidth > 60);
  const name = (i) => m.attachments.find((a) => a.part_id === known.get(i.src))?.filename ?? "photo";
  shown.forEach((img, at) => {
    img.style.cursor = "zoom-in";
    img.addEventListener("click", () => viewPhotos(shown.map((i) => ({ url: i.src, name: name(i), save: () => saveFile(m, { part_id: known.get(i.src) }) })), at));
  });
}

async function showBody(m, place, allowImages) {
  let body;
  try {
    body = await ask(m.mailbox, "message_body", { id: m.id, allowImages });
  } catch (e) {
    place.replaceChildren(h("p", { class: "error" }, errorText(e)), button("Try again", () => showBody(m, place, allowImages)));
    return;
  }
  const mail = h("div", { class: "mail" });
  mail.append(mailFrame(body.document, { onKey: keys, onReady: (doc, fit) => { sizeLetter(doc); asPlain(doc, mail); foldQuote(doc, mail, fit); clickablePhotos(doc, m, body.photos); } }));
  place.replaceChildren(...imageNotice(m, body, (allow) => showBody(m, place, allow)), mail);
}

/** Says what became of the pictures on the sender's server. */
function imageNotice(m, body, again) {
  const n = body.remote_images;
  const left = body.trackers ? `${body.trackers === 1 ? "1 hidden tracker" : `${body.trackers} hidden trackers`} left out.` : "";
  const always = async (on) => {
    try { await invoke("sender_images", { email: m.from.email, always: on }); } catch (e) { return failed(e); }
    again(false);
  };
  if (!n || body.shown) {
    if (!left && !(n && body.always)) return [];
    const stop = n && body.always && body.trusted;
    return [h("p", { class: "quiet pictures", "data-sender": stop ? m.from.email.toLowerCase() : null, onremoved: () => again(false) }, [stop && `Pictures from ${m.from.email} always show.`, left].filter(Boolean).join(" "),
      ...(stop ? [" ", h("button", { type: "button", class: "link", onclick: () => always(false) }, "Stop")] : []))];
  }
  const why = body.always && !body.trusted ? `This may not really be from ${m.from.email}, so its pictures are blocked.`
    : `${n === 1 ? "1 picture" : `${n} pictures`} blocked. Showing ${n === 1 ? "it" : "them"} can tell the sender you opened this.`;
  return [h("div", { class: "notice" }, h("span", {}, [why, left].filter(Boolean).join(" ")),
    button("Show pictures", () => again(true)),
    ...(body.trusted && !body.always ? [button("Always show from this sender", () => always(true))] : []))];
}

/** Mail without a design of its own takes on the app's colors. */
function asPlain(doc, mail) {
  if (doc.body.querySelector("table, img, font, style, [bgcolor], [style*=color], [style*=background]")) return;
  mail.classList.add("plain-mail");
  const root = doc.documentElement;
  root.style.background = "transparent";
  root.style.color = "canvastext";
  matchLook(doc);
  for (const a of doc.links) a.style.color = "linktext";
}

/** Hides the repeated earlier messages at the end of a reply. */
function foldQuote(doc, mail, fit) {
  const quote = doc.querySelector(".gmail_quote, blockquote[type=cite]");
  if (!quote || open?.thread.messages.length < 2 || /^\W*(forwarded message|begin forwarded)/i.test(quote.textContent.trim())) return;
  if (doc.body.textContent.replace(quote.textContent, "").trim() === "") return;
  quote.style.display = "none";
  mail.after(h("button", { type: "button", class: "dots", title: "Show or hide quoted text", "aria-label": "Show or hide quoted text", onclick: () => {
    quote.style.display = quote.style.display ? "" : "none";
    fit();
  } }, "•••"));
}

async function saveFile(m, a, from = {}) {
  from.disabled = true;
  try {
    const name = await ask(m.mailbox, "save_attachment", { messageId: m.id, partId: a.part_id });
    if (name) toast(`Saved ${name}`);
  } catch (e) { failed(e); }
  from.disabled = false;
}

// ---------- Keyboard ----------

for (const id of ["open-settings", "open-palette", "refresh"]) $(id).title = shortcut($(id).title);
$("open-palette").textContent = shortcut($("open-palette").textContent);

const HELP = [[shortcut("Ctrl+K"), "Do anything"], ["w", "Work through this list"], ["1 to 9, ← / →", "While doing that: label, previous / next mail"], ["j / k", "Next / previous"], ["o or Enter", "Open"], ["u or Esc", "Close the mail"], ["x", "Select"], ["Shift+click", "Select all up to there"], [shortcut("Ctrl+click"), "Select one more"], ["d", "No reply needed"],
  ["e", "Archive"], ["#", "Bin"], ["s", "Star"], ["l", "Label"], ["v", "Move to a label"], ["z", "Undo"], ["Shift+I / Shift+U", "Mark read / unread"], ["c", "Compose"],
  ["r / a / f", "Reply / all / forward"], [shortcut("Ctrl+Enter"), "Check and send"], ["/", "Search"], ["g then h, w, i, s, t, d, a", "Home, week, inbox, starred, sent, drafts, all"], ["← / →, t", "In the week: other days, today"],
  [shortcut("Ctrl+R"), "Refresh"], [shortcut("Ctrl+,"), "Settings"], ["?", "This list"]];

function showHelp() {
  $("help").replaceChildren(h("h2", {}, "Keyboard shortcuts"),
    h("dl", {}, ...HELP.flatMap(([k, d]) => [h("dt", {}, h("kbd", {}, k)), h("dd", {}, d)])),
    button("Close", () => $("help").close()));
  $("help").showModal();
}

function move(step) {
  const rows = () => [...$("threads").querySelectorAll("[data-id]")]; // Not those in a closed group.
  const ids = [...new Set(rows().map((r) => r.dataset.id))]; // On the calendar one can be on several days.
  if (!ids.length) return;
  const at = Math.max(0, Math.min(ids.length - 1, ids.indexOf(threads[cursor]?.id) + step));
  cursor = threads.findIndex((t) => t.id === ids[at]);
  select(threads[cursor].mailbox);
  drawList();
  rows().find((r) => r.dataset.id === ids[at]).scrollIntoView({ block: "nearest" });
  if ($("app").classList.contains("reading") && !threads[cursor].only_draft) openThread(threads[cursor]);
}

function showPalette() {
  const picture = (name) => () => icon(name);
  const ids = targets();
  const chosen = ids.map(row).filter(Boolean);
  const subject = chosen.length === 1 ? chosen[0].subject : `${chosen.length} conversations`;
  const here = () => { closeThread(); };
  openPalette([
    // First, so that Enter alone never changes any mail.
    { name: "Write a new message", hint: "c", picture: picture("drafts"), run: () => compose() },
    { name: "Go through the new mail", picture: picture("bell"), run: workNew },
    { name: "Work through the inbox", picture: picture("inbox"), run: workInbox },
    ...(open ? [{ name: "Reply", hint: subject, picture: picture("sent"), run: reply }] : []),
    ...(chosen.length ? actionsFor(chosen).map((a) => ({ name: a.name, hint: subject, picture: picture(a.icon), run: () => a.run(ids) })) : []),
    ...Object.entries(VIEWS).map(([id, name]) => ({ name: `Go to ${name}`, picture: picture(id), run: () => { here(); go(id); } })),
    ...accounts.map((a, i) => i !== mailbox && { name: `Go to ${boxName(a)}`, hint: a.email, picture: picture("inbox"), run: () => openMailbox(i) }).filter(Boolean),
    ...(labels ?? []).map((l) => ({ name: l.name, hint: l.kind[0].toUpperCase() + l.kind.slice(1), picture: () => dot(l), run: () => { here(); go(`label:${l.id}`); } })),
    ...threads.map((t) => ({ name: t.subject || "(no subject)", hint: personOf(t).name, picture: () => avatar(personOf(t).name, personOf(t).key), run: () => openThread(t) })),
    { name: "Refresh", hint: shortcut("Ctrl+R"), picture: picture("refresh"), run: () => refresh() },
    { name: "Add or leave a mailbox", hint: "Settings", picture: picture("person"), run: openSettings },
    { name: "Safe senders", hint: "Settings", picture: picture("person"), run: openSettings },
    { name: "Settings", hint: shortcut("Ctrl+,"), picture: picture("settings"), run: openSettings },
    { name: "Keyboard shortcuts", hint: "?", picture: picture("all"), run: showHelp },
  ], (text) => ({ name: `Search mail for “${text}”`, picture: picture("search"), run: () => { here(); go(view, text); } }));
}

let afterG = 0;
function keys(e) {
  if (!account || document.querySelector("dialog[open]")) return;
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "r" || e.key === "F5") {
    e.preventDefault();
    return refresh();
  }
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k" && !e.target.closest?.("#compose")) {
    e.preventDefault();
    return working() ? undefined : showPalette();
  }
  if ((e.ctrlKey || e.metaKey) && e.key === ",") {
    e.preventDefault();
    return openSettings();
  }
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  // By name, not by class: a key press in a mail frame comes from another document.
  const typing = /^(INPUT|SELECT|TEXTAREA)$/.test(e.target.tagName) && e.target.type !== "checkbox" || e.target.isContentEditable;
  if (typing) {
    if (e.key === "Escape" && e.target === $("search")) e.target.blur();
    return;
  }
  if (e.target.closest?.("#compose")) return;
  if (e.key === "Enter" && e.target.tagName === "BUTTON") return;
  if (working() && (workKey(e) || !"rafcs?".includes(e.key))) return;

  const last = newest();
  const reading = $("app").classList.contains("reading");
  const at = targets().map(row).filter(Boolean);
  const jump = Date.now() - afterG < 1200 && { h: "home", w: "calendar", c: "calendar", i: "inbox", s: "starred", t: "sent", d: "drafts", a: "all" }[e.key];
  afterG = 0;
  const run = jump ? () => { closeThread(); go(jump); } : {
    j: () => move(1), k: () => move(-1), ArrowDown: !reading && (() => move(1)), ArrowUp: !reading && (() => move(-1)),
    ...(atCalendar() && !reading ? {
      ArrowLeft: () => { turnWeek(-1); go("calendar"); }, ArrowRight: () => { turnWeek(1); go("calendar"); }, t: () => { showToday(); go("calendar"); },
    } : {}),
    o: () => threads[cursor] && openThread(threads[cursor]),
    Enter: () => threads[cursor] && openThread(threads[cursor]),
    u: leaveThread, Escape: leaveThread,
    x: () => threads[cursor] && toggle(threads[cursor].id),
    e: () => act("archive"), "#": () => view !== "trash" && act("trash"), Delete: () => view !== "trash" && act("trash"),
    s: () => act(at.every((t) => t.starred) ? "unstar" : "star"),
    l: () => chooseLabels(), v: () => chooseMove(), d: atHome() && (() => settle()),
    I: () => act("mark_read"), U: () => act("mark_unread"),
    z: () => { if (lastUndo) { lastUndo.close(); lastUndo.run(); } },
    c: () => compose(), r: last ? () => compose("reply", last) : atHome() && threads[cursor] && (() => answer(threads[cursor])), a: last && (() => compose("reply_all", last)), f: last && (() => compose("forward", last)),
    w: workHere, "/": () => $("search").select(), g: () => { afterG = Date.now(); }, "?": showHelp,
  }[e.key];
  if (!run) return;
  e.preventDefault();
  // The next one opens after each of these: a key held down must not go through the list.
  if (e.repeat && ["e", "#", "Delete", "U"].includes(e.key)) return;
  run();
}

// ---------- Start ----------

$("choose-client").addEventListener("click", async () => {
  try {
    await invoke("choose_client_file");
    showWelcome(await invoke("status"));
  } catch (e) { showWelcome(await invoke("status"), errorText(e)); }
});
$("sign-in").addEventListener("click", () => {
  $("sign-in").disabled = true;
  $("cancel-sign-in").hidden = false;
  $("welcome-error").hidden = true;
  enter("sign_in");
});
$("welcome-outlook").addEventListener("click", () => { openSettings(); addAccount("Outlook"); });
$("cancel-sign-in").addEventListener("click", () => invoke("cancel_sign_in"));
$("retry").addEventListener("click", () => enter("start"));
$("open-sample").addEventListener("click", () => enter("open_sample"));
$("sign-out").addEventListener("click", async () => {
  try {
    await mayLeave();
    await invoke("sign_out");
    showWelcome(await invoke("status"));
  } catch (e) { failed(e); }
});
$("compose-button").addEventListener("click", () => compose());
$("search-form").addEventListener("submit", (e) => {
  e.preventDefault();
  closeThread();
  go(view, $("search").value.trim());
  $("search").blur();
});
// The clear button in the search box.
$("search").addEventListener("search", () => { if (!$("search").value && search) go(view); });
$("refresh").addEventListener("click", () => refresh());
// Mail that is still moving in from the side must not be scrolled to sideways.
$("thread").addEventListener("scroll", () => { if ($("thread").scrollLeft) $("thread").scrollLeft = 0; });
$("open-palette").addEventListener("click", showPalette);
$("more").addEventListener("click", () => load(true));
document.addEventListener("keydown", keys);
setUpCompose({
  // A reply is written under the conversation it belongs to, if that is open.
  dock: (d) => d.mode !== "forward" && d.source_id && open?.thread.messages.some((m) => m.id === d.source_id) ? $("dock") : null,
  changed: drawDock, audience: (m) => audience(m).length,
  afterSend: () => refresh(true, true), afterSave: () => { if (view === "drafts" && !search) refresh(true); },
});
setUpLayout();
setUpAccounts({ added, mayLeave, signedOut });
$("open-settings").prepend(icon("settings"));
setUpDragging({
  dropOn,
  // A ticked conversation brings the other ticked ones along.
  idsFor: (id) => { select(row(id)?.mailbox); return checked.has(id) ? [...checked] : [id]; },
  nameOf: (ids) => ids.length > 1 ? `${ids.length} conversations` : row(ids[0])?.subject || "(no subject)",
});
setUpWork({
  threads: () => threads, row, labels: () => stickers(), usedLabels: () => usedOf[mailbox] ?? [], words, select: (t) => select(t.mailbox), dot, person: personOf, reply, inSpam: () => view === "spam" && !search,
  hasMore: () => !!next, loadMore: () => load(true),
  act: (action, ids) => act(action, ids, true), label: (t, add, remove) => setLabels([t], add, remove, true), chooseLabels: () => chooseLabels(),
  canMove, chooseMove, move: (ids, to) => moveTo(ids.map(row).filter(Boolean), to, true),
  show: openThread, fetch: fetchThread,
  blank: (content) => { closeThread(); $("thread").replaceChildren(typeof content === "string" ? h("div", { class: "empty" }, content) : content); },
  /** Puts back what had left the list. */
  restore: (items) => {
    for (const t of items) if (!row(t.id)) threads.push(t);
    if (!atHome()) threads.sort((a, b) => b.date_ms - a.date_ms);
    drawList();
  },
});
setInterval(check, REFRESH_SECONDS * 1000);
addEventListener("focus", () => { if (Date.now() - watched > 10000) check(); });
// First, so that the app does not open in the wrong colors.
await setUpSettings();
enter("start");
