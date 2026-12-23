/* The website designs: 1, 2, and a mix of both (home page 1, the other pages laid out like 2). The one you pick stays with you on every page: it is kept in this browser only.
   Loaded in <head> before the styles are used, so a page never flashes in the wrong design.
   New visitors get the mix (FIRST). A link with ?design=2 or ?design=mix opens that design. Designs 1 and mix follow the system's light or dark setting. */
(function () {
  "use strict";
  var root = document.documentElement, KEY = "obuntu-look", FIRST = "mix", HIDE = "obuntu-hide-vote";
  var base = document.currentScript.src.replace(/design\.js.*$/, "");
  var HOMES = { 1: "", 2: "cinematic/", mix: "" }, NAMES = { 1: "light or dark", 2: "cinematic", mix: "a mix of 1 and 2" }, LABELS = { 1: "1", 2: "2", mix: "1+2" };
  var system = matchMedia("(prefers-color-scheme: dark)");
  var home = root.dataset.home, asked = /[?&]design=([12]|mix)(?:&|$)/.exec(location.search);
  function get(store, k) { try { return store().getItem(k); } catch (e) { return null; } }
  function put(store, k, v) { try { store().setItem(k, v); } catch (e) {} }
  function local() { return localStorage; }
  function session() { return sessionStorage; }
  function saved() { var v = get(local, KEY); return HOMES[v] === undefined ? FIRST : v; }
  /* The home page at / is shared by 1 and mix; /cinematic/ is always 2. */
  function wanted(d) { return home === "2" ? "2" : home && d === "2" ? FIRST : d; }
  function shade() {
    var dark = design === "2" || system.matches, bar = document.querySelector('meta[name="theme-color"]');
    root.classList.toggle("dark", dark);
    if (bar) bar.content = dark ? "#0b0e14" : "#ffffff";
  }
  var design = wanted((asked && asked[1]) || saved());

  root.classList.add("js");
  root.dataset.page = location.href.slice(base.length).split(/[/?#]/)[0] || "home";

  function links() {
    document.querySelectorAll("a[href]").forEach(function (a) {
      if (a.closest(".vote")) return;
      if (a.href === base) a.dataset.homeLink = "";
      if ("homeLink" in a.dataset) a.href = base + HOMES[design];
    });
    document.querySelectorAll(".vote [data-design-pick]").forEach(function (a) {
      if (a.dataset.designPick === design) a.setAttribute("aria-current", "true"); else a.removeAttribute("aria-current");
    });
    var go = document.querySelector(".vote .go");
    if (go) go.href = "https://github.com/obuntu-os/obuntu/issues/new?title=" + encodeURIComponent("Website design: I prefer number " + LABELS[design]) +
      "&body=" + encodeURIComponent("What I liked:\n\nWhat I would change:\n");
  }
  function apply(d) {
    design = d;
    root.dataset.design = d;
    root.classList.toggle("night", d === "2");
    root.classList.toggle("mix", d === "mix");
    shade();
    links();
  }
  /* Remember a choice, never the default: opening a link to a design, or its own home page, counts as one. */
  if (asked || home === "2" || (home && saved() === "2")) put(local, KEY, design);
  apply(design);
  addEventListener("pageshow", function (e) { if (e.persisted) apply(wanted(saved())); });
  if (system.addEventListener) system.addEventListener("change", shade);

  document.addEventListener("DOMContentLoaded", function () {
    /* Menu on small screens */
    var menu = document.querySelector(".top .menu"), top = document.querySelector(".top");
    function open(on) {
      top.classList.toggle("open", on);
      menu.setAttribute("aria-expanded", String(on));
    }
    if (menu) {
      menu.addEventListener("click", function () { open(!top.classList.contains("open")); });
      document.addEventListener("keydown", function (e) {
        if (e.key === "Escape" && top.classList.contains("open")) { open(false); menu.focus(); }
      });
      document.addEventListener("click", function (e) {
        if (top.classList.contains("open") && (!top.contains(e.target) || e.target.closest(".links a"))) open(false);
      });
      top.addEventListener("focusout", function (e) {
        if (e.relatedTarget && !top.contains(e.relatedTarget)) open(false);
      });
    }
    /* Comparison bar */
    if (self === self.top && !get(session, HIDE)) {
      var bar = document.createElement("aside");
      bar.className = "vote";
      bar.setAttribute("aria-label", "Compare website designs");
      bar.innerHTML = "<span>Which design?</span>" + ["1", "2", "mix"].map(function (n) {
        return '<a data-design-pick="' + n + '" href="' + (home ? base + HOMES[n] : "") + "?design=" + n + '" aria-label="Design ' + LABELS[n] + ", " + NAMES[n] + '">' + LABELS[n] + "</a>";
      }).join("") + '<a class="go" rel="noopener">Pick this</a><button type="button" aria-label="Hide this bar">✕</button>';
      bar.addEventListener("click", function (e) {
        var a = e.target.closest("[data-design-pick]");
        if (e.target.closest("button")) { bar.remove(); put(session, HIDE, "1"); }
        else if (a && wanted(a.dataset.designPick) === a.dataset.designPick && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
          e.preventDefault(); apply(a.dataset.designPick); put(local, KEY, design);
          history.replaceState(null, "", location.pathname + location.hash);
        }
      });
      document.body.append(bar);
    }
    links();
  });
})();
