// Seven days of mail, side by side.
import { h, icon, avatar, colorOf, fullDate } from "./util.js";

const DAYS = 7;
const SHOWN = 8; // Each one more costs a request per day; Gmail limits those.
const AT_ONCE = 3;

const midnight = (d) => new Date(d.getFullYear(), d.getMonth(), d.getDate());
const plus = (d, days) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + days);
const keyOf = (d) => `${d.getFullYear()}-${d.getMonth() + 1}-${d.getDate()}`;

/**
 * `box` is the mailbox shown; null is all of them. `last` is the newest day shown; null is today, also after midnight. `days`: by
 * day, the IDs shown, how many there are, and whether even that is not all.
 */
export const calendar = { last: null, box: null, scope: "all", days: new Map(), loading: false, note: "" };

export const showToday = () => { calendar.last = null; };
/** Goes `by` weeks; not past today. */
export function turnWeek(by) {
  const today = midnight(new Date());
  const last = plus(calendar.last ?? today, by * DAYS);
  calendar.last = last < today ? last : null;
}

/** The mail of one day. In seconds, because Gmail takes a plain date to be one in California. */
export function searchFor(day) {
  const [from, to] = [day, plus(day, 1)].map((d) => d.getTime() / 1000);
  return `after:${from - 1} before:${to} ${calendar.scope === "inbox" ? "in:inbox" : "-in:sent -in:drafts -in:chats"}`;
}

function daysShown() {
  const last = calendar.last ?? midnight(new Date());
  return Array.from({ length: DAYS }, (_, i) => plus(last, i - DAYS + 1));
}

const busy = (e) => e?.kind === "api" && /rate|quota|too many/i.test(e.message);

/**
 * Fills the days, newest first, or only today. `use.alive()` turns false
 * when something else is shown; `use.got(threads)` takes what arrived.
 */
export async function loadDays(use, onlyToday = false) {
  const today = midnight(new Date());
  const queue = daysShown().filter((d) => !onlyToday || +d === +today).reverse();
  calendar.loading = !onlyToday;
  if (!onlyToday) calendar.note = "";
  let failure = null;
  let waiting = 0; // days that were asked to come back later
  const work = async () => {
    for (let day; !failure && use.alive() && (day = queue.shift());) {
      for (let tries = 0; ; tries++) {
        try {
          const found = await use.peek(searchFor(day), SHOWN);
          if (!use.alive()) return;
          calendar.days.set(keyOf(day), { ids: found.threads.map((t) => t.id), total: found.total, more: found.more });
          if (!waiting) calendar.note = "";
          use.got(found.threads);
          break;
        } catch (e) {
          if (!use.alive()) return;
          if (!busy(e) || tries === 5) { failure ??= e; return; }
          calendar.note = "Only so much can be loaded per minute. The rest follows shortly…";
          use.got([]);
          waiting++;
          await new Promise((done) => setTimeout(done, 15000));
          waiting--;
          if (!use.alive()) return;
        }
      }
    }
  };
  await Promise.all(Array.from({ length: AT_ONCE }, work));
  if (!use.alive()) return;
  calendar.loading = false;
  if (failure) throw failure;
}

/** The conversations shown on the same day as this one, and whether it is on any day shown. */
export const sameDay = (id) => [...calendar.days.values()].find((d) => d.ids.includes(id))?.ids ?? [];
export const onSomeDay = (id) => [...calendar.days.values()].some((d) => d.ids.includes(id));

const span = new Intl.DateTimeFormat(undefined, { day: "numeric", month: "long" });
const weekday = new Intl.DateTimeFormat(undefined, { weekday: "short" });
export const dayName = new Intl.DateTimeFormat(undefined, { weekday: "long", day: "numeric", month: "long" });

function chip(t, use) {
  const { name, key } = use.person(t);
  const picture = avatar(name, key);
  if (use.service(t)) picture.append(h("span", { class: "service" }, use.service(t)[0]));
  const el = h("li", { class: ["chip", t.unread && "unread", ...use.marks(t)].filter(Boolean).join(" "), "data-id": t.id,
    title: `${name}: ${t.subject || "(no subject)"}\n${fullDate(t.date_ms)}${use.service(t) ? `\n${use.service(t)}` : ""}${t.unread ? "\nUnread" : ""}`, onclick: () => use.open(t) },
  picture, h("span", { class: "text" }, h("span", { class: "from" }, name), h("span", {}, t.subject || "(no subject)")));
  el.style.setProperty("--c", colorOf(key));
  return el;
}

/** Returns the list's contents. */
export function drawCalendar(use) {
  const today = midnight(new Date());
  const days = daysShown();
  const turn = (name, picture, by) => h("button", { type: "button", class: "turn", title: `${name} (${by < 0 ? "←" : "→"})`, "aria-label": name, disabled: by > 0 && !calendar.last,
    onclick: () => { turnWeek(by); use.reload(); } }, icon(picture));
  const scope = (id, name) => h("button", { type: "button", "aria-pressed": String(calendar.scope === id), onclick: () => { calendar.scope = id; use.reload(); } }, name);
  const box = (i, name) => h("button", { type: "button", "aria-pressed": String(calendar.box === i), onclick: () => { calendar.box = i; use.reload(); } }, name);
  const column = (d) => {
    const found = calendar.days.get(keyOf(d));
    const list = (found?.ids ?? []).map(use.row).filter(Boolean);
    // Without what was just deleted or moved from here.
    const total = found ? found.total - (found.ids.length - list.length) : 0;
    const rest = total - list.length;
    const count = `${total}${found?.more ? " or more" : ""} ${total === 1 ? "mail" : "mails"}`;
    const show = () => use.day(d);
    return h("li", { class: ["day", +d === +today && "today", !found && "coming"].filter(Boolean).join(" ") },
      h("button", { type: "button", class: "date", disabled: !total, "aria-label": `${dayName.format(d)}, ${found ? count : "loading"}`, title: total ? `Show ${count}` : null, onclick: show },
        h("span", {}, weekday.format(d)), h("b", {}, String(d.getDate()))),
      h("ul", {}, ...list.map((t) => chip(t, use))),
      rest > 0 ? h("button", { type: "button", class: "rest", title: `Show ${count}`, onclick: show }, `+${rest}${found.more ? " or more" : ""}`) : null);
  };
  return [
    h("li", { class: "span" }, h("h2", {}, calendar.last ? span.formatRange(days[0], days.at(-1)) : "Last 7 days"),
      use.services.length ? h("div", { class: "scope", role: "group", "aria-label": "Which mailbox" }, box(null, use.services.length > 2 ? "All" : "Both"), ...use.services.map((name, i) => box(i, name))) : null,
      h("div", { class: "scope", role: "group", "aria-label": "Which mail" }, scope("all", "All mail"), scope("inbox", "Inbox")),
      h("div", { class: "turns" }, turn("Previous 7 days", "previous", -1),
        h("button", { type: "button", title: "Today (t)", disabled: !calendar.last, onclick: () => { showToday(); use.reload(); } }, "Today"), turn("Next 7 days", "next", 1))),
    ...days.map(column),
  ];
}
