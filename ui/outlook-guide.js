// Leads through registering the app with Microsoft, one step at a time. The user
// does every step on Microsoft's own pages; this only says what to press there.
import { h, invoke } from "./util.js";

let step = 0;
let id = null; // the application ID as typed, until it is known to work
let folders = null; // what the check found

const button = (label, run, extra = {}) => h("button", { type: "button", onclick: run, ...extra }, label);
/** The ID in what was pasted, which may have more around it. */
const idIn = (text) => text.match(/(?<![0-9a-f-])[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}(?![0-9a-f-])/i)?.[0];

/**
 * `use` has the saved ID, whether the browser is `waiting`, whether the last
 * check `failed`, and `redraw`, `check(id)`, `cancel` and `problem(error)`.
 */
export function outlookGuide(use) {
  id ??= use.saved ?? "";
  if (use.saved && !folders && step === 0 && !use.failed) folders = [];
  if (folders) return [finished(use)];
  const go = (to) => { step = to; use.redraw(); };
  const open = (page) => invoke("open_page", { page }).catch(use.problem);
  const next = (label = "Done, next step") => button(label, () => go(step + 1), { class: "primary" });
  const path = (...names) => h("span", { class: "path" }, ...names.flatMap((n, i) => [i ? " → " : null, h("b", {}, n)]));

  const steps = [
    ["Get a free Azure account", () => [
      h("p", {}, "Microsoft only lets people with an Azure account register an app. Sign in there with the Outlook address whose mail you want."),
      h("ul", {}, h("li", {}, "It asks for a phone number and probably a card. That is an identity check."),
        h("li", {}, "Choose the free account. ", h("b", {}, "Do not choose pay-as-you-go"), ", now or when the 30 days end."),
        h("li", {}, "Registering an app costs nothing.")),
      h("div", { class: "options" }, button("Open the Azure page", () => open("azure")), next("I have an account")),
    ]],
    ["Register the app", () => [
      h("ol", {}, h("li", {}, "Open the page and sign in with the same address."),
        h("li", {}, "Go to ", path("Entra ID", "App registrations", "New registration"), "."),
        h("li", {}, "As the name, use ", copyable("My mail app"), " or anything you like."),
        h("li", {}, "Under ", h("b", {}, "Supported account types"), " choose ", h("b", {}, "Personal accounts only"), ". It may be called “Personal Microsoft accounts”."),
        h("li", {}, "Leave the redirect address empty and press ", h("b", {}, "Register"), ".")),
      h("div", { class: "options" }, button("Open the registration page", () => open("entra")), next()),
    ]],
    ["Copy the ID here", () => {
      const said = h("p", { role: "status" });
      const on = h("button", { class: "primary" }, "Next step");
      const field = h("input", { type: "text", value: id, placeholder: "Paste the ID", "aria-label": "Application ID", autocomplete: "off", spellcheck: "false", oninput: () => {
        // Without what was copied along with it.
        id = field.value = idIn(field.value) ?? field.value;
        judge();
      } });
      const judge = () => {
        const good = idIn(field.value);
        on.disabled = !good;
        said.className = good || !field.value.trim() ? "said" : "error";
        said.textContent = good ? "That looks like an ID." : field.value.trim() ? "That is not a whole ID. It looks like 12345678-1234-1234-1234-123456789abc" : "";
      };
      judge();
      return [
        h("p", {}, "After registering you see an ", h("b", {}, "Overview"), " page. Copy the ", h("b", {}, "Application (client) ID"), ". It is not a password."),
        h("p", { class: "quiet" }, "Beside it are an Object ID and a Directory (tenant) ID. They look the same, but do not work here."),
        h("form", { class: "options", onsubmit: (e) => { e.preventDefault(); if (idIn(id)) { id = idIn(id); go(3); } } }, field, on), said,
      ];
    }],
    ["Allow signing in from this computer", () => [
      h("ol", {}, h("li", {}, "In the same registration, go to ", path("Manage", "Authentication", "Add Redirect URI"), ". It may be called “Add a platform”."),
        h("li", {}, "Choose ", h("b", {}, "Mobile and desktop applications"), "."),
        h("li", {}, "Under ", h("b", {}, "Custom redirect URIs"), " put exactly ", copyable("http://localhost"), "."),
        h("li", {}, "Press ", h("b", {}, "Configure"), ".")),
      h("p", { class: "quiet" }, "Skip “Certificates & secrets”: this app needs no secret."),
      h("div", { class: "options" }, button("Open the registration page", () => open("entra")), next()),
    ]],
    ["Check that it works", () => use.waiting ? [
      h("p", { role: "status" }, "Your browser is open. Sign in with your Outlook address and accept, then come back here."),
      h("div", { class: "options" }, button("Cancel", use.cancel)), trouble(),
    ] : [
      h("p", {}, "Your browser opens for signing in with Microsoft. The app then asks for the names of your folders, and nothing else. It cannot change or send anything."),
      h("div", { class: "options" }, idIn(id) ? button("Sign in and check", () => use.check(idIn(id)), { class: "primary" }) : button("Fill in the ID first", () => go(2))),
      use.failed ? trouble() : null,
    ]],
  ];

  /** Most of what goes wrong is shown only by Microsoft's page in the browser. */
  function trouble() {
    const back = (label, to) => button(label, async () => { if (use.waiting) await use.cancel(); go(to); }, { class: "link" });
    const line = (sign, ...what) => h("li", {}, h("b", {}, sign), " ", ...what);
    return h("details", { open: use.failed ? "" : null }, h("summary", {}, "What if the browser shows an error?"), h("ul", {},
      line("About a redirect address (“redirect_uri”):", "it must be exactly http://localhost, as a mobile and desktop address. ", back("Step 4", 3)),
      line("The app was not found, or is not for personal accounts:", "check that you copied the application ID, and chose personal accounts only. A new registration can need a few minutes. ", back("Step 3", 2)),
      line("“Public client” or “client_secret”:", "the address was added as a website. Remove it and add it as mobile and desktop. If that does not help, turn on “Allow public client flows” under Authentication. ", back("Step 4", 3)),
      line("Anything else:", "copy the text that starts with AADSTS and ask Claude about it.")));
  }

  return [
    h("p", { class: "quiet" }, "This takes 10 to 15 minutes, once. It prepares the connection: showing Outlook mail in the app is still to be built, and follows when the check works."),
    h("ol", { class: "guide" }, ...steps.map(([name, content], i) => h("li", { class: i < step ? "past" : null, "aria-current": i === step ? "step" : null },
      button(name, () => go(i), { class: "name", disabled: use.waiting ? "" : null }), i === step ? h("div", { class: "what" }, ...content().filter(Boolean)) : null))),
  ];
}

function finished(use) {
  return h("div", { class: "what" },
    h("p", { class: "said", role: "status" }, h("b", {}, "The connection to Outlook works.")),
    folders.length ? h("p", {}, `Your folders: ${folders.join(", ")}.`) : null,
    h("p", {}, "Tell Claude that it works. The next thing to build is showing your Outlook mail here. You will then sign in once more, because reading and sending need more permissions than this check."),
    h("div", { class: "options" }, button("Check again", () => { folders = null; step = 4; use.restart(); }), button("Start the guide again", () => { folders = null; step = 0; id = ""; use.restart(); })));
}

export const guideWorked = (list) => { folders = list; };

function copyable(text) {
  const copy = button("Copy", async () => {
    try {
      await navigator.clipboard.writeText(text);
      copy.textContent = "Copied";
    } catch (e) { copy.textContent = "Select it and press Ctrl+C"; }
    setTimeout(() => { copy.textContent = "Copy"; }, 2500);
  }, { "aria-label": `Copy ${text}` });
  return h("span", { class: "copyable" }, h("code", {}, text), copy);
}
