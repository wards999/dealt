import { $, h, invoke, listen, toast, errorText, fileSize, mailFrame, icon } from "./util.js";
import { setUpEditor, insertPhoto, syncToolbar, closePopover, showFormatting } from "./editor.js";

const LIMIT = 25 * 1024 * 1024;
// See MAX_MESSAGE in outlook.rs, which has the last word.
const OUTLOOK_LIMIT = 2 * 1024 * 1024;
const limits = (d) => accounts?.[d.mailbox]?.service === "Outlook" ? [OUTLOOK_LIMIT, "With Outlook, the app's limit is 2 MB for now."] : [LIMIT, "Gmail's limit is 25 MB."];

// One message is open at a time; others wait in the sidebar.
let current = null;
const parked = [];
// The open mailboxes, and the one a new message is written from.
let accounts = null;
let box = 0;
const outgoing = new Map(); // held or being sent, by outbox number
const early = new Map(); // results that arrived before send() returned
const stopped = new Set(); // stopped by closing the app before send() returned
let options = {};

const isEmpty = (d) =>
  !d.files.length && !/<img/i.test(d.html) && !d.html.replace(/<[^>]*>|&nbsp;|\s/g, "") && (d.mode !== "new" || !(d.to + d.subject + d.cc + d.bcc).trim());
/** Typed here, but not in Gmail's Drafts yet. */
const unsaved = (d) => d.version !== d.saved && !(isEmpty(d) && !d.draft_id);

function tellApp() {
  if (current) save();
  invoke("set_writing", { writing: [current, ...parked].some((d) => d && unsaved(d)) });
}

/** Copies the form into the open message. */
function save() {
  for (const f of ["from", "to", "cc", "bcc", "subject"]) current[f] = $(f).value;
  current.html = $("editor").innerHTML;
  current.quote = $("quote").checked;
  return current;
}

/** What the app needs to build the message. */
function parcel(d) {
  const { mode, source_id, from, to, cc, bcc, subject, html, quote } = d;
  return {
    draft: { mode, source_id, from, to, cc, bcc, subject, html, quote, source_parts: d.source_files.map((f) => f.part_id) },
    files: d.files.map((f) => f.id),
    photos: d.photos.filter((p) => html.includes(p.url)).map((p) => p.id),
    draftId: d.draft_id ?? null,
    mailbox: d.mailbox,
  };
}

const release = (d) => invoke("drop_files", { ids: [...d.files, ...d.photos].map((f) => f.id) });

// ---------- Saving to Gmail's Drafts ----------

function changed() {
  if (!current) return;
  current.version++;
  schedule(current);
  tellApp();
}

function schedule(d) {
  clearTimeout(d.timer);
  if (d.stopped) return;
  // Every save carries the whole message, so large files make it wait longer.
  const megabytes = totalSize(d) / 1024 / 1024;
  d.timer = setTimeout(() => store(d).catch(() => {}), 1500 + Math.min(megabytes, 25) * 1000);
}

/** Saves until nothing is left to save. One save per message at a time. */
async function store(d) {
  clearTimeout(d.timer);
  while (!d.stopped) {
    if (d.storing) { await d.storing; continue; }
    if (d === current) save();
    if (!unsaved(d)) break;
    const version = d.version;
    showState(d, "Saving…");
    d.storing = invoke("save_draft", parcel(d));
    try {
      const saved = await d.storing;
      d.draft_id = saved.id;
      d.message_ids.push(saved.message_id);
      d.saved = version;
      showState(d, "Saved to Drafts");
      options.afterSave?.();
    } catch (e) {
      showState(d, `Not saved: ${errorText(e)}`, true);
      d.timer = setTimeout(() => store(d).catch(() => {}), 20000);
      throw e;
    } finally {
      d.storing = null;
      tellApp();
    }
  }
}

function showState(d, text, bad = false) {
  d.state = [text, bad];
  if (d !== current) return;
  $("save-state").textContent = text;
  $("save-state").title = text;
  $("save-state").classList.toggle("error", bad);
}

