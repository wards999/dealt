// Working through a pile of mail: one conversation at a time, and whatever is
// decided about it brings up the next.
import { $, h, icon, avatar, shortDate, colorOf } from "./util.js";
import { still, placeOf, flyIn, flyOut, shift, bump, heading } from "./fly.js";

const CHIPS = 9; // one for each number key
const BESIDE = 8; // shown at each side
const AHEAD = 10; // fewer than this left: get another page

let use = null; // what the page can do, see setUpWork
let work = null;

export const setUpWork = (page) => { use = page; };
export const working = () => !!work;

/**
 * `ids` are conversations in the current list. `takes` tells whether one that
 * turns up later belongs to the pile. With `paged`, the list's further pages are
 * part of it, and `total` is the size of the whole if that is known. `leave` runs
 * when the user stops.
 */
export function startWork({ name, ids, total = null, paged = false, takes = () => false, leave }) {
  const known = use.threads();
  work = {
    name, total, paged, takes, leave, queue: [...ids], seen: new Set(known.map((t) => t.id)), newest: Math.max(0, ...known.map((t) => t.date_ms)),
    now: null, moved: 0, history: [], arrived: new Set(), counts: { archive: 0, trash: 0, keep: 0, move_to_inbox: 0, move: 0 }, labelled: new Set(), unread: new Set(), shown: new Map(), elsewhere: new Set(), turn: 0, dates: new Map(known.map((t) => [t.id, t.date_ms])),
    last: new Map(known.map((t) => [t.id, t.last_message_id])),
    chips: [], chipsOf: new Map(), tagged: new Set(), known: [], ahead: null, busy: false,
  };
  $("app").classList.add("working");
  work.known = known;
  next();
}

/** What other mail programs leave behind when they use Gmail. */
const LEFTOVER = /^(\[(gmail|google mail|imap)\]|\$)/i;

/** The labels put on last, then those most used in this mail, then the others by name. */
function usual(threads) {
  const [all, used] = [use.labels(), use.usedLabels()];
  const count = (l) => threads.filter((t) => t.labels.includes(l.id)).length;
  const last = (l) => used.includes(l.id) ? used.indexOf(l.id) : Infinity;
  return all.map((l) => ({ id: l.id, last: last(l), count: count(l), leftover: LEFTOVER.test(l.name) }))
    .filter((l) => l.last < Infinity || !l.leftover)
    .sort((a, b) => a.last === b.last ? b.count - a.count : a.last - b.last).slice(0, CHIPS).map((l) => l.id);
}

/** Gives a label its own button once it is used. The others keep their number. */
function giveButton(id) {
  const { chips, tagged } = work;
  tagged.add(id);
  if (chips.includes(id)) return;
  const spare = chips.findLastIndex((c) => !tagged.has(c));
  if (chips.length < CHIPS) chips.push(id);
  else chips[spare === -1 ? CHIPS - 1 : spare] = id;
}

/** Ends it without going anywhere. */
export function dropWork() {
  work = null;
  $("app").classList.remove("working");
}

export function stopWork() {
  const { leave } = work;
  dropWork();
  leave();
}

/** Called when the list has changed: adds what belongs to the pile. After a refresh, `end` is the date the list now goes back to. */
export function workChanged(end = null) {
  if (!work) return;
  const w = work;
  for (const t of use.threads()) w.dates.set(t.id, t.date_ms);
  // Read mail leaves a list of unread mail, but not while it is being dealt with.
  const gone = [];
  for (const [id, t] of w.shown) {
    const row = use.row(id);
    if (row) w.shown.set(id, row);
    else if (id === w.now || w.queue.includes(id)) gone.push(t);
  }
  if (gone.length) use.restore(gone);
  // Not shown yet and no longer in the list: dealt with somewhere else. But the
  // oldest ones only move to the next page when new mail comes in.
  const there = w.queue.filter((id) => end === null || use.row(id) || !(w.dates.get(id) > end));
  if (w.total !== null) w.total -= w.queue.length - there.length;
  w.queue = there;
  const came = use.threads().filter((t) => !w.seen.has(t.id) && !t.only_draft);
  const fresh = [];
  for (const t of use.threads()) {
    // An answer to one already dealt with. What the user wrote is not unread.
    const answered = w.seen.has(t.id) && w.last.has(t.id) && w.last.get(t.id) !== t.last_message_id && t.unread && !came.includes(t);
    if (answered && t.id !== w.now && !w.queue.includes(t.id)) fresh.push(t.id);
    w.last.set(t.id, t.last_message_id);
  }
  for (const t of came) {
    w.seen.add(t.id);
    if (!w.takes(t)) continue;
    if (t.date_ms > w.newest) fresh.push(t.id);
    else w.queue.push(t.id);
  }
  w.newest = Math.max(w.newest, ...came.map((t) => t.date_ms));
  if (fresh.length) {
    w.queue.unshift(...fresh);
    fresh.forEach((id) => w.arrived.add(id));
    if (w.total !== null) w.total += fresh.length;
    if (!w.now && !w.busy && w.finished) return next();
  }
  draw();
}

