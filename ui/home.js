// The home screen: mail grouped by what it needs from the user.
import { h, icon, shortDate, avatar } from "./util.js";

export const PLACES = {
  person: ["From people", "person"], bill: ["Bills and receipts", "bill"], news: ["Newsletters and lists", "news"], update: ["Updates and alerts", "bell"],
};
const unfolded = new Set();

const ago = new Intl.RelativeTimeFormat(undefined, { numeric: "auto" });
function since(ms) {
  const minutes = Math.round((ms - Date.now()) / 60000);
  if (minutes > -60) return ago.format(minutes, "minute");
  return minutes > -60 * 24 ? ago.format(Math.round(minutes / 60), "hour") : ago.format(Math.round(minutes / 60 / 24), "day");
}

/** Who a card is about: the last sender, or the people being waited for. */
const about = (t) => t.place === "waiting" ? t.recipients.join(", ") : t.sender?.name ?? "(unknown sender)";

function card(t, use) {
  const waiting = t.place === "waiting";
  const el = h("li", { class: ["card-row", t.unread && "unread", ...use.marks(t)].filter(Boolean).join(" "), "data-id": t.id, onclick: () => use.open(t) },
    avatar(about(t), waiting ? about(t) : t.sender?.email),
    h("div", { class: "text" },
      h("div", { class: "line" }, h("span", { class: "who" }, about(t)), h("span", { class: "date" }, waiting ? since(t.date_ms) : shortDate(t.date_ms))),
      h("div", { class: "ask" }, t.ask ?? t.snippet),
      h("div", { class: "line" }, h("span", { class: "subject" }, t.subject || "(no subject)"), use.tags(t)),
      use.quick(t)),
    h("button", { type: "button", class: "answer", onclick: (e) => { e.stopPropagation(); use.reply(t); } }, waiting ? "Follow up" : "Reply"));
  return el;
}

function group(place, list, use) {
  const [name, picture] = PLACES[place];
  const show = unfolded.has(place);
  const unread = list.filter((t) => t.unread).length;
  const names = [...new Set(list.map(about))];
  const clearable = place === "person" ? [] : list.filter((t) => !t.starred && t.in_inbox);
  return h("li", { class: "group" },
    h("div", { class: "group-head" },
      h("button", { type: "button", class: "fold", "aria-expanded": String(show), onclick: () => { if (!unfolded.delete(place)) unfolded.add(place); use.redraw(); } },
        icon(picture),
        h("span", { class: "text" }, h("span", {}, h("b", {}, name), h("span", { class: "quiet" }, ` ${list.length}${unread ? ` · ${unread} unread` : ""}`)),
          show ? null : h("span", { class: "quiet names" }, names.slice(0, 4).join(", ") + (names.length > 4 ? "…" : "")))),
      clearable.length ? h("button", { type: "button", title: "Archive these. Starred mail stays.", onclick: () => use.archive(clearable.map((t) => t.id)) }, "Archive all") : null),
    show ? h("ul", {}, ...list.map(use.row)) : null);
}

const heading = (text) => h("li", { class: "heading" }, h("h2", {}, text));

/** Returns the list's contents. */
export function drawHome(threads, more, use) {
  const at = (place) => threads.filter((t) => t.place === place);
  const [reply, waiting] = [at("reply"), at("waiting")];
  const people = new Set(reply.map((t) => t.sender?.email.toLowerCase())).size;
  const groups = Object.keys(PLACES).map((p) => [p, at(p)]).filter(([, list]) => list.length);
  return [
    heading(!reply.length ? "Nobody is waiting for you" : people === 1 ? "Reply to 1 person" : `Reply to ${people} people`),
    ...reply.map((t) => card(t, use)),
    ...(waiting.length ? [heading(waiting.length === 1 ? "Waiting for 1 answer" : `Waiting for ${waiting.length} answers`), ...waiting.map((t) => card(t, use))] : []),
    ...(groups.length ? [heading("Everything else"), ...groups.map(([p, list]) => group(p, list, use))] : []),
    more ? h("li", { class: "quiet end" }, "Sorted from the newest 50 conversations in your inbox. ",
      h("button", { type: "button", class: "link", onclick: use.inbox }, "See the whole inbox")) : null,
  ].filter(Boolean);
}

/** Opens the group a conversation is in, so that it can be seen. */
export const unfold = (place) => unfolded.add(place);
