// The Accounts part of Settings: which mailboxes there are, and adding, leaving
// and ordering them.
import { outlookGuide, guideWorked } from "./outlook-guide.js";
import { h, invoke, avatar, errorText } from "./util.js";

let use = {}; // from main.js: added, signedOut, mayLeave
let place = null; // where it is drawn
let status = null;
let adding = null; // "Gmail" or "Outlook" while its steps are shown
let leaving = null; // the address "Sign out" was pressed for
let waiting = false; // for the browser
let note = null; // { text, bad }

export const setUpAccounts = (functions) => { use = functions; };

/** The section, to be put in Settings. */
export function accountsSection() {
  place = h("section", { role: "group", "aria-label": "Accounts", class: "accounts" });
  if (!waiting) adding = note = null;
  leaving = null;
  load();
  return place;
}

async function load() {
  try { status = await invoke("status"); } catch (e) { note = { text: errorText(e), bad: true }; }
  draw();
}

const button = (label, run, extra = {}) => h("button", { type: "button", onclick: run, ...extra }, label);

/** Runs something that takes a while, and says how it went. */
async function run(work) {
  note = null;
  try { await work(); } catch (e) { note = { text: errorText(e), bad: true }; }
  waiting = false;
  await load();
}

/** The user signs in in the browser; this only waits. */
const browser = (work) => run(async () => { waiting = true; draw(); await work(); });

const signIn = (email = null) => browser(async () => {
  const before = status;
  const now = await invoke("sign_in", { email });
  adding = null;
  use.added(now);
  const known = (a) => before?.accounts.some((b) => b.email === a.email && !b.ended && !b.sample);
  const fresh = now.accounts.find((a) => !known(a));
  note = { text: fresh ? `${fresh.email} is connected.` : "Connected." };
});

const signOut = (email) => run(async () => {
  leaving = null;
  if (!await use.mayLeave()) return;
  const warning = await invoke("sign_out", { email });
  await use.signedOut(warning);
  note = { text: warning ?? `Signed out of ${email}.` };
});

const checkOutlook = (id) => browser(async () => {
  const folders = await invoke("check_outlook", { id });
  guideWorked(folders);
});

function card(a) {
  const problem = a.ended ? "The sign-in has ended" : a.error ? errorText(a.error) : null;
  const again = a.ended || a.error?.kind === "signed_out";
  const many = status.accounts.length + status.closed.length > 1;
  const first = status.first?.toLowerCase() === a.email.toLowerCase();
  if (leaving === a.email) {
    return h("li", {}, h("p", {}, h("b", {}, `Sign out of ${a.email}?`), " ", a.sample ? "It is only a sample." : "Your mail stays in Gmail. Drafts are saved first."),
      h("div", { class: "options" }, button("Stay", () => { leaving = null; draw(); }, { class: "stay" }), button("Sign out", () => signOut(a.email), { class: "primary" })));
  }
  return h("li", {}, avatar(a.email.split("@")[0].replace(/[._-]+/g, " "), a.email), h("div", { class: "who" }, h("b", {}, a.email),
    h("span", { class: problem ? "error" : "quiet" }, [a.service ?? "Gmail", problem ?? (a.sample ? "Sample" : "Connected")].join(" · "))),
    h("div", { class: "options" },
      problem && (again ? button("Sign in again", () => signIn(a.email), { class: "primary", disabled: waiting ? "" : null })
        : button("Try again", () => run(async () => use.added(await invoke("reopen", { email: a.email }))))),
      many && button(first ? "Opens first" : "Open first", () => run(() => invoke("open_first", { email: a.email })), { "aria-pressed": String(first), title: "Show this mailbox when the app starts" }),
      button("Sign out", () => { leaving = a.email; draw(); place.querySelector(".stay").focus(); }, { "aria-label": `Sign out of ${a.email}`, disabled: waiting ? "" : null })));
}

const chooseClient = () => run(async () => { await invoke("choose_client_file"); });

function gmailSteps() {
  const more = status.accounts.some((a) => a.service === "Gmail" && !a.sample) || status.closed.length;
  return [
    h("p", {}, status.has_client ? "Your browser opens and you sign in with Google there. The app never sees your password."
      : "First choose the client file you made at Google. The README explains how. It is kept in the system keychain."),
    status.has_client && more ? h("p", { class: "quiet" }, "A “Personal” client file works only for the Gmail account it was made with. For another account, choose that account's own file first.") : null,
    h("div", { class: "options" },
      status.has_client && button("Sign in with Google", () => signIn(), { class: "primary" }),
      button(status.has_client ? "Choose another file…" : "Choose client file…", chooseClient, { class: status.has_client ? null : "primary" })),
  ];
}

let restarted = false; // the saved ID is not to be used any more
const outlookSteps = () => outlookGuide({
  saved: restarted ? null : status.outlook_id, waiting, failed: note?.bad, redraw: () => { note = null; draw(); focusStep(); }, check: checkOutlook,
  cancel: () => invoke("cancel_sign_in"), problem: (e) => { note = { text: errorText(e), bad: true }; draw(); },
  restart: () => { restarted = true; note = null; draw(); focusStep(); },
});

/** The step may be out of sight, and the button pressed is gone. */
function focusStep() {
  place.querySelector(".guide [aria-current]")?.scrollIntoView({ block: "nearest" });
  const now = place.querySelector(".what");
  (now?.querySelector("input") ?? now?.querySelector("button"))?.focus({ preventScroll: true });
}

function draw() {
  if (!place) return;
  const mailboxes = status ? [...status.accounts, ...status.closed] : [];
  const add = (service) => button(`Add ${service}`, () => { adding = adding === service ? null : service; note = null; draw(); }, { disabled: waiting ? "" : null, "aria-expanded": String(adding === service) });
  place.replaceChildren(...[
    h("h3", {}, "Accounts"),
    h("ul", {}, ...mailboxes.map(card)),
    note && h("p", { class: note.bad ? "error" : "said", role: note.bad ? "alert" : "status" }, note.text),
    waiting && adding !== "Outlook" ? h("div", { class: "steps" }, h("p", { role: "status" }, "Finish signing in in your browser, then come back here."), button("Cancel", () => invoke("cancel_sign_in")))
      : status && h("div", { class: "options" }, add("Gmail"), add("Outlook")),
    (!waiting || adding === "Outlook") && adding && h("div", { class: "steps" }, ...(adding === "Gmail" ? gmailSteps() : outlookSteps())),
  ].filter(Boolean));
}