/** The conversations still in the pile, or null without one. */
export const pileIds = () => work && [...(work.now ? [work.now] : []), ...work.queue];
/** Changes with everything the user decides. */
export const workTurn = () => work?.turn ?? 0;
export const workRedraw = () => draw();

/** Takes out what was dealt with somewhere else. The one being read stays, and is returned. */
export function workGone(ids) {
  const w = work;
  if (!w) return null;
  const before = w.queue.length;
  w.queue = w.queue.filter((id) => !ids.includes(id));
  if (w.total !== null) w.total -= before - w.queue.length;
  if (!ids.includes(w.now)) return null;
  w.elsewhere.add(w.now);
  return w.now;
}

const left = (w) => w.queue.length + (w.now ? 1 : 0);
/** How many are still to come, also those not loaded yet. */
function remaining(w) {
  if (!use.hasMore() || !w.paged) return String(left(w));
  return w.total === null ? `${left(w)}+` : String(Math.max(left(w), w.total - w.moved));
}

async function next() {
  const w = work;
  w.hero = placeOf($("thread").querySelector(".hero")) ?? w.hero;
  w.now = null;
  w.finished = false;
  const skip = () => { while (w.queue.length && !use.row(w.queue[0])) { w.queue.shift(); if (w.total !== null) w.total--; } };
  skip();
  if (!w.queue.length && w.paged && use.hasMore()) {
    w.busy = true;
    use.blank("Loading more…");
    draw();
    await use.loadMore();
    skip();
    // A refresh in between makes the first try void.
    if (work === w && !w.queue.length && use.hasMore()) await use.loadMore();
    w.busy = false;
    if (work !== w) return;
    skip();
  }
  if (!w.queue.length) return finish();
  w.now = w.queue.shift();
  skip();
  const t = use.row(w.now);
  use.select(t);
  if (use.labels()) {
    if (!w.chipsOf.has(t.mailbox)) w.chipsOf.set(t.mailbox, usual(w.known));
    w.chips = w.chipsOf.get(t.mailbox);
  }
  w.shown.set(t.id, t);
  if (t.unread) w.unread.add(t.id); // Opening it marks it as read.
  const ready = w.ahead?.last === t.last_message_id ? w.ahead.thread : null;
  draw();
  arrive();
  await use.show(t, ready);
  if (work !== w || w.now !== t.id) return;
  draw();
  const following = use.row(w.queue[0]);
  if (following) {
    // Fetched early, so that it is there at once.
    w.ahead = { last: following.last_message_id, thread: use.fetch(following) };
    w.ahead.thread.catch(() => {});
  }
  if (w.queue.length < AHEAD && w.paged && use.hasMore()) use.loadMore();
}

function arrive() {
  const el = $("thread");
  el.classList.remove("arrive");
  void el.offsetWidth; // Starts the movement again.
  el.classList.add("arrive");
}