/** Stores everything that is open. False if something could not be stored. */
export async function flushDrafts() {
  const results = await Promise.allSettled([current, ...parked].filter(Boolean).map(store));
  return results.every((r) => r.status === "fulfilled") && ![current, ...parked].some((d) => d?.sending);
}

// ---------- Files and photos ----------

function totalSize(d) {
  return [...d.files, ...d.source_files, ...d.photos.filter((p) => d.html.includes(p.url))].reduce((n, f) => n + f.size, 0);
}

function showFiles() {
  const chip = (name, size, url, remove) => h("li", {}, url ? h("img", { class: "thumb", src: url, alt: "" }) : null,
    h("span", { class: "name", title: name }, name), h("span", { class: "quiet" }, fileSize(size)),
    h("button", { type: "button", class: "plain", title: "Remove", "aria-label": `Remove ${name}`, onclick: remove }, "×"));
  const total = totalSize(save());
  const [limit, reason] = limits(current);
  $("compose-files").replaceChildren(
    ...current.source_files.map((f) => chip(f.filename, f.size, null, () => {
      current.source_files = current.source_files.filter((x) => x !== f);
      showFiles();
      changed();
    })),
    ...current.files.map((f) => chip(f.name, f.size, f.url, () => {
      current.files = current.files.filter((x) => x !== f);
      invoke("drop_files", { ids: [f.id] });
      showFiles();
      changed();
    })),
    ...(total > limit ? [h("li", { class: "error" }, `${fileSize(total)} in all. ${reason}`)] : []));
}

/** `inText` puts pictures in the message itself instead of beside it. */
function take(d, added, inText) {
  for (const f of added) {
    if (inText && f.url && d === current) {
      d.photos.push(f);
      insertPhoto(f, changed);
    } else d.files.push(f);
  }
  if (d === current) {
    showFiles();
    changed();
  } else {
    d.version++;
    schedule(d);
  }
}

async function pick(photos) {
  const d = current;
  try {
    take(d, await invoke("attach_files", { photos }), photos);
  } catch (e) { showError(errorText(e)); }
}

/** Files that were dropped or pasted. */
async function add(files, inText) {
  const d = current;
  d.adding++;
  showError();
  for (const f of files) {
    try {
      const [limit, reason] = limits(d);
      if (f.size > limit) throw { message: `“${f.name}” is too large. ${reason}` };
      const bytes = await f.arrayBuffer().catch(() => { throw { message: `“${f.name}” could not be read. Folders cannot be attached.` }; });
      take(d, [await invoke("add_file", new Uint8Array(bytes), { headers: { "x-name": encodeURIComponent(f.name) } })], inText && f.type.startsWith("image/"));
    } catch (e) {
      if (d === current) showError(errorText(e));
      else toast(errorText(e));
    }
  }
  d.adding--;
}

// ---------- Opening and closing ----------

function showParked() {
  $("parked").replaceChildren(...parked.map((d) =>
    h("button", { type: "button", title: "Continue writing", onclick: () => reopen(d) }, `Draft: ${d.subject || "(no subject)"}`)));
  tellApp();
}

function reopen(d) {
  if (d === current) return $("editor").focus();
  if (parked.includes(d)) parked.splice(parked.indexOf(d), 1);
  show(d);
}

function showError(text) {
  $("compose-error").textContent = text ?? "";
  $("compose-error").hidden = !text;
}

/** Puts the box under the conversation it answers, or floating above the window. */
function place(dock) {
  if ($("compose").classList.contains("docked") !== Boolean(dock)) showFormatting(!dock);
  $("compose").classList.toggle("docked", Boolean(dock));
  if (dock) dock.append($("compose"));
  else $("app").after($("compose"));
}

