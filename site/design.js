/* Dark colours when the system asks for them, and the menu on small screens. Nothing is stored.
   Loaded in <head> before the styles are used, so a page never flashes in the wrong colours. */
(function () {
  "use strict";
  var root = document.documentElement, base = document.currentScript.src.replace(/design\.js.*$/, "");
  var system = matchMedia("(prefers-color-scheme: dark)");
  function shade() {
    var bar = document.querySelector('meta[name="theme-color"]');
    root.classList.toggle("dark", system.matches);
    if (bar) bar.content = system.matches ? "#0b0e14" : "#ffffff";
  }
  root.classList.add("js");
  root.dataset.page = location.href.slice(base.length).split(/[/?#]/)[0] || "home";
  shade();
  if (system.addEventListener) system.addEventListener("change", shade);

  document.addEventListener("DOMContentLoaded", function () {
    var menu = document.querySelector(".top .menu"), top = document.querySelector(".top");
    if (!menu) return;
    function open(on) {
      top.classList.toggle("open", on);
      menu.setAttribute("aria-expanded", String(on));
    }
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
  });
})();