/** Does one thing with the conversation shown, or several, and moves on. */
function decide(kind, ids = [work.now], to = null) {
  const w = work;
  if (w.busy || !w.now) return;
  w.turn++;
  const step = { kind, now: w.now, items: ids.map((id) => ({ ...use.row(id) })) };
  const count = kind === "mark_unread" ? "keep" : kind;
  step.back = () => {
    w.counts[count] -= ids.length;
    w.moved -= ids.length;
    use.restore(step.items);
    // It is there already if an answer brought it back.
    if (w.total !== null) w.total -= ids.filter((id) => id === w.now || w.queue.includes(id)).length;
    const back = ids.filter((id) => id !== w.now);
    w.queue = [...back, ...w.queue.filter((id) => !back.includes(id))];
  };
  step.undo = kind === "keep" ? Promise.resolve(null) : to ? use.move(ids, to) : use.act(kind, ids);
  w.history.push(step);
  w.counts[count] += ids.length;
  w.moved += ids.length;
  w.queue = w.queue.filter((id) => !ids.includes(id));
  next();
  step.undo.then((undo) => {
    if (undo !== false || !w.history.includes(step)) return;
    // Gmail did not do it, so it still has to be dealt with.
    w.history.splice(w.history.indexOf(step), 1);
    step.back();
    if (work !== w) return;
    if (w.finished) next();
    else draw();
  });
}

/** Moves conversations into a label, and goes on. */
export function moveNow(to, ids) {
  if (to.kind !== "folder") giveButton(to.id);
  decide("move", ids, to);
}

export function labelNow(add, remove) {
  const w = work;
  if (w.busy || !w.now) return;
  const id = w.now;
  add.forEach(giveButton);
  const undo = use.label(use.row(id), add, remove);
  w.history.push({ kind: "label", undo });
  w.labelled.add(id);
  draw();
  undo.then(() => { if (work === w) draw(); });
}

function toggleLabel(id) {
  const t = use.row(work.now);
  if (!t || !id) return;
  if (t.labels.includes(id)) labelNow([], [id]);
  else labelNow([id], []);
}

async function undo(step = work.history.at(-1)) {
  const w = work;
  if (!step || w.busy) return;
  w.busy = true;
  w.turn++;
  w.history.splice(w.history.indexOf(step), 1);
  draw();
  const run = await step.undo;
  if (run) await run();
  w.busy = false;
  if (work !== w) return;
  if (step.kind === "label") return draw();
  if (w.now) w.queue.unshift(w.now);
  w.now = null;
  if (run !== false) step.back();
  next();
}

const leftAsIs = (step) => step.kind === "keep" || step.kind === "mark_unread";
/** The last mail that was left as it is. */
const passed = (w) => w.history.findLast(leftAsIs);

/** Goes back to it. What was archived or deleted since stays so. */
async function previous(step = passed(work)) {
  const w = work;
  if (!step || w.busy) return;
  w.busy = true;
  w.history.splice(w.history.indexOf(step), 1);
  draw();
  await step.undo; // Opening it marks it as read, which must come after marking it unread.
  w.busy = false;
  if (work !== w) return;
  if (w.now) w.queue.unshift(w.now);
  w.now = null;
  // Its row may have left the list, but is otherwise newer than this copy.
  step.items = step.items.filter((t) => !use.row(t.id)).map((t) => ({ ...t, unread: step.kind === "mark_unread" }));
  step.back();
  next();
}

/** Takes one from further on first. The one shown comes right after it. */
function jump(id) {
  const w = work;
  if (w.busy || !w.queue.includes(id)) return;
  w.queue = [id, ...(w.now ? [w.now] : []), ...w.queue.filter((other) => other !== id)];
  next();
}

const VERDICTS = {
  archive: ["Archived", "archive"], trash: ["Deleted", "trash"], move: ["Moved", "folder"], move_to_inbox: ["Not spam", "inbox"],
  keep: ["Left as is", "next"], mark_unread: ["Left unread", "unread"],
};

