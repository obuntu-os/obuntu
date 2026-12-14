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

  /* Architecture-aware direct ISO download links */
  (async function(){
    var hero = document.getElementById("dl-hero");
    var primary = document.getElementById("dl-primary");
    if (!hero && !primary) return;
    var D = "https://github.com/Jordan-Hall/obuntu/releases/latest/download/";
    var ua = navigator.userAgent;
    var kind = "x86";
    if (/Macintosh|Mac OS X/.test(ua) && !/iPhone|iPad/.test(ua)) kind = "mac";
    try {
      var h = await (navigator.userAgentData && navigator.userAgentData.getHighEntropyValues(["architecture"]));
      if (h && h.architecture === "arm" && kind !== "mac") kind = "arm";
      if (h && h.architecture === "x86" && kind === "mac") kind = "x86";
    } catch (e) {}
    if (/aarch64|arm64/i.test(ua) && kind === "x86") kind = "arm";
    var opts = {
      x86: ["obuntu-26.04.1-amd64.iso", "Download for PC", "1.9", "For Intel and AMD machines. Pick another build below if you need a different platform."],
      mac: ["obuntu-26.04.1-arm64.iso", "Download for Mac", "2.1", "ARM64 ISO for UTM, Parallels Desktop or VMware Fusion on Apple silicon."],
      arm: ["obuntu-26.04.1-arm64.iso", "Download for ARM", "2.1", "For 64-bit UEFI ARM laptops and servers."]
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