function show(d, error) {
  if (current) park();
  current = d;
  place(options.dock(d));
  d.stopped = Boolean(d.sending);
  const account = accounts[d.mailbox];
  $("from").replaceChildren(...account.send_as.map((a) =>
    h("option", { value: a.email }, a.name ? `${a.name} <${a.email}>` : a.email)));
  $("from-row").hidden = account.send_as.length < 2 && accounts.length < 2;
  for (const f of ["from", "to", "cc", "bcc", "subject"]) $(f).value = d[f];
  $("editor").innerHTML = d.html; // only what this editor produced, or the app cleaned for it
  $("quote").checked = d.quote;
  $("quote-row").hidden = !d.has_quote;
  $("quote-frame").replaceChildren();
  $("show-quote").hidden = false;
  $("compose-title").textContent = { new: "New message", reply: "Reply", reply_all: "Reply to all", forward: "Forward", draft: "Draft" }[d.mode];
  const showCc = Boolean(d.cc || d.bcc);
  for (const el of document.querySelectorAll(".cc")) el.hidden = !showCc;
  $("add-cc").hidden = showCc;
  $("to-all").hidden = d.mode !== "reply" || !d.others;
  $("signature").hidden = !Object.keys(account.signatures).length;
  $("send").disabled = false;
  showError(error);
  showState(d, ...(d.state ?? [""]));
  showFiles();
  $("compose").hidden = false;
  options.changed();
  showParked();
  if (unsaved(d)) schedule(d);
  if (!d.to) $("to").focus();
  else {
    $("editor").focus();
    getSelection().collapse($("editor"), 0);
  }
  syncToolbar();
}

function hide() {
  current = null;
  closePopover();
  $("compose").hidden = true;
  $("quote-frame").replaceChildren();
  options.changed();
}

/** For when the conversation above the box goes away. */
export function leaveDock() {
  if (current && $("compose").classList.contains("docked")) park();
}

function park() {
  const d = save();
  hide();
  if (d.version !== 0 && !isEmpty(d) || d.draft_id) parked.push(d);
  showParked();
}

/** Closes the box. The message stays in Drafts. */
async function putAway() {
  const d = save();
  hide();
  if (!unsaved(d)) {
    release(d);
    return showParked();
  }
  // Kept at hand until Gmail has it.
  parked.push(d);
  showParked();
  try {
    await store(d);
  } catch (e) {
    return toast(`Not saved to Drafts yet. ${errorText(e)}`);
  }
  if (!parked.includes(d)) return; // opened again meanwhile
  parked.splice(parked.indexOf(d), 1);
  release(d);
  showParked();
  toast("Saved to Drafts");
}

function discard() {
  const d = save();
  hide();
  d.stopped = true;
  clearTimeout(d.timer);
  showParked();
  if (isEmpty(d) && !d.draft_id) return release(d);
  const drop = setTimeout(async () => {
    await d.storing?.catch(() => {});
    release(d);
    if (d.draft_id) await invoke("delete_draft", { draftId: d.draft_id, mailbox: d.mailbox }).catch((e) => toast(`The draft is still in ${accounts?.[d.mailbox]?.service ?? "Drafts"}. ${errorText(e)}`));
    options.afterSave?.();
  }, 8000);
  toast("Draft discarded", { seconds: 7, actions: { Undo: () => { clearTimeout(drop); show(d); } } });
}

const blank = { bcc: "", html: "", files: [], photos: [], source_files: [], message_ids: [], version: 0, saved: 0, adding: 0 };
const fresh = (d) => ({ ...blank, files: [], photos: [], source_files: [], message_ids: [], ...d });

export async function compose(mode = "new", source = null, preset = {}) {
  if (source && current?.source_id === source.id && current.mode === mode) return $("editor").focus();
  const mailbox = source?.mailbox ?? box;
  let start;
  try {
    start = await invoke("template", { mode, sourceId: source?.id ?? null, mailbox });
  } catch (e) {
    toast(errorText(e));
    return;
  }
  show(fresh({
    mode, mailbox, others: Boolean(source) && options.audience(source) > 1, source_id: source?.id ?? null, quote: mode !== "new", has_quote: mode !== "new",
    source_files: mode === "forward" ? source.attachments.filter((a) => !a.inline) : [],
    ...start, ...preset,
  }));
}