/** What is around the mail shown, where there is room for it. */
function drawSides(w) {
  if (w.busy && w.now) return; // Going back: the card stays until it can move.
  const coming = w.queue.slice(0, BESIDE).map((id) => use.row(id)).filter(Boolean);
  const handled = w.history.filter((s) => s.kind !== "label");
  const past = handled.slice(-BESIDE).reverse();
  // Drawn often, but only a change may start the movement again.
  const now = JSON.stringify([w.now, handled.length, remaining(w), coming.map((t) => [t.id, t.subject, t.snippet, w.arrived.has(t.id)]), past.map((s) => [s.items[0].id, s.kind])]);
  if (w.sides === now) return;
  const first = !w.sides;
  w.sides = now;

  const before = new Map();
  if (!first) for (const side of ["ahead", "done"]) for (const el of $(side).querySelectorAll(".beside")) before.set(el.dataset.id, { side, el, at: placeOf(el) });
  const card = (t, note, title, onclick) => {
    const { name, key } = use.person(t);
    const el = h("button", { type: "button", class: "beside", "data-id": t.id, title, onclick }, avatar(name, key), h("span", { class: "from" }, name), note,
      h("span", { class: "subject" }, t.subject || "(no subject)"), h("span", { class: "snippet" }, t.snippet));
    el.style.setProperty("--c", colorOf(key));
    return el;
  };
  const show = (place, name, count, cards) => $(place).replaceChildren(...(cards.length ? [heading(name, count), ...cards] : []));
  show("ahead", "Up next", w.now ? (/^\d+$/.test(remaining(w)) ? remaining(w) - 1 : remaining(w)) : w.queue.length,
    coming.map((t) => card(t, h("span", { class: "note" }, w.arrived.has(t.id) ? "Just arrived" : shortDate(t.date_ms)), "Go to this one now", () => jump(t.id))));
  show("done", "Done", handled.reduce((n, s) => n + s.items.length, 0), past.map((s) => {
    const n = s.items.length;
    const [verdict, picture] = VERDICTS[s.kind];
    return card(s.items[0], h("span", { class: "note colored" }, icon(picture), n > 1 ? `${verdict} · ${n}` : verdict),
      leftAsIs(s) ? "Go back to this one" : "Undo this and go back to it", () => leftAsIs(s) ? previous(s) : undo(s));
  }));

  const was = w.drawn;
  w.drawn = w.now;
  if (was === w.now && !first) return;
  const came = before.get(w.now);
  $("thread").style.setProperty("--deal", came?.side === "done" ? "-70px" : "70px");
  if (still()) return;
  for (const side of ["ahead", "done"]) {
    $(side).querySelectorAll(".beside").forEach((el, i) => {
      const old = before.get(el.dataset.id);
      if (was && el.dataset.id === was) flyIn(el, w.hero);
      else shift(el, old?.side === side ? old.at : null, i);
    });
  }
  if (was && w.now !== was) bump($("done").querySelector(".beside")?.dataset.id === was ? $("done").querySelector(".pile") : null);
  if (came) flyOut(came.el, came.at, w.hero);
}

/** Others from the same sender that are still to come. */
function alike(t) {
  const { key } = use.person(t);
  // A conversation with more people in it is not decided by who wrote last.
  const from = (o) => o && o.mailbox === t.mailbox && o.senders.length === 1 && use.person(o).key === key;
  return from(t) ? work.queue.filter((id) => from(use.row(id))) : [];
}

const big = (name, picture, key, run, kind = "") =>
  h("button", { type: "button", class: `do ${kind}`, title: `${name} (${key})`, onclick: run }, icon(picture), h("span", {}, name), h("kbd", {}, key));

