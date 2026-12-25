// The two dividers between the columns.
import { $, invoke } from "./util.js";

const NARROW = 960; // As in style.css: below this only one of list and message shows.
const STEP = 20;
const chosen = { side: null, list: null }; // null keeps the standard width

const current = (name) => Math.round($(name === "side" ? "sidebar" : "list-pane").getBoundingClientRect().width);

/** Keeps every column usable, whatever the window's size. */
function limits(name) {
  if (name === "side") return [130, Math.min(400, innerWidth - (innerWidth <= NARROW ? 360 : 600))];
  return [260, innerWidth - current("side") - 340];
}

function apply() {
  for (const name of ["side", "list"]) {
    const [min, max] = limits(name);
    const width = chosen[name] === null ? null : Math.max(min, Math.min(max, chosen[name]));
    if (width === null) document.documentElement.style.removeProperty(`--${name}`);
    else document.documentElement.style.setProperty(`--${name}`, `${width}px`);
    const divider = $(`${name}-divider`);
    divider.setAttribute("aria-valuemin", min);
    divider.setAttribute("aria-valuemax", max);
    divider.setAttribute("aria-valuenow", width ?? current(name));
  }
}

function set(name, width) {
  const [min, max] = limits(name);
  chosen[name] = width === null ? null : Math.round(Math.max(min, Math.min(max, width)));
  apply();
}

const save = () => invoke("save_layout", { layout: chosen }).catch(() => {});

function setUpDivider(name) {
  const divider = $(`${name}-divider`);
  let grab = null; // where the pointer and the divider were
  divider.addEventListener("pointerdown", (e) => {
    if (e.button) return;
    e.preventDefault();
    divider.setPointerCapture(e.pointerId);
    grab = { x: e.clientX, width: current(name), moved: false };
    document.body.classList.add("resizing");
  });
  divider.addEventListener("pointermove", (e) => {
    if (!grab || (!grab.moved && e.clientX === grab.x)) return;
    grab.moved = true;
    set(name, grab.width + e.clientX - grab.x);
  });
  divider.addEventListener("lostpointercapture", () => {
    document.body.classList.remove("resizing");
    if (grab?.moved) save();
    grab = null;
  });
  divider.addEventListener("dblclick", () => { set(name, null); save(); });
  divider.addEventListener("keydown", (e) => {
    const step = { ArrowLeft: -STEP, ArrowRight: STEP }[e.key];
    if (!step) return;
    e.preventDefault();
    set(name, current(name) + step);
    save();
  });
}

export async function setUpLayout() {
  setUpDivider("side");
  setUpDivider("list");
  addEventListener("resize", apply);
  Object.assign(chosen, await invoke("load_layout").catch(() => ({})));
  apply();
}
