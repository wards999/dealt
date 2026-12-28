// The home screen: mail grouped by what it needs from the user.
import { h, icon, unreadMark, shortDate, avatar, colorOf } from "./util.js";

export const PLACES = {
  person: ["From people", "person"], bill: ["Bills and receipts", "bill"], news: ["Newsletters and lists", "news"], update: ["Updates and alerts", "bell"],
};
const unfolded = new Set();
const NEW_SHOWN = 6;
let allNew = false;

const ago = new Intl.RelativeTimeFormat(undefined, { numeric: "auto" });
function since(ms) {
  const minutes = Math.round((ms - Date.now()) / 60000);
  if (minutes > -60) return ago.format(minutes, "minute");
  return minutes > -60 * 24 ? ago.format(Math.round(minutes / 60), "hour") : ago.format(Math.round(minutes / 60 / 24), "day");
}

/** Who a tile is about: the last sender, or the people being waited for. */
function about(t) {
  if (t.place === "waiting") return t.recipients.join(", ");
  if (t.sender) return t.sender.name;
  // Nobody else wrote here: the user did, to others or to themselves.
  if (t.person) return `To: ${t.recipients.join(", ")}`;
  return t.senders.at(-1)?.email ? "Me" : "(unknown sender)";
}
/** The picture and color belong to the other person, or to the user in mail to themselves. */
function face(t) {
  const own = !t.sender && t.senders.at(-1);
  return t.person ? [about(t).replace(/^To: /, ""), t.person] : own?.email ? [own.name, own.email] : [about(t), about(t)];
}

function tile(t, use, size) {
  const waiting = t.place === "waiting";
  const el = h("li", { class: ["tile", t.place, size, t.unread && "unread", ...use.marks(t)].filter(Boolean).join(" "), "data-id": t.id, onclick: () => use.open(t) },
    h("div", { class: "top" }, avatar(...face(t)), h("span", { class: "who" }, unreadMark(t), about(t)),
      h("span", { class: "date" }, waiting ? since(t.date_ms) : shortDate(t.date_ms))),
    h("div", { class: "ask" }, t.ask ?? t.snippet),
    h("div", { class: "foot" }, h("span", { class: "subject" }, t.subject || "(no subject)"), use.tags(t),
      h("button", { type: "button", class: "answer", onclick: (e) => { e.stopPropagation(); use.reply(t); } }, waiting ? "Follow up" : "Reply")),
    use.quick(t));
  el.style.setProperty("--c", colorOf(face(t)[1]));
  return el;
}

/** Mail in the new part, which stays there for a while once it is read. */
function newTile(t, use, size) {
  const el = t.place === "reply" ? tile(t, use, size) : plainTile(t, use);
  if (!t.unread) {
    el.classList.add("seen");
    el.querySelector(".date").before(h("span", { class: "seen-mark" }, icon("read"), "Read"));
  }
  return el;
}

/** New mail that asks for nothing. */
function plainTile(t, use) {
  const el = h("li", { class: ["tile", "fresh", t.unread && "unread", ...use.marks(t)].filter(Boolean).join(" "), "data-id": t.id, onclick: () => use.open(t) },
    h("div", { class: "top" }, avatar(...face(t)), h("span", { class: "who" }, unreadMark(t), about(t)), h("span", { class: "date" }, shortDate(t.date_ms))),
    h("div", { class: "ask" }, t.subject || "(no subject)"),
    h("div", { class: "foot" }, h("span", { class: "subject" }, t.snippet), use.tags(t)), use.quick(t));
  el.style.setProperty("--c", colorOf(face(t)[1]));
  return el;
}