function draw() {
  const w = work;
  if (!w) return;
  const t = w.now && use.row(w.now);
  const following = use.row(w.queue[0]);
  const count = remaining(w);
  const share = w.moved / Math.max(1, w.moved + (parseInt(count, 10) || 0));
  $("work-top").replaceChildren(
    h("button", { type: "button", onclick: stopWork, title: "Stop (Esc)" }, "Stop"),
    h("div", { class: "left", role: "status" }, h("b", {}, count), ` left · ${w.name}`),
    following && !w.finished ? h("div", { class: "following" }, w.arrived.has(following.id) ? "Just arrived" : "Next", avatar(use.person(following).name, use.person(following).key),
      h("span", {}, following.subject || "(no subject)")) : h("div", { class: "following" }),
    h("button", { type: "button", onclick: () => undo(), disabled: w.history.length && !w.busy ? null : "", title: "Undo (z)" }, "Undo"),
    h("div", { class: "progress" }));
  $("work-top").lastChild.style.setProperty("--done", share);
  drawSides(w);
  $("deck").hidden = !t;
  if (!t) return;
  const person = use.person(t);
  const same = alike(t);
  const chips = w.chips.map((id) => use.labels()?.find((l) => l.id === id));
  const everyone = (name, kind) => h("button", { type: "button", onclick: () => decide(kind, [w.now, ...same]) }, name);
  $("deck").replaceChildren(
    // The buttons come first, so that they are in the same place for every mail.
    h("div", { class: "dos" },
      big("Delete", "trash", "Del", () => decide("trash")),
      t.in_inbox ? big("Archive", "archive", "E", () => decide("archive")) : use.inSpam() ? big("Not spam", "inbox", "E", () => decide("move_to_inbox")) : "",
      big("Reply", "sent", "R", use.reply),
      big("Leave unread", "unread", "Shift+U", () => decide("mark_unread")),
      h("button", { type: "button", class: "do back", onclick: () => previous(), disabled: passed(w) && !w.busy ? null : "", title: "Previous (←)", "aria-label": "Previous" }, icon("previous")),
      big("Next", "next", "→", () => decide("keep"), "keep")),
    h("div", { class: "chips" }, use.canMove() ? h("button", { type: "button", class: "into colored", onclick: () => use.chooseMove([w.now]), title: `Move to a ${use.words().place}, out of the inbox (v)` }, icon("folder"), "Move to…", h("kbd", {}, "V")) : null,
      chips.some(Boolean) ? h("span", { class: "lead" }, use.words().sticker === "label" ? "Label:" : "Category:") : null, ...chips.map((l, i) => l && h("button", { type: "button", "aria-pressed": String(t.labels.includes(l.id)), title: `${l.name} (${i + 1})`,
      onclick: () => toggleLabel(l.id) }, use.dot(l), h("span", {}, l.name), h("kbd", {}, String(i + 1)))),
    h("button", { type: "button", onclick: use.chooseLabels, title: `All ${use.words().stickers}, or a new one (l)` }, `More ${use.words().stickers}`, h("kbd", {}, "L"))));
  // In the subject's own box, so that the subject does not move down for it.
  $("thread").querySelector(".alike")?.remove();
  $("thread").querySelector(".state")?.remove();
  $("thread").querySelector(".hero")?.prepend(w.elsewhere.has(t.id) && !t.in_inbox ? h("div", { class: "state" }, "Already dealt with elsewhere")
    : h("div", { class: w.unread.has(t.id) ? "state new" : "state" }, w.unread.has(t.id) ? "New" : "Read before"));
  if (same.length) $("thread").querySelector(".hero")?.append(h("div", { class: "alike" }, h("span", {}, `${same.length} more from ${person.name}`),
      t.in_inbox ? everyone(`Archive all ${same.length + 1}`, "archive") : null,
      use.canMove() ? h("button", { type: "button", onclick: () => use.chooseMove([w.now, ...same]) }, `Move all ${same.length + 1}…`) : null, everyone(`Delete all ${same.length + 1}`, "trash")));
}

function finish() {
  const w = work;
  w.finished = true;
  const n = w.counts;
  const all = [["Archived", n.archive], ["Moved", n.move], ["Deleted", n.trash], ["Labelled", w.labelled.size], ["Not spam", n.move_to_inbox], ["Left as is", n.keep]].filter(([, c]) => c);
  use.blank(h("div", { class: "finished" }, h("h2", {}, w.moved ? "All dealt with" : "Nothing left here"),
    h("ul", {}, ...all.map(([name, c]) => h("li", {}, h("b", {}, String(c)), name))),
    h("button", { type: "button", class: "primary", onclick: stopWork }, "Done")));
  draw();
  arrive();
  $("thread").focus({ preventScroll: true });
}

/** Returns whether the key was for this. */
export function workKey(e) {
  const run = /^[1-9]$/.test(e.key) ? () => toggleLabel(work.chips[e.key - 1]) : {
    e: () => { const t = use.row(work.now); if (t?.in_inbox) decide("archive"); else if (t && use.inSpam()) decide("move_to_inbox"); },
    "#": () => decide("trash"), Delete: () => decide("trash"),
    ArrowRight: () => decide("keep"), j: () => decide("keep"), ArrowLeft: () => previous(), k: () => previous(), U: () => decide("mark_unread"),
    z: () => undo(), l: () => work.now && use.chooseLabels(), v: () => work.now && use.chooseMove([work.now]), Escape: stopWork, u: stopWork,
    Enter: () => work.finished && stopWork(),
  }[e.key];
  if (!run) return false;
  e.preventDefault();
  if (!e.repeat) run(); // A key held down must not go through the pile.
  return true;
}
