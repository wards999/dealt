import { $, h, invoke, listen, toast, errorText, fileSize, mailFrame } from "./util.js";

// One message is open at a time; others wait in the sidebar.
let current = null;
const parked = [];
let account = null;
const outgoing = new Map(); // held or being sent, by outbox number
const early = new Map(); // results that arrived before send() returned
let afterSend = () => {};

const isEmpty = (d) =>
  !d.files.length && !d.touched && !d.html.replace(/<[^>]*>|&nbsp;|\s/g, "") && (d.mode !== "new" || !(d.to + d.subject + d.cc + d.bcc).trim());

function tellApp() {
  const writing = Boolean(current && !isEmpty(save())) || parked.length > 0;
  invoke("set_writing", { writing });
}

/** Copies the form into the open draft. */
function save() {
  for (const f of ["from", "to", "cc", "bcc", "subject"]) current[f] = $(f).value;
  current.html = $("editor").innerHTML;
  current.quote = $("quote").checked;
  return current;
}

function showFiles() {
  const chip = (name, size, remove) => h("li", {}, h("span", { class: "name", title: name }, name),
    h("span", { class: "quiet" }, fileSize(size)),
    h("button", { type: "button", class: "link", "aria-label": `Remove ${name}`, onclick: remove }, "Remove"));
  $("compose-files").replaceChildren(
    ...current.source_files.map((f) => chip(f.filename, f.size, () => {
      current.source_files = current.source_files.filter((x) => x !== f);
      showFiles();
    })),
    ...current.files.map((f) => chip(f.name, f.size, () => {
      current.files = current.files.filter((x) => x !== f);
      invoke("drop_files", { ids: [f.id] });
      showFiles();
    })));
}

function showParked() {
  $("parked").replaceChildren(...parked.map((d) =>
    h("button", { type: "button", title: "Continue writing", onclick: () => {
      parked.splice(parked.indexOf(d), 1);
      show(d);
    } }, `Draft: ${d.subject || "(no subject)"}`)));
  tellApp();
}

function showError(text) {
  $("compose-error").textContent = text ?? "";
  $("compose-error").hidden = !text;
}

function show(d, error) {
  if (current) park();
  current = d;
  $("from").replaceChildren(...account.send_as.map((a) =>
    h("option", { value: a.email }, a.name ? `${a.name} <${a.email}>` : a.email)));
  $("from-row").hidden = account.send_as.length < 2;
  for (const f of ["from", "to", "cc", "bcc", "subject"]) $(f).value = d[f];
  $("editor").innerHTML = d.html; // only ever what this editor produced
  $("quote").checked = d.quote;
  $("quote-row").hidden = d.mode === "new";
  $("quote-frame").replaceChildren();
  $("show-quote").hidden = false;
  $("compose-title").textContent = { new: "New message", reply: "Reply", reply_all: "Reply to all", forward: "Forward" }[d.mode];
  const showCc = Boolean(d.cc || d.bcc);
  for (const el of document.querySelectorAll(".cc")) el.hidden = !showCc;
  $("add-cc").hidden = showCc;
  $("send").disabled = false;
  showError(error);
  showFiles();
  $("compose").hidden = false;
  showParked();
  if (!d.to) $("to").focus();
  else {
    $("editor").focus();
    getSelection().collapse($("editor"), 0);
  }
}

function hide() {
  current = null;
  $("compose").hidden = true;
  $("quote-frame").replaceChildren();
}

function park() {
  const d = save();
  hide();
  if (!isEmpty(d)) parked.push(d);
  showParked();
}

function discard() {
  const d = save();
  hide();
  showParked();
  if (isEmpty(d)) return;
  const drop = setTimeout(() => invoke("drop_files", { ids: d.files.map((f) => f.id) }), 8000);
  toast("Message discarded", { seconds: 7, actions: { Undo: () => { clearTimeout(drop); show(d); } } });
}

export async function compose(mode = "new", source = null, preset = {}) {
  let start;
  try {
    start = await invoke("template", { mode, sourceId: source?.id ?? null });
  } catch (e) {
    toast(errorText(e));
    return;
  }
  show({
    mode, source_id: source?.id ?? null, bcc: "", html: "", quote: mode !== "new", files: [],
    source_files: mode === "forward" ? source.attachments.filter((a) => !a.inline) : [],
    ...start, ...preset,
  });
}