/** Continues a stored draft, by the ID of its message. */
export async function editDraft(id, mailbox = box) {
  const known = [current, ...parked].find((d) => d?.message_ids.includes(id));
  if (known) return reopen(known);
  let d;
  try {
    d = await invoke("open_draft", { messageId: id, mailbox });
  } catch (e) {
    toast(errorText(e));
    return;
  }
  const { saved, loses_formatting, ...rest } = d;
  show(fresh({ ...rest, mode: "draft", mailbox, source_id: id, from: d.from ?? accounts[mailbox].send_as[0].email, quote: d.has_quote,
    draft_id: saved.id, message_ids: [saved.message_id] }),
  loses_formatting ? "This draft has formatting this app cannot edit. If you change it here, some of that will be lost." : undefined);
}

/** A mailto: link from a message. */
function mailto(link) {
  const url = new URL(link);
  const get = (name) => url.searchParams.get(name) ?? "";
  let to = url.pathname;
  try { to = decodeURIComponent(to); } catch { /* keep it as written */ }
  const body = h("div");
  get("body").split(/\r?\n/).forEach((line, i) => body.append(...(i ? [h("br")] : []), line));
  compose("new", null, { to: [to, get("to")].filter(Boolean).join(", "), cc: get("cc"), subject: get("subject"), html: body.innerHTML, version: 1 });
}

// ---------- Sending ----------

/**
 * Shows the finished message and asks. Resolves to its number if it is to be
 * sent, and to null otherwise. Nothing can be sent without having been here.
 */
function check(d) {
  const box = $("send-check");
  const facts = h("dl");
  const doubts = h("p", { class: "doubts", role: "alert", hidden: true });
  const file = h("ul", { class: "files" });
  const body = h("div", { class: "mail" }, mailFrame(`<!doctype html><style>html,body{margin:0}body{padding:8px;display:flow-root;font:14px/1.5 Arial,Helvetica,sans-serif;overflow-wrap:anywhere;overflow-y:hidden}</style>${d.html || "<br>"}`));
  const quote = h("details", { hidden: !(d.quote && d.has_quote) }, h("summary", {}, "The original message goes along"));
  quote.addEventListener("toggle", async () => {
    if (!quote.open || quote.children.length > 1) return;
    const place = quote.appendChild(h("div", { class: "mail" }));
    const original = await invoke("quoted_body", { id: d.source_id, mode: d.mode, mailbox: d.mailbox }).catch((e) => { place.textContent = errorText(e); });
    if (original) place.append(mailFrame(original.document));
  });
  const no = h("button", { type: "button", onclick: () => box.close() }, "Keep writing");
  const yes = h("button", { type: "button", class: "primary", disabled: true, onclick: () => box.close("send") }, "Send");
  const since = Date.now();
  let id = null;
  box.returnValue = "";
  box.replaceChildren(h("h2", { id: "send-title" }, "Check before sending"), h("div", { class: "letter" }, facts, doubts, body, quote, file), h("footer", {}, no, yes));
  box.showModal();
  no.focus();

  const { draftId, ...message } = parcel(d);
  invoke("preview", message).then((p) => {
    const names = (list) => list.map((a) => a.name ? `${a.name} <${a.email}>` : a.email).join(", ");
    const line = (name, value) => value ? [h("dt", {}, name), h("dd", {}, value)] : [];
    facts.replaceChildren(...line("To", names(p.to)), ...line("Cc", names(p.cc)), ...line("Bcc", names(p.bcc)),
      ...line("From", names([p.from].filter(Boolean))), ...line("Subject", p.subject || "(no subject)"));
    file.replaceChildren(...p.files.map(([name, size]) => h("li", {}, h("span", { class: "name" }, name), h("span", { class: "quiet" }, fileSize(size)))));
    const people = p.to.length + p.cc.length + p.bcc.length;
    const empty = !d.html.replace(/<(?!img)[^>]*>|&nbsp;|\s/gi, "");
    doubts.textContent = [people > 1 && `This goes to ${people} people.`, empty && "You have not written anything.", !p.subject && "There is no subject."].filter(Boolean).join(" ");
    doubts.hidden = !doubts.textContent;
    id = p.id;
    // The second click of a double click must not land on it.
    setTimeout(() => { yes.disabled = false; }, Math.max(0, 900 - (Date.now() - since)));
  }, (e) => {
    if (!box.open || !no.isConnected) return;
    box.close();
    if (current === d) showError(errorText(e));
  });
  return new Promise((done) => box.addEventListener("close", () => done(box.returnValue === "send" ? id : null), { once: true }));
}

