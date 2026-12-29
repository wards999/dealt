// How large the text of letters is shown.
let wanted = 17;
const SMALLEST = 7; // Nobody writes a text to be read smaller than this.
const known = new WeakMap(); // mail → the sizes it came with

/** The sizes of all parts of a letter, and the one most of it is written in. Null for a newsletter: its text sits in tables. */
function sizesOf(doc) {
  const { body } = doc;
  const size = new Map([body, ...body.querySelectorAll("*")].map((el) => [el, parseFloat(doc.defaultView.getComputedStyle(el).fontSize)]));
  const written = new Map();
  let [all, inTables] = [0, 0];
  const texts = doc.createTreeWalker(body, NodeFilter.SHOW_TEXT);
  while (texts.nextNode()) {
    const [parent, length] = [texts.currentNode.parentElement, texts.currentNode.data.trim().length];
    const px = size.get(parent);
    // Adverts start with a line for the list of mails only, hidden or in letters of 1px.
    if (parent.closest("style, title") || px < SMALLEST || parent.checkVisibility?.({ opacityProperty: true, visibilityProperty: true }) === false) continue;
    written.set(px, (written.get(px) ?? 0) + length);
    all += length;
    if (parent.closest("table")) inTables += length;
  }
  const main = [...written].reduce((a, b) => b[1] > a[1] ? b : a, [0, 0])[0];
  return main && inTables * 2 <= all ? { size, main } : null;
}

/**
 * Gives a letter the chosen size, also where the sender's mail program set another, keeping larger and smaller parts in
 * proportion. One written larger than that stays so. Newsletters stay as they were designed.
 */
export function sizeLetter(doc) {
  if (!known.has(doc)) known.set(doc, sizesOf(doc));
  const letter = known.get(doc);
  if (!letter) return;
  const { size, main } = letter;
  const by = Math.max(wanted, main) / main;
  if (by === 1 && !letter.changed) return;
  letter.changed = true;
  for (const [el, px] of size) el.style.setProperty("font-size", `${px * by}px`, "important");
  // A fixed line height was meant for the text as it came.
  const style = (el) => doc.defaultView.getComputedStyle(el);
  const tight = [...size.keys()].filter((el) => parseFloat(style(el).lineHeight) < parseFloat(style(el).fontSize) * 1.2);
  for (const el of tight) el.style.setProperty("line-height", "1.4", "important");
}

export function setLetterSize(px) {
  if (px === wanted) return;
  wanted = px;
  document.documentElement.style.setProperty("--letter", `${px}px`);
  for (const frame of document.querySelectorAll("#thread .mail iframe")) if (frame.contentDocument?.body && known.has(frame.contentDocument)) sizeLetter(frame.contentDocument);
}
