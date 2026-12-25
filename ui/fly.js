// The movement between the mail shown and the cards beside it.
import { h } from "./util.js";

const TIME = 460;
const EASE = "cubic-bezier(.3, .8, .25, 1)";
const calm = matchMedia("(prefers-reduced-motion: reduce)");

export const still = () => document.documentElement.dataset.motion === "off" || calm.matches;

/** Where something is, or null if it is not on screen. */
export function placeOf(el) {
  const r = el?.getBoundingClientRect();
  return r?.width && r.top < innerHeight ? r : null;
}

const box = (r) => ({ left: `${r.left}px`, top: `${r.top}px`, width: `${r.width}px`, height: `${r.height}px` });

/** A copy of a card goes from one place to another. `look` adds to its start and end. */
function fly(card, from, to, look, time) {
  const copy = card.cloneNode(true);
  copy.classList.add("flying");
  // Only for the eye.
  copy.inert = true;
  copy.ariaHidden = "true";
  document.body.append(copy);
  const move = copy.animate([{ ...box(from), ...look[0] }, { ...box(to), ...look[1] }], { duration: time, easing: EASE });
  return move.finished.catch(() => {}).then(() => copy.remove());
}

/** The mail that was shown shrinks into its card. */
export function flyIn(card, from) {
  const to = placeOf(card);
  if (!to || !from) return;
  card.style.visibility = "hidden";
  const full = { backgroundColor: getComputedStyle(card).getPropertyValue("--c"), borderRadius: "30px" };
  fly(card, from, to, [full, { backgroundColor: getComputedStyle(card).backgroundColor }], TIME).then(() => { card.style.visibility = ""; });
}

/** A card grows into the mail shown, which fades in under it. */
export function flyOut(card, from, to) {
  if (!from || !to) return;
  const full = getComputedStyle(card).getPropertyValue("--c") || card.style.getPropertyValue("--c");
  fly(card, from, to, [{ opacity: 1 }, { backgroundColor: full, borderRadius: "30px", opacity: 0 }], TIME * .8);
}

/** The others make room, or close the gap. */
export function shift(card, from, index) {
  const to = placeOf(card);
  if (!to) return;
  const start = from ? { transform: `translateY(${from.top - to.top}px)` } : { transform: "translateY(40px)", opacity: 0 };
  card.animate([start, { transform: "none" }], { duration: TIME, easing: EASE, delay: index * 22, fill: "backwards" });
}

/** The number of a pile jumps when something lands on it. */
export const bump = (el) => el?.animate([{ scale: 1 }, { scale: 1.35 }, { scale: 1 }], { duration: 300, delay: TIME * .7, easing: "ease-out" });

export const heading = (name, count) => h("h3", {}, name, h("span", { class: "pile" }, String(count)));