/** The only place that sends, and only what `check` returned. */
async function send() {
  if (!current || $("send-check").open) return;
  const d = save();
  if (d.sending) return showError("This message is already being sent.");
  if (d.adding) return showError("Files are still being added. Try again in a moment.");
  showError();
  const id = await check(d);
  if (id === null) return current === d ? $("editor").focus() : undefined;
  if (current !== d || d.sending) return;
  d.sending = true;
  $("send").disabled = true;
  showError();
  // A save that ends after the message has gone would leave a stray draft.
  d.stopped = true;
  clearTimeout(d.timer);
  await d.storing?.catch(() => {});
  let held;
  try {
    held = await invoke("send", { id, draftId: d.draft_id ?? null });
  } catch (e) {
    d.stopped = false;
    d.sending = false;
    if (unsaved(d)) schedule(d);
    if (current === d) showError(errorText(e));
    else toast(errorText(e));
    $("send").disabled = false;
    return;
  }
  if (current === d) hide();
  else if (parked.includes(d)) parked.splice(parked.indexOf(d), 1);
  showParked();
  const close = toast("Sending…", { seconds: held.seconds, actions: { Undo: async () => {
    if (await invoke("undo_send", { id: held.id })) {
      outgoing.delete(held.id);
      d.sending = false;
      show(d);
    } else toast("Too late to undo: the message is on its way");
  } } });
  outgoing.set(held.id, { draft: d, close });
  if (stopped.delete(held.id)) return notSent([held.id]);
  if (early.has(held.id)) finished(early.get(held.id));
}

/** The app was being closed while these were still waiting to go out. */
function notSent(ids) {
  for (const id of ids) {
    const sent = outgoing.get(id);
    if (!sent) { stopped.add(id); continue; }
    outgoing.delete(id);
    sent.close();
    sent.draft.sending = false;
    show(sent.draft, "Not sent, because you closed the app while it was waiting to go out. Send it again, or close the app to keep it in Drafts.");
  }
}

function finished(result) {
  const sent = outgoing.get(result.id);
  if (!sent) return early.set(result.id, result);
  early.delete(result.id);
  outgoing.delete(result.id);
  sent.close();
  sent.draft.sending = false;
  if (result.error) {
    const text = errorText(result.error);
    toast(`Not sent. ${text}`, { seconds: 0, actions: { "Open message": () => show(sent.draft, text) } });
  } else {
    release(sent.draft);
    toast("Message sent");
  }
  options.afterSend?.();
}

function keys(e) {
  if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) { e.preventDefault(); if (!e.repeat) send(); }
  else if (e.key === "Enter" && e.target.closest?.(".fields") && e.target.tagName === "INPUT") {
    // On to the next field. In a form, Enter would otherwise send.
    e.preventDefault();
    const fields = ["to", "cc", "bcc", "subject", "editor"].map($).filter((el) => el.offsetParent);
    fields[fields.indexOf(e.target) + 1]?.focus();
  }
  else if (e.key === "Escape") {
    e.preventDefault();
    if (!closePopover()) park();
  }
}

// ---------- Set-up ----------

const hasFiles = (e) => e.dataTransfer?.types.includes("Files");

