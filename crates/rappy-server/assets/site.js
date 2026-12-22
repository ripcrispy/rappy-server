// Public site (web.rs): Copy buttons, Escape for stat tips, and the search box on Quests and Items. The pages work without this.
// Copy buttons copy only their block's text; without them, a click on a code block selects all of it.
for (const button of document.querySelectorAll("button[data-copy]")) {
  const block = document.getElementById(button.dataset.copy);
  if (!block) continue;
  button.hidden = false;
  button.addEventListener("click", async () => {
    const text = block.textContent;
    let copied = false;
    try {
      // Needs a secure context (HTTPS or this PC); plain HTTP from elsewhere falls through.
      await navigator.clipboard.writeText(text);
      copied = true;
    } catch {
      const range = document.createRange();
      range.selectNodeContents(block);
      const selection = window.getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      copied = document.execCommand("copy");
    }
    button.textContent = copied ? "Copied" : "Press Ctrl+C";
    setTimeout(() => { button.textContent = "Copy"; }, 2000);
  });
}

// The explanation of a stat follows the mouse. Keyboard and touch have no pointer to follow: there it opens under the stat.
for (const tip of document.querySelectorAll(".facts .tip")) {
  const stat = tip.parentElement;
  stat.addEventListener("pointermove", (e) => {
    if (e.pointerType !== "mouse") return;
    tip.classList.add("follow");
    const gap = 16;
    const { width, height } = tip.getBoundingClientRect();
    const { clientWidth, clientHeight } = document.documentElement;
    const below = e.clientY + gap;
    tip.style.left = `${Math.max(8, Math.min(e.clientX + gap, clientWidth - width - 8))}px`;
    tip.style.top = `${below + height + 8 > clientHeight ? Math.max(8, e.clientY - gap - height) : below}px`;
  });
  stat.addEventListener("pointerleave", (e) => {
    if (e.pointerType !== "mouse") return;
    tip.classList.remove("follow");
    tip.style.left = tip.style.top = "";
    stat.blur(); // a click leaves it focused, which would keep it open
  });
}

// Escape closes the explanation of a stat.
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") document.querySelector(".facts > div:focus")?.blur();
});

// Quests and Items: show only what matches the search box, and hide lists that have nothing left.
const search = document.getElementById("search");
if (search) {
  search.hidden = false;
  search.querySelector("input").addEventListener("input", (e) => {
    const wanted = e.target.value.trim().toLowerCase();
    for (const li of document.querySelectorAll("[data-find]")) {
      li.hidden = !li.textContent.toLowerCase().includes(wanted);
    }
    const jump = document.querySelector(".jump");
    if (jump) jump.hidden = wanted !== "";
    let any = false;
    for (const group of document.querySelectorAll("[data-group]")) {
      group.hidden = !group.querySelector("[data-find]:not([hidden])");
      any ||= !group.hidden;
    }
    document.getElementById("no-match").hidden = any;
  });
}
