/* Interactions for the three home page designs. No tracking, no storage beyond "hide this bar". */
(function () {
  "use strict";
  var img = (document.querySelector("[data-img]") || {}).dataset;
  var base = img ? img.img : "img/";
  var THEMES = {
    "obsidian": ["#0b0e14", "#edf2f7", "#3b6dff", "#c8f560", "#263145"],
    "rust-horizon": ["#0b0d13", "#f3efe9", "#f97316", "#60a5fa", "#2c3140"],
    "shibuya-rain": ["#0b0e1a", "#e8ecf8", "#f43f5e", "#2dd4bf", "#2b3454"],
    "acid-bauhaus": ["#0f1115", "#f3f4f6", "#3354f5", "#c8f560", "#2c323d"],
    "aurora-code": ["#0a1018", "#e8f2fa", "#2dd4bf", "#3b82f6", "#22364d"]
  };
  function press(group, on) {
    group.querySelectorAll("button").forEach(function (b) { b.setAttribute("aria-pressed", b === on ? "true" : "false"); });
  }

  /* Themes: load a wallpaper the first time it is picked, then cross-fade. */
  document.querySelectorAll("[data-stage]").forEach(function (stage) {
    var group = document.querySelector("[data-themes]");
    if (!group) return;
    group.querySelectorAll("button").forEach(function (b) {
      b.addEventListener("click", function () {
        var id = b.dataset.theme, t = THEMES[id], old = stage.querySelector(".wall.on");
        press(group, b);
        ["bg", "fg", "a", "b", "line"].forEach(function (k, i) { stage.style.setProperty("--t-" + k, t[i]); });
        var next = stage.querySelector('.wall[data-id="' + id + '"]');
        if (!next) {
          next = new Image();
          next.className = "wall"; next.alt = ""; next.dataset.id = id;
          next.src = base + "wallpapers/obuntu-" + id + ".webp";
          old.after(next);
        }
        next.decode().catch(function () {}).then(function () {
          if (b.getAttribute("aria-pressed") !== "true") return;
          stage.querySelectorAll(".wall").forEach(function (w) { w.classList.toggle("on", w === next); });
        });
      });
    });
  });

  /* Run something once, when its section arrives. With reduced motion it is simply already done. */
  function arrive(el, now, later) {
    if (!el) return;
    if (matchMedia("(prefers-reduced-motion: reduce)").matches || !("IntersectionObserver" in window)) return;
    now();
    new IntersectionObserver(function (es, io) {
      if (!es[0].isIntersecting) return;
      io.disconnect(); later();
    }, { threshold: 0.45 }).observe(el);
  }

  /* Tiling windows */
  var L = [[[0, 0, 100, 100]], [[0, 0, 49.4, 100], [50.6, 0, 49.4, 100]],
    [[0, 0, 49.4, 100], [50.6, 0, 49.4, 48.6], [50.6, 51.4, 49.4, 48.6]],
    [[0, 0, 49.4, 48.6], [50.6, 0, 49.4, 48.6], [50.6, 51.4, 49.4, 48.6], [0, 51.4, 49.4, 48.6]]];
  var wins = document.querySelectorAll(".win"), n = 3;
  var more = document.querySelector("[data-win=open]"), less = document.querySelector("[data-win=close]");
  function tile() {
    wins.forEach(function (w, i) {
      var p = L[n - 1][i] || L[3][i];
      ["left", "top", "width", "height"].forEach(function (k, j) { w.style[k] = p[j] + "%"; });
      w.classList.toggle("on", i < n);
      w.classList.toggle("top", i === n - 1);
    });
    more.disabled = n === 4; less.disabled = n === 1;
  }
  if (wins.length) {
    more.addEventListener("click", function () { n = Math.min(4, n + 1); tile(); });
    less.addEventListener("click", function () { n = Math.max(1, n - 1); tile(); });
    tile();
    var touched = false;
    [more, less].forEach(function (b) { b.addEventListener("click", function () { touched = true; }); });
    arrive(document.querySelector(".stage"), function () { n = 1; tile(); }, function () {
      [2, 3].forEach(function (k, i) { setTimeout(function () { if (!touched) { n = k; tile(); } }, 450 + i * 750); });
    });
  }

  /* Memory ring: 1.2 GB is Obuntu, the rest is yours. */
  var dial = document.querySelector("[data-dial]");
  if (dial) {
    var c = dial.querySelectorAll("circle"), group = document.querySelector("[data-mem]");
    group.querySelectorAll("button").forEach(function (b) {
      b.addEventListener("click", function () {
        var gb = Number(b.dataset.gb), os = 120 / gb, left = (gb - 1.2).toFixed(1) + " GB";
        press(group, b);
        c[0].setAttribute("stroke-dasharray", (91 - os) + " 100");
        c[0].setAttribute("transform", "rotate(" + (-90 + (os + 4.5) * 3.6) + " 100 100)");
        c[1].setAttribute("stroke-dasharray", os + " " + (100 - os));
        dial.querySelector("strong").textContent = left;
        dial.querySelector("svg").setAttribute("aria-label", "Obuntu 1.2 GB, " + left + " left of " + gb + " GB");
      });
    });
    arrive(dial, function () { c[0].setAttribute("stroke-dasharray", "0.01 100"); }, function () {
      group.querySelector('[aria-pressed="true"]').click();
    });
  }

  /* Comparison bar */
  var bar = document.querySelector(".vote"), KEY = "obuntu-hide-vote";
  if (bar) {
    try { if (sessionStorage.getItem(KEY)) bar.hidden = true; } catch (e) {}
    if (bar.hidden) bar.remove();
    else bar.querySelector("button").addEventListener("click", function () {
      bar.remove();
      try { sessionStorage.setItem(KEY, "1"); } catch (e) {}
    });
  }
})();
