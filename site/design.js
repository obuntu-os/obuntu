/* The three website designs. The one you pick stays with you on every page: it is kept in this browser only.
   Loaded in <head> before the styles are used, so a page never flashes in the wrong design.
   A link with ?design=2 opens that design. */
(function () {
  "use strict";
  var root = document.documentElement, KEY = "obuntu-design", HIDE = "obuntu-hide-vote";
  var base = document.currentScript.src.replace(/design\.js.*$/, "");
  var HOMES = { 1: "", 2: "cinematic/", 3: "release/" }, NAMES = { 1: "light", 2: "cinematic", 3: "release-led" };
  var BAR = { 1: "#ffffff", 2: "#0b0e14", 3: "#2340e8" };
  var home = root.dataset.home, asked = /[?&]design=([123])(?:&|$)/.exec(location.search);
  function get(store, k) { try { return store().getItem(k); } catch (e) { return null; } }
  function put(store, k, v) { try { store().setItem(k, v); } catch (e) {} }
  function local() { return localStorage; }
  function session() { return sessionStorage; }
  function saved() { var v = get(local, KEY); return HOMES[v] === undefined ? "1" : v; }
  var design = home || (asked && asked[1]) || saved();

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
    if (go) go.href = "https://github.com/obuntu-os/obuntu/issues/new?title=" + encodeURIComponent("Website design: I prefer number " + design) +
      "&body=" + encodeURIComponent("What I liked:\n\nWhat I would change:\n");
  }
  function apply(d) {
    design = d;
    put(local, KEY, d);
    root.dataset.design = d;
    root.classList.toggle("night", d === "2");
    root.classList.toggle("rel", d === "3");
    var bar = document.querySelector('meta[name="theme-color"]');
    if (bar) bar.content = BAR[d];
    links();
  }
  apply(design);
  addEventListener("pageshow", function (e) { if (e.persisted && !home) apply(saved()); });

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
      bar.innerHTML = "<span>Which design?</span>" + [1, 2, 3].map(function (n) {
        return '<a data-design-pick="' + n + '" href="' + (home ? base + HOMES[n] : "?design=" + n) + '" aria-label="Design ' + n + ", " + NAMES[n] + '">' + n + "</a>";
      }).join("") + '<a class="go" rel="noopener">Pick this</a><button type="button" aria-label="Hide this bar">✕</button>';
      bar.addEventListener("click", function (e) {
        var a = e.target.closest("[data-design-pick]");
        if (e.target.closest("button")) { bar.remove(); put(session, HIDE, "1"); }
        else if (a && !home && !e.ctrlKey && !e.metaKey && !e.shiftKey) { e.preventDefault(); apply(a.dataset.designPick); }
      });
      document.body.append(bar);
    }
    links();
  });
})();
