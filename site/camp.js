const french = document.documentElement.lang === "fr";
const march = document.querySelector("#march");
const result = document.querySelector("#result");
const markers = [...document.querySelectorAll(".route i")];

march.hidden = false;
march.addEventListener("click", async () => {
  march.disabled = true;
  markers.forEach(marker => marker.classList.remove("lit"));
  for (const [index, marker] of markers.entries()) {
    await new Promise(resolve => setTimeout(resolve, 220));
    marker.classList.add("lit");
    result.textContent = french
      ? `Requêtes simulées : ${index + 1}/5`
      : `Simulated requests: ${index + 1}/5`;
  }
  result.textContent = french ? "5/5 · HTTP 200 · Camp ravi !" : "5/5 · HTTP 200 · Happy campers!";
  march.textContent = french ? "Rejouer ↻" : "Play again ↻";
  march.disabled = false;
});

if (navigator.clipboard?.writeText) {
  for (const button of document.querySelectorAll(".copy")) {
    button.hidden = false;
    button.addEventListener("click", async () => {
      const code = button.parentElement.querySelector("code");
      try {
        await navigator.clipboard.writeText(code.textContent);
        button.textContent = french ? "Copié ✓" : "Copied ✓";
      } catch {
        button.textContent = french ? "Copie manuelle" : "Copy manually";
        const range = document.createRange();
        range.selectNodeContents(code);
        const selection = window.getSelection();
        selection.removeAllRanges();
        selection.addRange(range);
      }
    });
  }
}