function group(place, list, use) {
  const [name, picture] = PLACES[place];
  const show = unfolded.has(place);
  const faces = [...new Map(list.map((t) => [t.person, t])).values()];
  const clearable = place === "person" ? [] : list.filter((t) => !t.starred && t.in_inbox);
  return h("li", { class: show ? "group unfolded" : "group" },
    h("button", { type: "button", class: "fold", "aria-expanded": String(show), onclick: () => { if (!unfolded.delete(place)) unfolded.add(place); use.redraw(); } },
      h("span", { class: "n" }, String(list.length)), h("span", { class: "name" }, icon(picture), name)),
    h("span", { class: "faces" }, ...faces.slice(0, 3).map((t) => avatar(...face(t)))),
    h("span", { class: "clear" }, h("button", { type: "button", onclick: () => use.work(name, list) }, "Work through"),
      clearable.length ? h("button", { type: "button", title: "Archive these. Starred mail stays.", onclick: () => use.archive(clearable.map((t) => t.id)) }, "Archive all") : null),
    show ? h("ul", {}, ...list.map(use.row)) : null);
}

const heading = (text) => h("li", { class: "heading" }, h("h2", {}, text));

const arrivals = (threads, fresh) => threads.filter(fresh).sort((a, b) => (b.place === "reply") - (a.place === "reply") || b.date_ms - a.date_ms);

/** The part of the home screen a conversation is in, as shown there. */
export function partOf(t, threads, fresh) {
  const arrived = arrivals(threads, fresh);
  return arrived.includes(t) ? arrived : threads.filter((x) => x.place === t.place && !arrived.includes(x));
}

/** Returns the list's contents. */
export function drawHome(threads, more, use) {
  const arrived = arrivals(threads, use.fresh);
  // The open one is always among those shown.
  const shown = Math.max(NEW_SHOWN, arrived.findIndex(use.isOpen) + 1);
  const at = (place) => threads.filter((t) => t.place === place && !arrived.includes(t));
  const [reply, waiting] = [at("reply"), at("waiting")];
  const people = new Set(reply.map((t) => t.sender?.email.toLowerCase())).size;
  const groups = Object.keys(PLACES).map((p) => [p, at(p)]).filter(([, list]) => list.length);
  const sized = (list) => list.length === 1 ? "only" : list.length > 2 && "many";
  const seen = threads.filter((t) => t.unread && t.in_inbox).length;
  const unread = more ? Math.max(seen, use.counts.unread) : seen;
  const all = [
    heading(unread ? `${unread} new ${unread === 1 ? "mail" : "mails"}` : "Nothing new"),
    h("li", { class: "starts" },
      unread ? h("button", { type: "button", class: "primary", onclick: use.workNew }, "Go through the new ones") : null,
      use.counts.total ? h("button", { type: "button", class: unread ? null : "primary", onclick: use.workInbox }, `Work through the whole inbox · ${use.counts.total}`) : null),
    ...arrived.slice(0, allNew ? undefined : shown).map((t) => newTile(t, use, sized(arrived))),
    arrived.length > (allNew ? NEW_SHOWN : shown) ? h("li", { class: "end" }, h("button", { type: "button", onclick: () => { allNew = !allNew; use.redraw(); } }, allNew ? "Show fewer" : `Show ${arrived.length - shown} more`)) : null,
    ...(reply.length ? [heading(people === 1 ? "Reply to 1 person" : `Reply to ${people} people`)] : []),
    ...reply.map((t) => tile(t, use, sized(reply))),
    ...(waiting.length ? [heading(waiting.length === 1 ? "Waiting for 1 answer" : `Waiting for ${waiting.length} answers`), ...waiting.map((t) => tile(t, use, sized(waiting)))] : []),
    ...(groups.length ? [heading("Everything else"), ...groups.map(([p, list]) => group(p, list, use))] : []),
    more ? h("li", { class: "quiet end" }, "Sorted from the newest 50 conversations in your inbox. ",
      h("button", { type: "button", class: "link", onclick: use.inbox }, "See the whole inbox")) : null,
  ].filter(Boolean);
  all.forEach((el, i) => el.style.setProperty("--i", i));
  return all;
}

/** Opens the group a conversation is in, so that it can be seen. */
export const unfold = (place) => unfolded.add(place);
