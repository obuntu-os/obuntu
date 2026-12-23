(function(){
  "use strict";

  /* Feature list on phones: names and badges first, tap one for the details. */
  if (window.matchMedia && matchMedia("(max-width: 680px)").matches) {
    document.querySelectorAll(".fs-table tbody tr[id]").forEach(function(tr){
      var th = tr.querySelector("th"), b = document.createElement("button");
      if (!th || th.querySelector("a,button")) return;
      b.type = "button";
      b.append.apply(b, Array.from(th.childNodes));
      th.append(b);
      tr.classList.add("fold");
      function show(on){ tr.classList.toggle("shown", on); b.setAttribute("aria-expanded", String(on)); }
      show("#" + tr.id === location.hash);
      b.addEventListener("click", function(){ show(!tr.classList.contains("shown")); });
    });
    if (location.hash.length > 1) {
      var hit = document.getElementById(decodeURIComponent(location.hash.slice(1)));
      if (hit) hit.scrollIntoView();
    }
  }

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
      var desc = (document.querySelector('meta[name="description"]') || {}).content || "Obuntu: Built for you. Ready for work.";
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

  /* Generic accessible tab groups. Groups may nest: each tab and panel belongs to its nearest [data-tabs]. */
  document.querySelectorAll("[data-tabs]").forEach(function(group){
    var own = function(sel){
      return Array.prototype.filter.call(group.querySelectorAll(sel), function(el){
        return el.parentNode.closest("[data-tabs]") === group;
      });
    };
    var tabs = own('[role="tab"]');
    var panels = own('[role="tabpanel"]');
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
    tabs.forEach(function(t, i){
      t.addEventListener("click", function(){ activate(t.dataset.tab); });
      t.addEventListener("keydown", function(e){
        var n = tabs.length, j = -1;
        if (e.key === "ArrowRight" || e.key === "ArrowDown") j = (i + 1) % n;
        else if (e.key === "ArrowLeft" || e.key === "ArrowUp") j = (i - 1 + n) % n;
        else if (e.key === "Home") j = 0;
        else if (e.key === "End") j = n - 1;
        if (j < 0) return;
        e.preventDefault();
        activate(tabs[j].dataset.tab);
        tabs[j].focus();
      });
    });
    var current = tabs.filter(function(t){ return t.getAttribute("aria-selected") === "true"; })[0] || tabs[0];
    if (current) activate(current.dataset.tab);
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
    /* ISOs live on assets.obuntu.dev only: they are over GitHub's 2 GiB per-file limit. */
    var D = "https://assets.obuntu.dev/iso/latest/";
    if (!hero && !primary) { showIsoSizes(D); return; }

    var opts = {
      x86: ["obuntu-26.04.1-amd64.iso", "Download Obuntu (PC)", "Obuntu Intel & AMD 64-bit ISO. Pick another build below if you need ARM64 or Apple silicon."],
      mac: ["obuntu-26.04.1-arm64.iso", "Download Obuntu (Mac)", "Obuntu ARM64 ISO for Apple silicon VMs, or use the 109 KB native Try Obuntu Mac app below."],
      arm: ["obuntu-26.04.1-arm64.iso", "Download Obuntu (ARM64)", "Obuntu for 64-bit UEFI ARM laptops, servers and VMs."]
    }[kind];

    var known = document.querySelector('[data-iso-size="' + opts[0] + '"]');
    var sizeTag = ' <span class="sz" data-iso-size="' + opts[0] + '">' + (known ? known.innerHTML : "") + "</span>";
    if (primary) {
      primary.href = D + opts[0];
      primary.innerHTML = opts[1] + sizeTag;
    }
    var hint = document.getElementById("dl-hint");
    if (hint) hint.textContent = opts[2];
    if (hero) {
      hero.href = D + opts[0];
      hero.setAttribute("download", "");
      hero.innerHTML = opts[1] + sizeTag;
    }
    var rec = document.querySelector('.dl li[data-arch="' + kind + '"]');
    if (rec) rec.classList.add("rec");
    showIsoSizes(D);
  })();

  /* Ask the download server how big each ISO is, so a new release never leaves an old size here.
     If that fails, the size stamped into the page when the site was built stays. */
  function showIsoSizes(base) {
    var tags = document.querySelectorAll("[data-iso-size]"), byFile = {};
    tags.forEach(function(el){
      var f = el.getAttribute("data-iso-size");
      (byFile[f] = byFile[f] || []).push(el);
    });
    Object.keys(byFile).forEach(function(f){
      fetch(base + f, { method: "HEAD" }).then(function(r){
        var bytes = r.ok ? Number(r.headers.get("content-length")) : 0;
        if (!(bytes > 0)) return;
        /* Downloads that a release may not have yet stay hidden until the file is really there. */
        document.querySelectorAll('[data-iso-pending="' + f + '"]').forEach(function(el){ el.hidden = false; });
        byFile[f].forEach(function(el){ el.textContent = (bytes / 1e9).toFixed(1) + "\u00a0GB"; });
      }).catch(function(){});
    });
  }
})();
