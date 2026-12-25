// The Safe senders part of Settings: whose pictures always show.
import { h, invoke, avatar, errorText } from "./util.js";

/** The section, to be put in Settings. */
export function sendersSection() {
  const place = h("section", { role: "group", "aria-label": "Safe senders", class: "senders" });
  load(place);
  return place;
}

async function load(place, problem = null) {
  let list = [];
  try { list = await invoke("safe_senders"); } catch (e) { problem ??= e; }
  place.replaceChildren(...[
    h("h3", {}, "Safe senders"),
    h("p", { class: "quiet" }, list.length ? "Pictures from these senders always show. Hidden trackers are still left out, and so are pictures in mail that may only pretend to be from them."
      : "Nobody yet. When a mail has blocked pictures, press “Always show from this sender” to add its sender."),
    problem && h("p", { class: "error", role: "alert" }, errorText(problem)),
    list.length && h("ul", {}, ...list.map((email) => h("li", {}, avatar(email.split("@")[0].replace(/[._-]+/g, " "), email), h("span", { class: "who" }, email),
      h("button", { type: "button", "aria-label": `Remove ${email}`, onclick: () => remove(place, email) }, "Remove")))),
  ].filter(Boolean));
}

async function remove(place, email) {
  let problem = null;
  try {
    await invoke("sender_images", { email, always: false });
    // A mail on screen still shows them.
    for (const p of document.querySelectorAll(".pictures")) if (p.dataset.sender === email) p.dispatchEvent(new Event("removed"));
  } catch (e) { problem = e; }
  await load(place, problem);
  (place.querySelector("button") ?? document.querySelector("#settings header button")).focus();
}
