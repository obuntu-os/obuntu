// Search in the list. Without scripts the whole list is simply there.
const find = document.getElementById("hw-find"), all = [...document.querySelectorAll(".hw")], count = document.getElementById("hw-count"), none = document.getElementById("hw-none"), total = count.textContent;
find.hidden = all.length < 4;
find.addEventListener("input", () => {
  const words = find.value.toLowerCase().split(/\s+/).filter(Boolean);
  let n = 0;
  for (const x of all) { x.hidden = !words.every((w) => x.dataset.find.includes(w)); n += !x.hidden; }
  count.textContent = words.length ? `${n} of ${all.length}` : total;
  none.hidden = n > 0;
});
if (location.hash) { const x = document.getElementById(decodeURIComponent(location.hash.slice(1))); if (x && x.tagName === "DETAILS") x.open = true; }
