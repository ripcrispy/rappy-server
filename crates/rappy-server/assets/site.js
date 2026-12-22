// Public site (web.rs): Copy buttons for code blocks. Copies only the block's text. The page works without this:
// a click on a code block selects all of it.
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
