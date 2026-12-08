"use strict";

(() => {
  /* ------------------------------------------------------------------------
     1. Interactive Privacy-First .env Generator (100% Client-Side)
     ------------------------------------------------------------------------ */
  const form = document.getElementById("env-builder-form");
  const previewEl = document.getElementById("env-live-preview");
  const copyEnvBtn = document.getElementById("btn-copy-env");
  const downloadEnvBtn = document.getElementById("btn-download-env");
  const resetEnvBtn = document.getElementById("btn-reset-env");

  const fields = {
    botToken: document.getElementById("f-bot-token"),
    adminUsers: document.getElementById("f-admin-users"),
    apiId: document.getElementById("f-api-id"),
    apiHash: document.getElementById("f-api-hash"),
    reqChannel: document.getElementById("f-req-channel"),
    reqChannelName: document.getElementById("f-req-channel-name"),
    reqChannelUrl: document.getElementById("f-req-channel-url"),
    hdHeight: document.getElementById("f-hd-height"),
    useAria2: document.getElementById("f-use-aria2")
  };

  function cleanVal(input) {
    return input ? input.value.replace(/[\r\n]+/g, "").trim() : "";
  }

  function escapeHtml(str) {
    return str
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  function buildEnvLines() {
    const botToken = cleanVal(fields.botToken);
    const adminUsers = cleanVal(fields.adminUsers);
    const apiId = cleanVal(fields.apiId);
    const apiHash = cleanVal(fields.apiHash);
    const reqChannel = cleanVal(fields.reqChannel);
    const reqChannelName = cleanVal(fields.reqChannelName);
    const reqChannelUrl = cleanVal(fields.reqChannelUrl);
    const hdHeight = fields.hdHeight ? fields.hdHeight.value : "720";
    const useAria2 = fields.useAria2 ? fields.useAria2.checked : true;

    // Auto-derive t.me URL if @channel is entered and custom URL is empty
    let derivedUrl = reqChannelUrl;
    if (!derivedUrl && reqChannel.startsWith("@") && reqChannel.length > 1) {
      derivedUrl = `https://t.me/${reqChannel.slice(1)}`;
    }

    const lines = [
      { type: "comment", text: "# === 𝑨𝒕𝒉𝒆𝒆𝒓 TG Media Bot — .env ===" },
      { type: "comment", text: "# تم التوليد محليا داخل متصفحك (100% Client-Side)" },
      { type: "kv", key: "BOT_TOKEN", val: botToken || "123456789:ABC-replace-with-your-token" },
      { type: "kv", key: "ALLOWED_USERS", val: "" },
      { type: "kv", key: "ADMIN_USERS", val: adminUsers },
      { type: "blank" },
      { type: "comment", text: "# Local Bot API (اختياري لرفع ملفات حتى 2 GB مع Docker)" },
      apiId
        ? { type: "kv", key: "TELEGRAM_API_ID", val: apiId }
        : { type: "comment", text: "# TELEGRAM_API_ID=12345678" },
      apiHash
        ? { type: "kv", key: "TELEGRAM_API_HASH", val: apiHash }
        : { type: "comment", text: "# TELEGRAM_API_HASH=your_api_hash_here" },
      { type: "blank" },
      { type: "comment", text: "# الاشتراك الإجباري (اختياري — يمكن تعديله لحظيا عبر /channel)" },
      reqChannel
        ? { type: "kv", key: "REQUIRED_CHANNEL", val: reqChannel }
        : { type: "comment", text: "# REQUIRED_CHANNEL=@your_channel" },
      reqChannelName
        ? { type: "kv", key: "REQUIRED_CHANNEL_NAME", val: reqChannelName }
        : { type: "comment", text: "# REQUIRED_CHANNEL_NAME=✦ القناة الرسمية ✦" },
      derivedUrl
        ? { type: "kv", key: "REQUIRED_CHANNEL_URL", val: derivedUrl }
        : { type: "comment", text: "# REQUIRED_CHANNEL_URL=https://t.me/your_channel" },
      { type: "blank" },
      { type: "comment", text: "# محرك السرعة القصوى والجودة الافتراضية" },
      { type: "kv", key: "HD_HEIGHT", val: hdHeight },
      { type: "kv", key: "MAX_HEIGHT", val: "2160" },
      { type: "kv", key: "USE_ARIA2", val: useAria2 ? "true" : "false" },
      { type: "kv", key: "ARIA2_CONNECTIONS", val: "16" },
      { type: "kv", key: "CONCURRENT_FRAGMENTS", val: "16" },
      { type: "kv", key: "TRANSCODE", val: "never" },
      { type: "kv", key: "PROGRESS_INTERVAL", val: "3" }
    ];

    return lines;
  }

  let currentEnvText = "";

  function renderEnvPreview() {
    if (!previewEl) return;
    const lines = buildEnvLines();

    currentEnvText = lines
      .map((line) => {
        if (line.type === "blank") return "";
        if (line.type === "comment") return line.text;
        return `${line.key}=${line.val}`;
      })
      .join("\n") + "\n";

    previewEl.innerHTML = lines
      .map((line) => {
        if (line.type === "blank") return "";
        if (line.type === "comment") {
          return `<span class="c-comment">${escapeHtml(line.text)}</span>`;
        }
        return `<span class="c-key">${escapeHtml(line.key)}</span>=<span class="c-val">${escapeHtml(line.val)}</span>`;
      })
      .join("\n");
  }

  if (form) {
    form.addEventListener("input", renderEnvPreview);
    form.addEventListener("change", renderEnvPreview);
    renderEnvPreview();
  }

  async function copyRaw(text) {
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

  function flashBtn(btn, doneText) {
    const label = btn.querySelector(".copy-label") || btn;
    if (!btn.dataset.originalLabel) {
      btn.dataset.originalLabel = label.textContent.trim();
    }
    btn.classList.add("is-copied");
    label.textContent = doneText;
    clearTimeout(btn._flashTimer);
    btn._flashTimer = setTimeout(() => {
      btn.classList.remove("is-copied");
      label.textContent = btn.dataset.originalLabel;
    }, 1800);
  }

  if (copyEnvBtn) {
    copyEnvBtn.addEventListener("click", async () => {
      try {
        await copyRaw(currentEnvText);
        flashBtn(copyEnvBtn, "تم نسخ .env ✓");
      } catch {
        // Ignore clipboard denial
      }
    });
  }

  if (downloadEnvBtn) {
    downloadEnvBtn.addEventListener("click", () => {
      const blob = new Blob([currentEnvText], { type: "text/plain;charset=utf-8" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = ".env";
      document.body.appendChild(a);
      a.click();
      document.body.removeChild(a);
      setTimeout(() => URL.revokeObjectURL(url), 1000);
      flashBtn(downloadEnvBtn, "تم تنزيل .env ✓");
    });
  }

  if (resetEnvBtn && form) {
    resetEnvBtn.addEventListener("click", () => {
      form.reset();
      if (fields.hdHeight) fields.hdHeight.value = "720";
      if (fields.useAria2) fields.useAria2.checked = true;
      renderEnvPreview();
    });
  }

  /* ------------------------------------------------------------------------
     2. Platform Setup Guides Tab Switcher (Native / Docker / Manual Rust)
     ------------------------------------------------------------------------ */
  const guideTabs = Array.from(document.querySelectorAll("[data-guide-tab]"));
  const guidePanels = Array.from(document.querySelectorAll("[data-guide-panel]"));

  function activateGuide(id) {
    guideTabs.forEach((tab) => {
      const active = tab.dataset.guideTab === id;
      tab.setAttribute("aria-selected", active ? "true" : "false");
      tab.setAttribute("tabindex", active ? "0" : "-1");
    });
    guidePanels.forEach((panel) => {
      panel.classList.toggle("is-active", panel.dataset.guidePanel === id);
    });
  }

  guideTabs.forEach((tab, idx) => {
    tab.addEventListener("click", () => activateGuide(tab.dataset.guideTab));
    tab.addEventListener("keydown", (e) => {
      if (e.key === "ArrowLeft") {
        e.preventDefault();
        const next = guideTabs[(idx + 1) % guideTabs.length];
        next.focus();
        activateGuide(next.dataset.guideTab);
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        const prev = guideTabs[(idx - 1 + guideTabs.length) % guideTabs.length];
        prev.focus();
        activateGuide(prev.dataset.guideTab);
      } else if (e.key === "Home") {
        e.preventDefault();
        guideTabs[0].focus();
        activateGuide(guideTabs[0].dataset.guideTab);
      } else if (e.key === "End") {
        e.preventDefault();
        const last = guideTabs[guideTabs.length - 1];
        last.focus();
        activateGuide(last.dataset.guideTab);
      }
    });
  });
})();