function setUpDropping() {
  let inside = false; // something dragged within the editor
  let off;
  $("editor").addEventListener("dragstart", () => { inside = true; });
  $("editor").addEventListener("dragend", () => { inside = false; });
  document.addEventListener("dragover", (e) => {
    if (inside && $("editor").contains(e.target)) return;
    e.preventDefault();
    if (!accounts || !hasFiles(e) || inside) return;
    document.body.classList.add("dropping");
    clearTimeout(off);
    off = setTimeout(() => document.body.classList.remove("dropping"), 200);
  });
  document.addEventListener("drop", async (e) => {
    if (inside && $("editor").contains(e.target)) return setTimeout(changed);
    e.preventDefault();
    document.body.classList.remove("dropping");
    if (!accounts || inside) return;
    const files = [...(e.dataTransfer?.files ?? [])];
    const inText = $("editor").contains(e.target);
    if (inText) {
      const at = document.caretRangeFromPoint?.(e.clientX, e.clientY);
      if (at && $("editor").contains(at.startContainer)) {
        $("editor").focus();
        getSelection().setBaseAndExtent(at.startContainer, at.startOffset, at.startContainer, at.startOffset);
      }
    }
    if (files.length) {
      if (!current) await compose();
      if (current) add(files, inText);
    } else if (inText) {
      const text = e.dataTransfer?.getData("text/plain");
      if (text) document.execCommand("insertText", false, text);
    }
  });
}

export function setUpCompose(given) {
  options = given;
  listen("send-result", ({ payload }) => finished(payload));
  listen("not-sent", ({ payload }) => notSent(payload));
  listen("mailto", ({ payload }) => accounts && mailto(payload));
  listen("save-drafts", async () => invoke("finish_closing", { saved: await flushDrafts() }));

  $("compose").addEventListener("submit", (e) => e.preventDefault());
  $("send").addEventListener("click", send);
  $("to-all").addEventListener("click", async () => {
    const d = current;
    const all = await invoke("template", { mode: "reply_all", sourceId: d.source_id, mailbox: d.mailbox }).catch((e) => showError(errorText(e)));
    if (!all || current !== d) return;
    d.mode = "reply_all";
    $("to").value = all.to;
    $("cc").value = all.cc;
    if (all.cc) $("add-cc").click();
    $("to-all").hidden = true;
    $("compose-title").textContent = "Reply to all";
    changed();
    $("editor").focus();
  });
  $("close-compose").addEventListener("click", putAway);
  $("discard").addEventListener("click", discard);
  $("discard").append(icon("trash"));
  $("park").addEventListener("click", park);
  $("expand").append(icon("expand"));
  $("expand").addEventListener("click", () => {
    closePopover();
    place(null);
    options.changed();
    $("editor").focus();
  });
  $("compose").addEventListener("input", (e) => { if (!e.target.closest(".popover, #format-bar")) changed(); });
  $("add-cc").addEventListener("click", () => {
    for (const el of document.querySelectorAll(".cc")) el.hidden = false;
    $("add-cc").hidden = true;
    $("cc").focus();
  });
  $("show-quote").addEventListener("click", async () => {
    const d = current;
    const body = await invoke("quoted_body", { id: d.source_id, mode: d.mode, mailbox: d.mailbox }).catch((e) => showError(errorText(e)));
    if (!body || current !== d) return;
    $("show-quote").hidden = true;
    $("quote-frame").replaceChildren(h("div", { class: "mail" }, mailFrame(body.document, { onKey: keys })));
    $("editor").focus(); // the button that had the focus is gone
  });
  setUpEditor({ changed, attach: () => pick(false), photo: () => pick(true), signature: () => {
    const { signatures } = accounts[current.mailbox];
    return signatures[$("from").value] ?? Object.values(signatures)[0];
  } });
  // Pasted text comes in as plain text, so no foreign HTML enters this page.
  $("editor").addEventListener("paste", (e) => {
    e.preventDefault();
    const text = e.clipboardData?.getData("text/plain");
    const files = [...(e.clipboardData?.files ?? [])];
    if (text) document.execCommand("insertText", false, text);
    else if (files.length) add(files, true);
  });
  setUpDropping();
  $("compose").addEventListener("keydown", keys);
}

/** `current` is the mailbox new messages are written from. What is being written keeps its own. */
export function setComposeAccounts(list, now = 0) {
  accounts = list;
  box = now;
  if (list) return;
  for (const d of [current, ...parked]) if (d) { d.stopped = true; clearTimeout(d.timer); }
  if (current) hide();
  parked.length = 0;
  showParked();
}
