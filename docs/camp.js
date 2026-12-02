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
    result.textContent = `Requêtes simulées : ${index + 1}/5`;
  }
  result.textContent = "5/5 · HTTP 200 · Camp ravi !";
  march.textContent = "Rejouer ↻";
  march.disabled = false;
});

if (navigator.clipboard?.writeText) {
  for (const button of document.querySelectorAll(".copy")) {
    button.hidden = false;
    button.addEventListener("click", async () => {
      const code = button.parentElement.querySelector("code");
      try {
        await navigator.clipboard.writeText(code.textContent);
        button.textContent = "Copié ✓";
      } catch {
        button.textContent = "Copie manuelle";
        const range = document.createRange();
        range.selectNodeContents(code);
        const selection = window.getSelection();
        selection.removeAllRanges();
        selection.addRange(range);
      }
    });
  }
}
