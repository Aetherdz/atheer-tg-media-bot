"use strict";

(() => {
  /* ------------------------------------------------------------------------
     1. Copy-to-clipboard helper (modern Clipboard API + execCommand fallback)
     ------------------------------------------------------------------------ */
  async function copyText(text) {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(text);
      return;
    }
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.setAttribute("readonly", "");
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    ta.select();
    document.execCommand("copy");
    document.body.removeChild(ta);
  }

  function flashCopied(btn) {
    const labelEl = btn.querySelector(".copy-label") || btn;
    if (!btn.dataset.originalLabel) {
      btn.dataset.originalLabel = labelEl.textContent.trim();
    }
    btn.classList.add("is-copied");
    labelEl.textContent = "تم النسخ ✓";
    clearTimeout(btn._copyTimer);
    btn._copyTimer = setTimeout(() => {
      btn.classList.remove("is-copied");
      labelEl.textContent = btn.dataset.originalLabel;
    }, 1800);
  }

  document.querySelectorAll("[data-copy], [data-copy-target]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      let text = btn.getAttribute("data-copy");
      const targetId = btn.getAttribute("data-copy-target");
      if (!text && targetId) {
        const el = document.getElementById(targetId);
        if (el) text = el.textContent.trim();
      }
      if (!text) return;
      try {
        await copyText(text);
        flashCopied(btn);
      } catch {
        // Silent fallback if clipboard permissions are blocked
      }
    });
  });

  /* ------------------------------------------------------------------------
     2. One-Line Automated Installer Mode Switcher (Hero + Deploy sections)
     ------------------------------------------------------------------------ */
  const INSTALL_MODES = {
    auto: {
      cmd: "curl -fsSL https://raw.githubusercontent.com/Aetherdz/atheer-tg-media-bot/main/install.sh | bash",
      note: "يكتشف Docker أو لوحات الاستضافة مثل atlair.gg تلقائياً ويجهّز .env وجميع الأدوات."
    },
    docker: {
      cmd: "curl -fsSL https://raw.githubusercontent.com/Aetherdz/atheer-tg-media-bot/main/install.sh | bash -s -- --docker",
      note: "ينشر البوت مع خادم Local Bot API لرفع ملفات حتى 2 GB ومشاركة القرص بدون نسخ HTTP."
    },
    native: {
      cmd: "curl -fsSL https://raw.githubusercontent.com/Aetherdz/atheer-tg-media-bot/main/install.sh | bash -s -- --native",
      note: "تشغيل مباشر بدون Docker مخصّص للوحات الألعاب والـ VPS مثل atlair.gg."
    }
  };

  function setInstallerMode(mode) {
    const spec = INSTALL_MODES[mode];
    if (!spec) return;
    document.querySelectorAll("[data-installer-card]").forEach((card) => {
      card.querySelectorAll("[data-inst-mode]").forEach((tab) => {
        tab.setAttribute("aria-selected", tab.dataset.instMode === mode ? "true" : "false");
      });
      const cmdEl = card.querySelector("[data-inst-cmd]");
      const noteEl = card.querySelector("[data-inst-note]");
      const copyBtn = card.querySelector("[data-inst-copy]");
      if (cmdEl) cmdEl.textContent = spec.cmd;
      if (noteEl) noteEl.textContent = spec.note;
      if (copyBtn) copyBtn.setAttribute("data-copy", spec.cmd);
    });
  }

  document.querySelectorAll("[data-inst-mode]").forEach((tab) => {
    tab.addEventListener("click", () => {
      setInstallerMode(tab.dataset.instMode);
    });
  });

  /* ------------------------------------------------------------------------
     3. Interactive 4-Tab Telegram Live Showcase
     ------------------------------------------------------------------------ */
  const showcaseTabs = Array.from(document.querySelectorAll("[data-tg-tab]"));
  const showcasePanels = Array.from(document.querySelectorAll("[data-tg-panel]"));
  const toastEl = document.getElementById("tg-toast");
  let toastTimer = null;

  function showTgToast(message, isSuccess) {
    if (!toastEl) return;
    toastEl.textContent = message;
    toastEl.classList.toggle("is-success", Boolean(isSuccess));
    toastEl.classList.add("is-visible");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => {
      toastEl.classList.remove("is-visible");
    }, 2600);
  }

  function activateShowcaseTab(tabId) {
    showcaseTabs.forEach((tab) => {
      const selected = tab.dataset.tgTab === tabId;
      tab.setAttribute("aria-selected", selected ? "true" : "false");
      tab.setAttribute("tabindex", selected ? "0" : "-1");
    });
    showcasePanels.forEach((panel) => {
      panel.classList.toggle("is-active", panel.dataset.tgPanel === tabId);
    });
    if (tabId === "progress") {
      startProgressLoop();
    } else {
      stopProgressLoop();
    }
  }

  showcaseTabs.forEach((tab, idx) => {
    tab.addEventListener("click", () => activateShowcaseTab(tab.dataset.tgTab));
    tab.addEventListener("keydown", (e) => {
      if (e.key === "ArrowDown" || e.key === "ArrowLeft") {
        e.preventDefault();
        const next = showcaseTabs[(idx + 1) % showcaseTabs.length];
        next.focus();
        activateShowcaseTab(next.dataset.tgTab);
      } else if (e.key === "ArrowUp" || e.key === "ArrowRight") {
        e.preventDefault();
        const prev = showcaseTabs[(idx - 1 + showcaseTabs.length) % showcaseTabs.length];
        prev.focus();
        activateShowcaseTab(prev.dataset.tgTab);
      }
    });
  });

  // Interactive inline keyboard buttons inside the simulated Telegram chat
  document.querySelectorAll("[data-tg-action]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const msg = btn.getAttribute("data-tg-action");
      const ok = btn.hasAttribute("data-tg-success");
      if (msg) showTgToast(msg, ok);
    });
  });

  /* ------------------------------------------------------------------------
     4. Tab 4 Live 12-Cell Progress Bar Simulator & Mandatory Sub Switch
     ------------------------------------------------------------------------ */
  const barEl = document.getElementById("demo-progress-bar");
  const pctEl = document.getElementById("demo-progress-pct");
  const stageEl = document.getElementById("demo-progress-stage");
  const detailEl = document.getElementById("demo-progress-detail");
  const subStatusEl = document.getElementById("demo-progress-sub");
  const replayBtn = document.getElementById("demo-progress-replay");
  const toggleViewButtons = document.querySelectorAll("[data-tab4-view]");
  const progressCardWrap = document.getElementById("tab4-progress-view");
  const subCardWrap = document.getElementById("tab4-sub-view");

  const FRAMES = [
    { pct: 0,   stage: "فـحـص الـرابـط",         detail: "Deno JIT • استخراج المسارات",             sub: "جـاري الـتـحـضـيـر" },
    { pct: 18,  stage: "جـاري الـتـحـمـيـل",     detail: "16x aria2c • 74.2 MB/s • 218 MB / 1.18 GB", sub: "جـاري الـتـحـمـيـل" },
    { pct: 42,  stage: "جـاري الـتـحـمـيـل",     detail: "16x aria2c • 92.6 MB/s • 508 MB / 1.18 GB", sub: "جـاري الـتـحـمـيـل" },
    { pct: 68,  stage: "جـاري الـتـحـمـيـل",     detail: "16x aria2c • 96.4 MB/s • 822 MB / 1.18 GB", sub: "جـاري الـتـحـمـيـل" },
    { pct: 91,  stage: "جـاري الـتـحـمـيـل",     detail: "16x aria2c • 94.1 MB/s • 1.07 GB / 1.18 GB", sub: "جـاري الـدمـج بدون ترميز" },
    { pct: 100, stage: "جـاري الـرفـع الـسـريـع...", detail: "LOCAL_API_SHARED_FILES • /data/tmp (صفر نسخ)", sub: "تـم الـتـجـهـيـز لـتـيـلـيـجـرام" }
  ];

  function render12CellBar(pct) {
    const filled = Math.round((Math.min(100, Math.max(0, pct)) / 100) * 12);
    return "▰".repeat(filled) + "▱".repeat(12 - filled);
  }

  let frameIdx = 2;
  let progressTimer = null;

  function paintFrame(idx) {
    const f = FRAMES[idx];
    if (!f || !barEl) return;
    barEl.textContent = render12CellBar(f.pct);
    if (pctEl) pctEl.textContent = `${f.pct}%`;
    if (stageEl) stageEl.textContent = `${f.stage}.`;
    if (detailEl) detailEl.textContent = f.detail;
    if (subStatusEl) subStatusEl.textContent = `${f.sub}.`;
  }

  function startProgressLoop() {
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      paintFrame(3);
      return;
    }
    stopProgressLoop();
    paintFrame(frameIdx);
    progressTimer = setInterval(() => {
      frameIdx = (frameIdx + 1) % FRAMES.length;
      paintFrame(frameIdx);
    }, 1500);
  }

  function stopProgressLoop() {
    if (progressTimer) {
      clearInterval(progressTimer);
      progressTimer = null;
    }
  }

  if (replayBtn) {
    replayBtn.addEventListener("click", () => {
      activateShowcaseTab("progress");
      if (progressCardWrap && subCardWrap) {
        progressCardWrap.hidden = false;
        subCardWrap.hidden = true;
        toggleViewButtons.forEach((b) => b.classList.toggle("is-active", b.dataset.tab4View === "progress"));
      }
      frameIdx = 0;
      paintFrame(0);
      startProgressLoop();
    });
  }

  toggleViewButtons.forEach((btn) => {
    btn.addEventListener("click", () => {
      activateShowcaseTab("progress");
      const view = btn.dataset.tab4View;
      toggleViewButtons.forEach((b) => b.classList.toggle("is-active", b === btn));
      if (progressCardWrap && subCardWrap) {
        const showSub = view === "sub";
        progressCardWrap.hidden = showSub;
        subCardWrap.hidden = !showSub;
      }
    });
  });

  // Paint initial frame so Tab 4 is immediately populated
  paintFrame(frameIdx);

  /* ------------------------------------------------------------------------
     5. Mobile Navigation Drawer
     ------------------------------------------------------------------------ */
  const menuBtn = document.getElementById("menu-toggle");
  const drawer = document.getElementById("mobile-drawer");

  function setDrawerOpen(open) {
    if (!menuBtn || !drawer) return;
    drawer.classList.toggle("is-open", open);
    menuBtn.setAttribute("aria-expanded", open ? "true" : "false");
  }

  if (menuBtn && drawer) {
    menuBtn.addEventListener("click", () => {
      const isOpen = drawer.classList.contains("is-open");
      setDrawerOpen(!isOpen);
    });
    drawer.querySelectorAll("a").forEach((link) => {
      link.addEventListener("click", () => setDrawerOpen(false));
    });
    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape") setDrawerOpen(false);
    });
  }
})();
