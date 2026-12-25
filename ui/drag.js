// Dragging mail from the list onto a place in the sidebar.
import { $, h } from "./util.js";

let mail = null; // the conversations being dragged
let use;

/** Shows which places take what is dragged. Called again when the sidebar is redrawn. */
export function markPlaces() {
  document.body.classList.toggle("dragging", !!mail);
  for (const el of $("sidebar").querySelectorAll("[data-to]")) el.classList.toggle("takes", !!mail && !!use.dropOn(el.dataset.to, mail));
}

function over(place) {
  for (const el of $("sidebar").querySelectorAll(".over")) if (el !== place) el.classList.remove("over");
  place?.classList.add("over");
}

function stop() {
  if (!mail) return;
  mail = null;
  over(null);
  markPlaces();
}

/** `dropOn(to, ids)` returns what dropping there does, or null. */
export function setUpDragging(given) {
  use = given;
  $("threads").addEventListener("dragstart", (e) => {
    const id = e.target.closest?.("[data-id]")?.dataset.id;
    if (!id) return;
    mail = use.idsFor(id);
    // Nothing from the mail goes along: it could be dropped on another program.
    e.dataTransfer.setData("application/x-gmail-app", "mail");
    e.dataTransfer.effectAllowed = "move";
    const picture = h("div", { class: "carried" }, use.nameOf(mail));
    document.body.append(picture);
    e.dataTransfer.setDragImage(picture, -12, -12);
    // Changing the page at once would end the drag before it starts.
    setTimeout(() => { picture.remove(); markPlaces(); });
  });
  const placeAt = (e) => e.target.closest?.("#sidebar .takes");
  document.addEventListener("dragover", (e) => {
    if (!mail) return;
    const place = placeAt(e);
    if (place) e.preventDefault();
    e.dataTransfer.dropEffect = place ? "move" : "none";
    over(place);
  });
  document.addEventListener("drop", (e) => {
    if (!mail) return;
    e.preventDefault();
    const run = use.dropOn(placeAt(e)?.dataset.to, mail);
    stop();
    run?.();
  });
  document.addEventListener("dragend", stop);
  // The list may be redrawn during a drag, and then its end is not told. The
  // pointer says nothing while something is dragged, so this is after it.
  document.addEventListener("pointermove", stop);
}
