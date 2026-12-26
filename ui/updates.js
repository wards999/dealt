// The part of Settings that looks for a newer version, only when asked.
import { h, invoke, errorText } from "./util.js";

export function updatesSection() {
  const now = h("p", { class: "quiet" }, "Dealt looks for a newer version only when you ask.");
  const said = h("p", { class: "said", role: "status" });
  const options = h("div", { class: "options" });
  invoke("version").then((v) => now.prepend(`This is version ${v}. `)).catch(() => {});

  const say = (text, ...buttons) => { said.textContent = text; options.replaceChildren(...buttons); };
  const button = (text, onclick, extra = {}) => h("button", { type: "button", onclick, ...extra }, text);
  const page = (text) => button(text, () => invoke("open_page", { page: "release" }).catch((e) => { said.textContent = errorText(e); }));
  const again = () => button("Check for updates", check);

  async function check() {
    say("Asking GitHub…");
    try {
      const version = await invoke("check_update");
      if (!version) return say("You have the newest version.", again());
      say(`Version ${version} is available.`, button("Update now", () => install(version), { class: "primary" }), page("What is new"));
      options.firstChild.focus();
    } catch (e) { say(errorText(e), again()); }
  }

  async function install(version) {
    say(`Downloading version ${version}. Dealt then closes and opens again by itself.`);
    try {
      if (!await invoke("install_update")) say(`Version ${version} is in place. It starts the next time you open Dealt.`);
    } catch (e) { say(errorText(e), again(), page("Open the download page")); }
  }

  options.append(again());
  return h("section", { role: "group", "aria-label": "Updates" }, h("h3", {}, "Updates"), now, said, options);
}
