(function(){
  "use strict";

  /* Copy buttons */
  document.querySelectorAll(".copy").forEach(function(b){
    b.addEventListener("click", function(){
      var src = b.dataset.copy ? document.getElementById(b.dataset.copy) : (b.closest(".check") || b.parentNode).querySelector("code");
      if (!src) return;
      var done = function(){
        b.textContent = "Copied";
        b.classList.add("done");
        setTimeout(function(){ b.textContent = "Copy"; b.classList.remove("done"); }, 1600);
      };
      if (navigator.clipboard && navigator.clipboard.writeText){
        navigator.clipboard.writeText(src.textContent).then(done, function(){});
      }
    });
  });

  /* Zero-tracking Share & Copy Page Link buttons */
  document.querySelectorAll("[data-share-page]").forEach(function(b){
    b.addEventListener("click", function(){
      var url = (document.querySelector('link[rel="canonical"]') || {}).href || location.href;
      var title = document.title;
      var desc = (document.querySelector('meta[name="description"]') || {}).content || "Obuntu — Built for you. Approved for work.";
      if (navigator.share) {
        navigator.share({ title: title, text: desc, url: url }).catch(function(){});
      } else if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(url).then(function(){
          var o = b.textContent; b.textContent = "Copied link"; b.classList.add("done");
          setTimeout(function(){ b.textContent = o; b.classList.remove("done"); }, 1600);
        }, function(){});
      }
    });
  });
  document.querySelectorAll("[data-copy-page]").forEach(function(b){
    b.addEventListener("click", function(){
      var url = (document.querySelector('link[rel="canonical"]') || {}).href || location.href;
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(url).then(function(){
          var o = b.textContent; b.textContent = "Copied"; b.classList.add("done");
          setTimeout(function(){ b.textContent = o; b.classList.remove("done"); }, 1600);
        }, function(){});
      }
    });
  });

  /* Generic accessible tab groups */
  document.querySelectorAll("[data-tabs]").forEach(function(group){
    var tabs = group.querySelectorAll('[role="tab"]');
    var panels = group.querySelectorAll('[role="tabpanel"]');
    function activate(id){
      tabs.forEach(function(t){
        var on = t.dataset.tab === id;
        t.setAttribute("aria-selected", on ? "true" : "false");
        t.tabIndex = on ? 0 : -1;
      });
      panels.forEach(function(p){
        p.hidden = p.dataset.panel !== id;
      });
    }
    tabs.forEach(function(t){
      t.addEventListener("click", function(){ activate(t.dataset.tab); });
    });
  });

  /* OS + architecture detection for ISO buttons and native Try runner tabs */
  (async function(){
    var ua = navigator.userAgent;
    var isMac = /Macintosh|Mac OS X/.test(ua) && !/iPhone|iPad/.test(ua);
    var isWin = /Windows/i.test(ua);
    var kind = isMac ? "mac" : "x86";
    var osTab = isMac ? "mac" : (isWin ? "win" : "linux");

    try {
      var h = await (navigator.userAgentData && navigator.userAgentData.getHighEntropyValues(["architecture"]));
      if (h && h.architecture === "arm" && !isMac) kind = "arm";
      if (h && h.architecture === "x86" && isMac) kind = "x86";
    } catch (e) {}
    if (/aarch64|arm64/i.test(ua) && kind === "x86") kind = "arm";

    /* Auto-select visitor's OS in native Try Obuntu runner widget */
    document.querySelectorAll('[data-tabs="os-runner"]').forEach(function(group){
      var match = group.querySelector('[role="tab"][data-tab="' + osTab + '"]');
      if (match) match.click();
    });
    var recRunner = document.querySelector('[data-try-os="' + osTab + '"]');
    if (recRunner) recRunner.classList.add("featured");

    var hero = document.getElementById("dl-hero");
    var primary = document.getElementById("dl-primary");
    if (!hero && !primary) return;

    var D = "https://github.com/obuntu-os/obuntu/releases/latest/download/";
    var opts = {
      x86: ["obuntu-26.04.1-amd64.iso", "Download Obuntu (PC)", "1.9", "Obuntu Intel & AMD 64-bit ISO. Pick another build below if you need ARM64 or Apple silicon."],
      mac: ["obuntu-26.04.1-arm64.iso", "Download Obuntu (Mac)", "2.1", "Obuntu ARM64 ISO for Apple silicon VMs, or use the 109 KB native Try Obuntu Mac app above."],
      arm: ["obuntu-26.04.1-arm64.iso", "Download Obuntu (ARM64)", "2.1", "Obuntu for 64-bit UEFI ARM laptops, servers and VMs."]
    }[kind];

    if (primary) {
      primary.href = D + opts[0];
      primary.innerHTML = opts[1] + ' <span class="sz">' + opts[2] + "&nbsp;GB</span>";
    }
    var hint = document.getElementById("dl-hint");
    if (hint) hint.textContent = opts[3];
    if (hero) {
      hero.href = D + opts[0];
      hero.setAttribute("download", "");
      hero.innerHTML = opts[1] + ' <span class="sz">' + opts[2] + "&nbsp;GB</span>";
    }
    var rec = document.querySelector('.dl li[data-arch="' + kind + '"]');
    if (rec) rec.classList.add("rec");
  })();
})();