/** A mailto: link from a message. */
function mailto(link) {
  const url = new URL(link);
  const get = (name) => url.searchParams.get(name) ?? "";
  let to = url.pathname;
  try { to = decodeURIComponent(to); } catch { /* keep it as written */ }
  const body = h("div");
  get("body").split(/\r?\n/).forEach((line, i) => body.append(...(i ? [h("br")] : []), line));
  compose("new", null, { to: [to, get("to")].filter(Boolean).join(", "), cc: get("cc"), subject: get("subject"), html: body.innerHTML, touched: Boolean(to) });
}

async function send() {
  if (!current || $("send").disabled) return;
  const d = save();
  $("send").disabled = true;
  showError();
  let held;
  try {
    const { files, source_files, touched, ...draft } = d;
    held = await invoke("send", {
      draft: { ...draft, source_parts: source_files.map((f) => f.part_id) },
      files: files.map((f) => f.id),
    });
  } catch (e) {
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
      show(d);
    } else toast("Too late to undo: the message is on its way");
  } } });
  outgoing.set(held.id, { draft: d, close });
  if (early.has(held.id)) finished(early.get(held.id));
}

function finished(result) {
  const sent = outgoing.get(result.id);
  if (!sent) return early.set(result.id, result);
  early.delete(result.id);
  outgoing.delete(result.id);
  sent.close();
  if (result.error) {
    const text = errorText(result.error);
    toast(`Not sent. ${text}`, { seconds: 0, actions: { "Open message": () => show(sent.draft, text) } });
  } else {
    invoke("drop_files", { ids: sent.draft.files.map((f) => f.id) });
    toast("Message sent");
  }
  afterSend();
}

function keys(e) {
  if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) { e.preventDefault(); send(); }
  else if (e.key === "Escape") { e.preventDefault(); park(); }
}

export function setUpCompose(options) {
  afterSend = options.afterSend;
  listen("send-result", ({ payload }) => finished(payload));
  listen("mailto", ({ payload }) => account && mailto(payload));

  $("compose").addEventListener("submit", (e) => { e.preventDefault(); send(); });
  $("close-compose").addEventListener("click", discard);
  $("park").addEventListener("click", park);
  $("compose").addEventListener("input", tellApp);
  $("add-cc").addEventListener("click", () => {
    for (const el of document.querySelectorAll(".cc")) el.hidden = false;
    $("add-cc").hidden = true;
    $("cc").focus();
  });
  $("attach").addEventListener("click", async () => {
    const d = current;
    try {
      const files = await invoke("attach_files");
      d.files.push(...files);
      if (current === d) showFiles();
      tellApp();
    } catch (e) { showError(errorText(e)); }
  });
  $("show-quote").addEventListener("click", async () => {
    const d = current;
    const body = await invoke("quoted_body", { id: d.source_id, mode: d.mode }).catch((e) => showError(errorText(e)));
    if (!body || current !== d) return;
    $("show-quote").hidden = true;
    $("quote-frame").replaceChildren(h("div", { class: "mail" }, mailFrame(body.document, { onKey: keys })));
    $("editor").focus(); // the button that had the focus is gone
  });
  for (const b of document.querySelectorAll("[data-format]")) {
    b.addEventListener("mousedown", (e) => e.preventDefault()); // keep the selection
    b.addEventListener("click", () => { $("editor").focus(); document.execCommand(b.dataset.format); });
  }
  // Pasted and dropped content comes in as text, so no foreign HTML enters this page.
  const insert = (e, data) => {
    e.preventDefault();
    const text = data?.getData("text/plain");
    if (text) document.execCommand("insertText", false, text);
  };
  $("editor").addEventListener("paste", (e) => insert(e, e.clipboardData));
  $("editor").addEventListener("drop", (e) => insert(e, e.dataTransfer));
  $("compose").addEventListener("keydown", keys);
}

export function setComposeAccount(a) {
  account = a;
  if (a) return;
  if (current) hide();
  parked.length = 0;
  showParked();
}
