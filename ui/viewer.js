// Shows the pictures of a message large, one at a time.
import { $, h } from "./util.js";

/** Each photo is { url, name, save }. */
export function viewPhotos(photos, at) {
  const box = $("viewer");
  const picture = h("img", {});
  const name = h("span", { class: "name" });
  const step = (by) => { at = (at + by + photos.length) % photos.length; draw(); };
  const button = (text, label, onclick) => h("button", { type: "button", "aria-label": label, title: label, onclick }, text);
  const draw = () => {
    const p = photos[at];
    picture.src = p.url;
    picture.alt = p.name;
    name.textContent = photos.length > 1 ? `${p.name} (${at + 1} of ${photos.length})` : p.name;
  };
  picture.addEventListener("error", () => { name.textContent = `${photos[at].name}: this picture cannot be shown. Save it to open it.`; });
  box.replaceChildren(h("header", {}, name, ...(photos.length > 1 ? [button("‹", "Previous", () => step(-1)), button("›", "Next", () => step(1))] : []),
    h("button", { type: "button", onclick: () => photos[at].save() }, "Save…"), button("×", "Close", () => box.close())),
  h("div", { class: "stage", onclick: (e) => { if (e.target !== picture) box.close(); } }, picture));
  box.onkeydown = (e) => {
    const by = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
    if (by) { e.preventDefault(); step(by); }
  };
  // This arrives late: another photo may be open by then.
  box.onclose = () => { if (!box.open) box.replaceChildren(); };
  draw();
  box.showModal();
}
