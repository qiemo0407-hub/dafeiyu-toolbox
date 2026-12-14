// 大肥鱼工具箱 2.5.0 · Windows 版渲染进程
const $ = (id) => document.getElementById(id);
const api = window.chumo;

// ---------- 全局状态 ----------
const state = {
  settings: null,
  info: null,          // B 站解析结果
  probing: false,
  batchMode: false,    // 批量解析模式开关
  batchItems: [],      // [{input, status:'probing'|'ok'|'err', info, error, checked}]
  audioOnly: false,
  audioFormat: "m4a",
  loggedIn: false,
  loginName: null,
  tasks: [],
  extractQueue: [],    // 路径数组
  extractFormat: "m4a",
  extractJobs: [],
  unlockQueue: [],
  unlockJobs: [],
  convertQueue: [],
  convertKind: "audio",
  convertJobs: [],
  bpmFile: null,
  bpmTaps: [],
};

const PAGE_META = {
  home: ["首页", "全本地 · 开箱即用"],
  parse: ["视频解析", "B 站链接粘贴即解析，登录后可拿更高画质"],
  extract: ["音频提取", "从本地视频里把音轨扒出来"],
  unlock: ["音频解锁", "网易云 .ncm 一键解回 MP3 / FLAC，全程本地"],
  convert: ["格式转换", "图片 / 音频互转，全部本地"],
  bpm: ["BPM 测速", "测音频的节拍速度，可手动打点校准"],
  mix: ["混音助手", "按曲速算延迟 / 混响 / 压缩 / 预延迟参数"],
};

// ---------- toast ----------
let toastTimer = null;
function toast(msg) {
  let el = $("toast");
  if (!el) {
    el = document.createElement("div");
    el.id = "toast";
    document.body.appendChild(el);
  }
  el.textContent = msg;
  el.classList.add("show");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.remove("show"), 3200);
}

function fmtSize(n) {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let v = n, i = 0;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  return `${v >= 100 ? Math.round(v) : v.toFixed(1)} ${units[i]}`;
}

// ---------- 页面切换 ----------
function goto(page) {
  document.querySelectorAll(".nav-item").forEach(b =>
    b.classList.toggle("active", b.dataset.page === page));
  document.querySelectorAll(".page").forEach(p => {
    p.hidden = p.id !== `page-${page}`;
  });
  const [title, sub] = PAGE_META[page];
  $("page-title").textContent = title;
  $("page-subtitle").textContent = sub;
}
document.querySelectorAll(".nav-item").forEach(b =>
  b.addEventListener("click", () => goto(b.dataset.page)));
document.querySelectorAll("[data-goto]").forEach(b =>
  b.addEventListener("click", () => goto(b.dataset.goto)));

// ---------- 视频解析 ----------
$("url-input").focus();

// ---------- 初始化与设置同步 ----------
async function init() {
  state.settings = await api.settingsGet();
  state.audioOnly = Boolean(state.settings.audioOnly);
  state.audioFormat = state.settings.audioFormat || "m4a";
  syncSettingsForm();
  applyAppearanceSettings();
  setConvertKind(state.convertKind);

  $("mode-audio").classList.toggle("active", state.audioOnly);
  $("mode-video").classList.toggle("active", !state.audioOnly);
  $("audio-fmt-row").hidden = !state.audioOnly;
  syncAudioFormatControls();
  state.extractFormat = state.settings.extractFormat || "m4a";
  document.querySelectorAll(".extract-fmt .fmt-pill").forEach(p => {
    p.classList.toggle("active", p.dataset.xfmt === state.extractFormat);
  });
  $("ul-rename-meta").checked = state.settings.unlockRenameByMeta !== false;
  $("ul-export-cover").checked = Boolean(state.settings.unlockExportCover);
  if (state.settings.unlockOutputDir) $("ul-dir-label").textContent = state.settings.unlockOutputDir;

  const background = await api.appearanceGet();
  applyBackground(background);
  const env = await api.envInfo();
  updateEnvBadge(env);
  const login = await api.loginStatus();
  state.loggedIn = login.loggedIn;
  state.loginName = login.name || null;
  renderLoginState();
  await Promise.all([refreshRecent(), refreshDirStats()]);
}

function syncSettingsForm() {
  const s = state.settings;
  if (!s) return;
  $("set-theme").value = s.theme === "dark" ? "dark" : "light";
  $("set-download-dir").value = s.downloadDir || "";
  $("set-concurrent").value = s.maxConcurrent;
  $("set-new-task-position").value = s.newTaskPosition || "last";
  $("set-rate-limit").value = s.downloadRateLimitKB || 0;
  $("set-max-height").value = s.maxHeight || 2160;
  $("set-audio-format").value = s.audioFormat || "m4a";
  $("set-filename-template").value = s.filenameTemplate || "{title} [{bvid}].{format}";
  $("set-playlist").checked = Boolean(s.wholePlaylist);
  $("set-playlist-single-folder").checked = Boolean(s.playlistSingleFolder);
  $("set-stay-after-task").checked = Boolean(s.stayAfterTask);
  $("set-minimize-tray").checked = Boolean(s.minimizeToTray);
  $("set-clipboard-monitor").checked = Boolean(s.clipboardMonitor);
  $("set-auto-probe").checked = Boolean(s.autoProbeClipboard);
  $("set-notify").checked = Boolean(s.notifyOnComplete);
  $("set-sound").checked = Boolean(s.soundOnComplete);
  $("set-context-extract").checked = Boolean(s.contextExtract);
  $("set-context-convert-mp4").checked = Boolean(s.contextConvertMp4);
  $("set-hide-promotions").checked = Boolean(s.hidePromotions);
  $("set-background-overlay").value = s.backgroundOverlay;
  $("background-overlay-value").textContent = `${s.backgroundOverlay}%`;
  $("set-card-blur").value = s.cardBlur;
  $("card-blur-value").textContent = s.cardBlur;
  $("background-name").textContent = s.backgroundImageName ? `当前：${s.backgroundImageName}` : "当前使用默认背景";
  $("use-cookies").checked = Boolean(s.useCookies);
  $("cookie-browser").value = s.cookieBrowser || "chrome";
  $("cookie-browser-row").hidden = !s.useCookies;
  document.querySelectorAll(".rate-preset").forEach(b => b.classList.toggle("active", Number(b.dataset.rate) === Number(s.downloadRateLimitKB || 0)));
  updateSettingsLogin();
}

async function saveSettings(patch) {
  const result = await api.settingsSet(patch);
  state.settings = result.settings || result;
  if (result.error) toast(result.error);
  syncSettingsForm();
  applyAppearanceSettings();
  return result;
}

function applyAppearanceSettings() {
  const s = state.settings;
  if (!s) return;
  document.documentElement.dataset.theme = s.theme === "dark" ? "dark" : "light";
  document.documentElement.style.setProperty("--background-overlay-opacity", String((s.backgroundOverlay || 0) / 100));
  document.documentElement.style.setProperty("--card-blur", `${s.cardBlur || 0}px`);
  document.body.classList.toggle("hide-promotions", Boolean(s.hidePromotions));
}

function applyBackground(data) {
  const url = data && data.dataUrl ? `url("${data.dataUrl}")` : "none";
  document.documentElement.style.setProperty("--app-background-image", url);
  document.body.classList.toggle("has-custom-background", Boolean(data && data.dataUrl));
  const name = data && data.name;
  $("background-name").textContent = name ? `当前：${name}` : "当前使用默认背景";
  if (state.settings) state.settings.backgroundImageName = name || "";
}

async function refreshDirStats() {
  const stats = await api.downloadDirStats();
  $("set-download-dir-size").textContent = `已占用：${fmtSize(stats.size || 0)} · ${stats.files || 0} 个文件`;
}

function updateEnvBadge(env) {
  const badge = $("page-badge");
  if (env.ytdlp) {
    badge.textContent = "✓ 下载引擎就绪";
    badge.classList.remove("bad");
  } else {
    badge.textContent = "✗ 未找到 yt-dlp 引擎";
    badge.classList.add("bad");
  }
  const engines = [];
  engines.push(env.ytdlp ? `<b>yt-dlp</b> ${env.ytdlpVersion || "就绪"}` : "yt-dlp 缺失");
  engines.push(env.ffmpeg ? `<b>ffmpeg</b> 就绪` : "ffmpeg 缺失");
  $("set-engines").innerHTML = engines.join(" · ");
}

function renderLoginState() {
  const btn = $("login-btn");
  if (state.loggedIn) {
    btn.textContent = `🧑 ${state.loginName || "已登录"}`;
    btn.classList.add("logged");
    $("login-hint").hidden = true;
    $("login-user").hidden = true;
  } else {
    btn.textContent = "扫码登录 B 站";
    btn.classList.remove("logged");
    $("login-hint").hidden = false;
  }
  updateSettingsLogin();
}

function updateSettingsLogin() {
  $("set-login-state").textContent = state.loggedIn ? (state.loginName || "已登录") : "未登录";
  $("set-logout-btn").hidden = !state.loggedIn;
}

// ---------- 下载页 ----------
$("probe-btn").addEventListener("click", doProbe);
$("url-input").addEventListener("keydown", (e) => {
  if (e.key === "Enter") doProbe();
});

async function doProbe() {
  if (state.probing) return;
  const input = $("url-input").value;
  if (!input.trim()) { showMsg("先粘贴一个 B 站链接，或者 BV 号也行", "warn"); return; }
  state.probing = true;
  $("probe-btn").textContent = "解析中…";
  $("probe-btn").disabled = true;
  hideMsg();
  const r = await api.probe(input);
  state.probing = false;
  $("probe-btn").textContent = "解析";
  $("probe-btn").disabled = false;

  if (r.error) {
    state.info = null;
    showMsg(r.error, "error");
    updateDownloadUI();
    return;
  }
  state.info = r.info;
  // 默认选最高画质
  if (r.info.heights && r.info.heights.length) {
    const saved = state.settings.selectedHeight;
    const contains = r.info.heights.includes(saved);
    state.selectedHeight = contains ? saved : r.info.heights[0];
  }
  if (r.message) showMsg(r.message, "warn");
  updateDownloadUI();
}

// ---------- 批量解析（多条 B 站链接） ----------
$("batch-toggle").addEventListener("click", () => {
  state.batchMode = !state.batchMode;
  $("batch-panel").hidden = !state.batchMode;
  $("batch-toggle").classList.toggle("active", state.batchMode);
  if (state.batchMode) $("batch-input").focus();
});

function splitBatchLines(text) {
  // 按换行拆分，去掉空行和首尾空白；每行可能是链接、BV 号、av 号或分享文案。
  return String(text || "")
    .split(/\r?\n/)
    .map(s => s.trim())
    .filter(Boolean);
}

function renderBatchList() {
  const list = $("batch-list");
  const items = state.batchItems;
  const okCount = items.filter(i => i.status === "ok" && i.checked).length;
  $("batch-count").textContent = items.length ? `共 ${items.length} 条，已选 ${okCount} 条` : "";
  $("batch-download-btn").disabled = okCount === 0;
  if (!items.length) { list.innerHTML = ""; return; }
  list.innerHTML = "";
  for (let idx = 0; idx < items.length; idx++) {
    const it = items[idx];
    const row = document.createElement("div");
    row.className = `batch-item ${it.status}`;
    let title, meta, statusLabel;
    if (it.status === "probing") {
      title = esc(it.input); meta = "解析中…"; statusLabel = "解析中";
    } else if (it.status === "err") {
      title = esc(it.input); meta = esc(it.error || "解析失败"); statusLabel = "失败";
    } else {
      title = esc(it.info.title || "未命名");
      const parts = [];
      if (it.info.heights && it.info.heights.length) parts.push(qualityLabel(it.info.heights[0]));
      if (it.info.collection) parts.push(`合集·${it.info.collection.total || "?"}集`);
      else if (it.info.isPlaylist) parts.push(`${it.info.playlistCount}个`);
      meta = parts.join(" · ");
      statusLabel = "就绪";
    }
    row.innerHTML = `
      <input type="checkbox" class="b-check" data-idx="${idx}" ${it.checked ? "checked" : ""} ${it.status !== "ok" ? "disabled" : ""}>
      <span class="b-title" title="${esc(it.input)}">${title}</span>
      <span class="b-meta">${meta}</span>
      <span class="b-status ${it.status}">${statusLabel}</span>`;
    list.appendChild(row);
  }
  list.querySelectorAll(".b-check").forEach(cb => {
    cb.addEventListener("change", (e) => {
      const i = parseInt(e.target.dataset.idx, 10);
      if (state.batchItems[i]) state.batchItems[i].checked = e.target.checked;
      renderBatchList();
    });
  });
}

$("batch-probe-btn").addEventListener("click", async () => {
  const lines = splitBatchLines($("batch-input").value);
  if (!lines.length) { showMsg("请先在文本框里粘贴多条链接（每行一条）", "warn"); return; }
  hideMsg();
  state.batchItems = lines.map(input => ({ input, status: "probing", info: null, error: null, checked: true }));
  renderBatchList();
  $("batch-probe-btn").disabled = true;
  $("batch-probe-btn").textContent = "解析中…";
  const r = await api.probeBatch(lines);
  $("batch-probe-btn").disabled = false;
  $("batch-probe-btn").textContent = "批量解析";
  if (r.error) { showMsg(r.error, "error"); state.batchItems = []; renderBatchList(); return; }
  const results = r.results || [];
  state.batchItems = lines.map((input, i) => {
    const res = results[i] || { error: "无结果" };
    if (res.error) return { input, status: "err", info: null, error: res.error, checked: false };
    return { input, status: "ok", info: res.info, error: null, checked: true };
  });
  const failCount = state.batchItems.filter(i => i.status === "err").length;
  if (failCount) showMsg(`${state.batchItems.length - failCount} 条解析成功，${failCount} 条失败`, failCount === state.batchItems.length ? "error" : "warn");
  renderBatchList();
});

$("batch-download-btn").addEventListener("click", async () => {
  const selected = state.batchItems.filter(i => i.status === "ok" && i.checked);
  if (!selected.length) { showMsg("没有可下载的条目", "warn"); return; }
  const wholeCollection = $("batch-whole-collection").checked;
  const allPages = $("batch-all-pages").checked;
  const payloads = selected.map(it => ({
    webpage_url: it.info.webpage_url,
    title: it.info.title,
    input: it.input,
    audioOnly: state.audioOnly,
    audioFormat: state.audioFormat,
    selectedHeight: state.selectedHeight || 1080,
    wholePlaylist: state.settings.wholePlaylist,
    isPlaylist: it.info.isPlaylist,
    isMultiPage: it.info.isMultiPage,
    downloadAllPages: Boolean(allPages && it.info.isMultiPage),
    collectionTitle: it.info.collectionTitle,
    collection: it.info.collection || null,
    downloadCollection: Boolean(wholeCollection && it.info.collection),
    useCookies: $("use-cookies").checked,
    cookieBrowser: $("cookie-browser").value,
  }));
  const r = await api.downloadBatch(payloads);
  if (r.error) { showMsg(r.error, "error"); return; }
  toast(`已加入 ${r.added} 个下载任务`);
  if (r.errors && r.errors.length) {
    showMsg(`${r.errors.length} 条加入失败：${r.errors.map(e => e.error).join("；")}`, "warn");
  }
  if (!state.settings.stayAfterTask) $("task-list").scrollIntoView({ behavior: "smooth", block: "nearest" });
});

function showMsg(text, kind) {
  const el = $("probe-msg");
  el.textContent = text;
  el.className = `probe-msg ${kind}`;
  el.hidden = false;
}
function hideMsg() { $("probe-msg").hidden = true; }

function updateDownloadUI() {
  const info = state.info;
  $("info-card").hidden = !info;
  $("quality-card").hidden = !info || state.audioOnly;
  $("download-btn").disabled = !info;
  if (!info) return;

  $("info-title").textContent = info.title || "未命名";
  $("info-meta").textContent = `${info.uploader || "未知UP主"} · ${info.durationText}`;
  $("info-duration").textContent = info.durationText;
  if (info.thumbnail) $("info-thumb").src = info.thumbnail;
  else $("info-thumb").removeAttribute("src");

  const pl = $("playlist-hint");
  const collOpt = $("collection-option");
  const collText = $("collection-option-text");
  const collCheck = $("download-collection");
  const mpOpt = $("multipage-option");
  const mpText = $("multipage-option-text");
  const mpCheck = $("download-all-pages");
  if (info.collection) {
    // 单视频属于某个合集：提示并显示「下载整个合集」开关
    pl.hidden = false;
    const total = info.collection.total || info.collection.playlistCount || "";
    pl.textContent = `该视频属于合集「${info.collection.title}」${total ? `（共 ${total} 个视频）` : ""}`;
    collOpt.hidden = false;
    collText.textContent = total ? `下载整个合集（共 ${total} 个视频）` : `下载整个合集「${info.collection.title}」`;
    collCheck.checked = true;
    mpOpt.hidden = true;
  } else if (info.isMultiPage) {
    // 分P视频：默认只下第 1 P，可勾选下载全部
    pl.hidden = false;
    pl.textContent = `检测到分P视频，共 ${info.playlistCount} 个视频（默认只下载第 1 P）`;
    collOpt.hidden = true;
    mpOpt.hidden = false;
    mpText.textContent = `下载全部分P（共 ${info.playlistCount} 个）`;
    mpCheck.checked = false;
  } else if (info.isPlaylist) {
    pl.hidden = false;
    pl.textContent = `检测到合集 / 列表，共 ${info.playlistCount} 个视频`;
    collOpt.hidden = true;
    mpOpt.hidden = true;
  } else {
    pl.hidden = true;
    collOpt.hidden = true;
    mpOpt.hidden = true;
  }

  // 画质下拉
  const sel = $("quality-select");
  sel.innerHTML = "";
  for (const h of (info.heights || [])) {
    const o = document.createElement("option");
    o.value = h;
    o.textContent = qualityLabel(h);
    if (h === state.selectedHeight) o.selected = true;
    sel.appendChild(o);
  }
  if (!info.heights || !info.heights.length) {
    const o = document.createElement("option");
    o.value = 0; o.textContent = "音频流";
    sel.appendChild(o);
  }
  $("quality-size").textContent = info.topSizeText ? `单流约 ${info.topSizeText}` : "";
}

function qualityLabel(h) {
  if (h >= 4320) return "8K";
  if (h >= 2160) return "4K";
  if (h >= 1440) return "2K";
  if (h >= 1080) return "1080P";
  if (h >= 720) return "720P";
  if (h >= 480) return "480P";
  if (h >= 360) return "360P";
  return `${h}P`;
}

$("quality-select").addEventListener("change", (e) => {
  state.selectedHeight = parseInt(e.target.value, 10);
  saveSettings({ selectedHeight: state.selectedHeight });
});

// 模式切换
$("mode-video").addEventListener("click", () => setMode(false));
$("mode-audio").addEventListener("click", () => setMode(true));
function setMode(audioOnly) {
  state.audioOnly = audioOnly;
  $("mode-audio").classList.toggle("active", audioOnly);
  $("mode-video").classList.toggle("active", !audioOnly);
  $("audio-fmt-row").hidden = !audioOnly;
  $("quality-card").hidden = audioOnly || !state.info;
  saveSettings({ audioOnly });
}

function syncAudioFormatControls() {
  document.querySelectorAll("#audio-fmt-row .fmt-pill").forEach(p => {
    p.classList.toggle("active", p.dataset.fmt === state.audioFormat);
  });
}

document.querySelectorAll("#audio-fmt-row .fmt-pill").forEach(p => {
  p.addEventListener("click", () => {
    state.audioFormat = p.dataset.fmt;
    syncAudioFormatControls();
    saveSettings({ audioFormat: state.audioFormat });
  });
});

$("use-cookies").addEventListener("change", (e) => {
  $("cookie-browser-row").hidden = !e.target.checked;
  saveSettings({ useCookies: e.target.checked });
});
$("cookie-browser").addEventListener("change", (e) => {
  saveSettings({ cookieBrowser: e.target.value });
});

// 加入下载队列
$("download-btn").addEventListener("click", async () => {
  if (!state.info) return;
  const info = state.info;
  const downloadCollection = Boolean(info.collection && $("download-collection") && $("download-collection").checked);
  const downloadAllPages = Boolean(info.isMultiPage && $("download-all-pages") && $("download-all-pages").checked);
  const r = await api.downloadStart({
    webpage_url: info.webpage_url,
    title: info.title,
    input: $("url-input").value,
    audioOnly: state.audioOnly,
    audioFormat: state.audioFormat,
    selectedHeight: state.selectedHeight || 1080,
    wholePlaylist: state.settings.wholePlaylist,
    isPlaylist: info.isPlaylist,
    isMultiPage: info.isMultiPage,
    downloadAllPages,
    collectionTitle: info.collectionTitle,
    collection: info.collection || null,
    downloadCollection,
    useCookies: $("use-cookies").checked,
    cookieBrowser: $("cookie-browser").value,
  });
  if (r.error) { showMsg(r.error, "error"); return; }
  let msg = "已加入下载队列";
  if (downloadCollection) msg = `已加入下载队列（整个合集：${info.collection.title}）`;
  else if (info.isMultiPage && !downloadAllPages) msg = "已加入下载队列（仅第 1 P）";
  else if (info.isMultiPage) msg = `已加入下载队列（全部 ${info.playlistCount} 个 P）`;
  toast(msg);
  if (!state.settings.stayAfterTask) $("task-list").scrollIntoView({ behavior: "smooth", block: "nearest" });
});

// B 站下载任务列表
function renderTasks() { renderDownloadTasks("all", $("task-list")); }
function renderDownloadTasks(site, list) {
  const tasks = site === "all" ? state.tasks : state.tasks.filter(t => (t.site || "bilibili") === site);
  if (!tasks.length) {
    list.innerHTML = `<div class="empty"><div class="empty-ico">📥</div><div>还没有下载任务</div><div class="empty-steps">1 粘贴链接 → 2 点解析 → 3 加入队列</div></div>`;
    return;
  }
  list.innerHTML = "";
  for (const t of tasks) {
    const row = document.createElement("div");
    row.className = "task-row";
    const fail = t.status === "failed";
    const siteBadge = `📺 `;
    row.innerHTML = `
      <div class="task-top">
        <div class="task-title" title="${esc(t.title)}">${siteBadge}${esc(t.title)}</div>
        <div class="task-quality">${esc(t.qualityText || "")}</div>
        <div class="task-status ${t.status}">${t.statusText}</div>
      </div>
      <div class="task-bar"><div class="task-bar-fill ${fail ? "fail" : ""}" style="width:${Math.round(t.progress * 100)}%"></div></div>
      <div class="task-bottom">
        <span>${esc(t.detailText)}${t.speedText && t.status === "running" ? ` · ${esc(t.speedText)} · ETA ${esc(t.etaText)}` : ""}</span>
        <div class="task-actions">
          ${t.status === "finished" && t.outputPath ? `<button data-act="show" data-id="${t.id}">显示</button>` : ""}
          ${t.status === "failed" ? `<button data-act="retry" data-id="${t.id}">重试</button>` : ""}
          ${(t.status === "running" || t.status === "merging") ? `<button data-act="cancel" data-id="${t.id}">取消</button>` : ""}
          <button data-act="remove" data-id="${t.id}">移除</button>
        </div>
      </div>`;
    list.appendChild(row);
  }
}

function esc(s) {
  return String(s ?? "").replace(/[&<>"']/g, c =>
    ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

async function handleDownloadTaskAction(e) {
  const btn = e.target.closest("button[data-act]");
  if (!btn) return;
  const { act, id } = btn.dataset;
  if (act === "show") {
    const t = state.tasks.find(t => t.id === id);
    if (t && t.outputPath) api.showInFolder(t.outputPath);
  } else if (act === "retry") {
    await api.downloadRetry(id);
  } else if (act === "cancel") {
    await api.downloadCancel(id);
  } else if (act === "remove") {
    await api.downloadRemove(id);
  }
}
$("task-list").addEventListener("click", handleDownloadTaskAction);

$("clear-tasks-btn").addEventListener("click", () => api.downloadClearFinished());
$("open-folder-btn").addEventListener("click", () => api.openDownloadFolder());
$("open-dir-btn").addEventListener("click", () => api.openDownloadFolder());

// 最近下载
function renderRecentList(list, items) {
  if (!list) return;
  list.innerHTML = "";
  if (!items.length) {
    list.innerHTML = `<div class="empty" style="padding:14px">暂无成品文件</div>`;
    return;
  }
  for (const f of items) {
    const row = document.createElement("div");
    row.className = "recent-item";
    row.innerHTML = `
      <span class="recent-name" title="${esc(f.name)}">${esc(f.name)}</span>
      <span class="recent-size">${fmtSize(f.size)}</span>
      <button>显示</button>`;
    row.querySelector("button").addEventListener("click", () => api.showInFolder(f.path));
    list.appendChild(row);
  }
}

async function refreshRecent() {
  const items = await api.downloadRecent();
  renderRecentList($("recent-list"), items);
}

// ---------- 登录弹窗 ----------
let countdownTimer = null;
let loginCountdown = 0;

$("login-btn").addEventListener("click", openLogin);
async function openLogin() {
  if (state.loggedIn) {
    toast(`已登录：${state.loginName || ""}。退出登录请在设置里操作。`);
    return;
  }
  $("login-modal").hidden = false;
  $("qr-img").removeAttribute("src");
  $("qr-status").textContent = "正在生成二维码…";
  $("qr-status").className = "qr-status";
  $("qr-countdown").textContent = "";
  await api.loginStart();
}

$("login-close-btn").addEventListener("click", async () => {
  $("login-modal").hidden = true;
  await api.loginCancel();
  stopCountdown();
});

function startCountdown() {
  loginCountdown = 180;
  stopCountdown();
  countdownTimer = setInterval(() => {
    if (loginCountdown > 0) {
      loginCountdown -= 1;
      $("qr-countdown").textContent = `${Math.floor(loginCountdown / 60)}:${String(loginCountdown % 60).padStart(2, "0")} 后过期`;
      if (loginCountdown === 30) $("qr-status").textContent = "二维码还有 30 秒过期";
    } else {
      stopCountdown();
      if ($("qr-status").textContent.includes("等待") || $("qr-status").textContent.includes("30 秒")) {
        $("qr-status").textContent = "二维码已过期，关闭后重试";
      }
    }
  }, 1000);
}
function stopCountdown() {
  if (countdownTimer) { clearInterval(countdownTimer); countdownTimer = null; }
}

api.on("login:event", (e) => {
  switch (e.stage) {
    case "qr":
      if (e.qrData) $("qr-img").src = e.qrData;
      $("qr-status").textContent = "等待扫码";
      startCountdown();
      break;
    case "scanned":
      $("qr-status").textContent = "已扫码，请在手机上确认";
      $("qr-status").className = "qr-status ok";
      break;
    case "succeeded":
      $("qr-status").textContent = "登录成功";
      $("qr-status").className = "qr-status ok";
      break;
    case "userinfo":
      state.loggedIn = true;
      state.loginName = e.name;
      renderLoginState();
      $("qr-status").textContent = `欢迎，${e.name}`;
      setTimeout(() => { $("login-modal").hidden = true; }, 1800);
      // 登录后清晰度放开，自动重解析
      if (state.info && $("url-input").value.trim()) doProbe();
      break;
    case "expired":
      $("qr-status").textContent = "二维码已过期，关闭后重试";
      stopCountdown();
      break;
    case "failed":
      $("qr-status").textContent = e.message || "登录失败";
      stopCountdown();
      break;
  }
});

// ---------- 设置 ----------
$("settings-btn").addEventListener("click", () => {
  syncSettingsForm();
  $("settings-modal").hidden = false;
  refreshDirStats();
});
$("settings-close-btn").addEventListener("click", () => { $("settings-modal").hidden = true; });

function bindSettingCheckbox(id, key) {
  $(id).addEventListener("change", (e) => saveSettings({ [key]: e.target.checked }));
}
bindSettingCheckbox("set-stay-after-task", "stayAfterTask");
bindSettingCheckbox("set-minimize-tray", "minimizeToTray");
bindSettingCheckbox("set-clipboard-monitor", "clipboardMonitor");
bindSettingCheckbox("set-auto-probe", "autoProbeClipboard");
bindSettingCheckbox("set-notify", "notifyOnComplete");
bindSettingCheckbox("set-sound", "soundOnComplete");
bindSettingCheckbox("set-playlist", "wholePlaylist");
bindSettingCheckbox("set-playlist-single-folder", "playlistSingleFolder");
bindSettingCheckbox("set-context-extract", "contextExtract");
bindSettingCheckbox("set-context-convert-mp4", "contextConvertMp4");
bindSettingCheckbox("set-hide-promotions", "hidePromotions");

$("set-dir-btn").addEventListener("click", async () => {
  const dir = await api.selectDir();
  if (dir) {
    await saveSettings({ downloadDir: dir });
    await Promise.all([refreshRecent(), refreshDirStats()]);
  }
});
$("set-concurrent").addEventListener("change", (e) => {
  const v = Math.max(1, Math.min(10, parseInt(e.target.value, 10) || 2));
  e.target.value = v;
  saveSettings({ maxConcurrent: v });
});
$("set-new-task-position").addEventListener("change", (e) => saveSettings({ newTaskPosition: e.target.value }));
$("set-theme").addEventListener("change", (e) => {
  const theme = e.target.value === "dark" ? "dark" : "light";
  state.settings.theme = theme;
  applyAppearanceSettings();
  saveSettings({ theme });
});
$("set-rate-limit").addEventListener("change", (e) => {
  const v = Math.max(0, Number(e.target.value) || 0);
  e.target.value = v;
  saveSettings({ downloadRateLimitKB: v });
});
document.querySelectorAll(".rate-preset").forEach(btn => btn.addEventListener("click", () => {
  const value = Number(btn.dataset.rate);
  $("set-rate-limit").value = value;
  saveSettings({ downloadRateLimitKB: value });
}));
$("set-max-height").addEventListener("change", (e) => saveSettings({ maxHeight: Number(e.target.value) }));
$("set-audio-format").addEventListener("change", (e) => {
  state.audioFormat = e.target.value;
  syncAudioFormatControls();
  saveSettings({ audioFormat: state.audioFormat });
});
$("set-filename-template").addEventListener("change", (e) => saveSettings({ filenameTemplate: e.target.value }));
$("create-shortcut-btn").addEventListener("click", async () => {
  const result = await api.createShortcut();
  toast(result.error || "桌面快捷方式已创建");
});
$("set-tech-doc-btn").addEventListener("click", async () => {
  const result = await api.openTechDoc();
  if (result.error) toast(result.error);
});
$("set-logout-btn").addEventListener("click", async () => {
  await api.loginLogout();
  state.loggedIn = false;
  state.loginName = null;
  renderLoginState();
  toast("已退出登录");
});

$("set-background-overlay").addEventListener("input", (e) => {
  const value = Number(e.target.value);
  $("background-overlay-value").textContent = `${value}%`;
  state.settings.backgroundOverlay = value;
  applyAppearanceSettings();
});
$("set-background-overlay").addEventListener("change", (e) => saveSettings({ backgroundOverlay: Number(e.target.value) }));
$("set-card-blur").addEventListener("input", (e) => {
  const value = Number(e.target.value);
  $("card-blur-value").textContent = value;
  state.settings.cardBlur = value;
  applyAppearanceSettings();
});
$("set-card-blur").addEventListener("change", (e) => saveSettings({ cardBlur: Number(e.target.value) }));
$("choose-background-btn").addEventListener("click", async () => {
  const result = await api.appearanceChoose();
  if (result.error) { toast(result.error); return; }
  if (result.canceled) return;
  state.settings = result.settings || state.settings;
  applyBackground(result);
  syncSettingsForm();
});
$("clear-background-btn").addEventListener("click", async () => {
  const result = await api.appearanceClear();
  state.settings = result.settings || state.settings;
  applyBackground({ dataUrl: null, name: "" });
  syncSettingsForm();
  toast("已还原默认背景");
});

// ---------- 主进程事件 ----------
api.on("tasks:list", (list) => {
  state.tasks = list;
  renderTasks();
  if (list.some(t => t.status === "finished")) {
    refreshRecent();
    refreshDirStats();
  }
});
api.on("task:update", (t) => {
  const idx = state.tasks.findIndex(x => x.id === t.id);
  if (idx >= 0) state.tasks[idx] = t;
  else state.tasks.push(t);
  renderTasks();
});
api.on("extract:list", (list) => { state.extractJobs = list; renderExtractJobs(); });
api.on("extract:update", (job) => {
  const idx = state.extractJobs.findIndex(x => x.id === job.id);
  if (idx >= 0) state.extractJobs[idx] = job;
  else state.extractJobs.push(job);
  renderExtractJobs();
});
api.on("convert:list", (list) => { state.convertJobs = list; renderConvertJobs(); });
api.on("convert:update", (job) => {
  const idx = state.convertJobs.findIndex(x => x.id === job.id);
  if (idx >= 0) state.convertJobs[idx] = job;
  else state.convertJobs.push(job);
  renderConvertJobs();
});
api.on("unlock:list", (list) => { state.unlockJobs = list; renderUnlockJobs(); });
api.on("unlock:update", (job) => {
  const idx = state.unlockJobs.findIndex(x => x.id === job.id);
  if (idx >= 0) state.unlockJobs[idx] = job;
  else state.unlockJobs.push(job);
  renderUnlockJobs();
});
api.on("app:navigate", (page) => { if (PAGE_META[page]) goto(page); });
api.on("app:toast", toast);
api.on("clipboard:media", ({ text, site }) => {
  const input = $("url-input");
  if (state.settings && state.settings.autoProbeClipboard) {
    goto("parse");
    input.value = text;
    doProbe();
    return;
  }
  if (input.value.trim()) return;
  input.value = text;
  toast(`检测到剪贴板里的 B 站链接，已填入`);
});

// ---------- 音频提取页 ----------
document.querySelectorAll(".extract-fmt .fmt-pill").forEach(p => {
  p.addEventListener("click", () => {
    state.extractFormat = p.dataset.xfmt;
    document.querySelectorAll(".extract-fmt .fmt-pill").forEach(x => x.classList.toggle("active", x === p));
    saveSettings({ extractFormat: state.extractFormat });
  });
});

document.querySelectorAll("input[name='ex-out']").forEach(r => {
  r.addEventListener("change", () => {
    const custom = r.value === "custom" && r.checked;
    $("ex-dir-btn").hidden = !custom;
    $("ex-dir-label").hidden = !custom;
    if (custom && !$("ex-dir-label").textContent) {
      $("ex-dir-label").textContent = state.settings.downloadDir;
    }
  });
});
$("ex-dir-btn").addEventListener("click", async () => {
  const dir = await api.selectDir();
  if (dir) $("ex-dir-label").textContent = dir;
});

$("ex-add-btn").addEventListener("click", async () => {
  const files = await api.selectFiles([
    { name: "音视频", extensions: ["mp4", "mkv", "mov", "m4v", "flv", "webm", "ts", "avi", "wmv", "mpg", "mpeg", "m4a", "mp3", "wav", "aac", "flac", "ogg", "opus", "aiff", "wma"] },
  ]);
  addExtractFiles(files);
});

async function addExtractFiles(files) {
  const result = await api.extractAddFiles(files);
  let added = 0;
  for (const f of result.added || []) {
    if (!state.extractQueue.includes(f)) { state.extractQueue.push(f); added++; }
  }
  renderExtractQueue();
  if (result.rejected) toast(`${result.rejected} 个文件不存在或格式不支持`);
  else if (added === 0 && files.length) toast("没有新增文件（已在队列中）");
}

function renderExtractQueue() {
  const q = $("ex-queue");
  q.innerHTML = "";
  for (const f of state.extractQueue) {
    const row = document.createElement("div");
    row.className = "file-row";
    const name = f.split(/[\\/]/).pop();
    row.innerHTML = `<span>📄</span><span class="f-name" title="${esc(name)}">${esc(name)}</span><button class="f-del">✕</button>`;
    row.querySelector(".f-del").addEventListener("click", () => {
      state.extractQueue = state.extractQueue.filter(x => x !== f);
      renderExtractQueue();
    });
    q.appendChild(row);
  }
  $("ex-start-btn").disabled = state.extractQueue.length === 0;
}

$("ex-start-btn").addEventListener("click", async () => {
  const custom = document.querySelector("input[name='ex-out']:checked").value === "custom";
  const r = await api.extractStart({
    files: state.extractQueue,
    format: state.extractFormat,
    sameFolder: !custom,
    outputDir: custom ? $("ex-dir-label").textContent : null,
  });
  if (r.error) { toast(r.error); return; }
  state.extractQueue = [];
  renderExtractQueue();
  $("ex-jobs-panel").hidden = false;
  state.extractJobs = r.jobs || [];
  renderExtractJobs();
});

function renderExtractJobs() {
  const list = $("ex-job-list");
  list.innerHTML = "";
  $("ex-jobs-panel").hidden = !state.extractJobs.length;
  if (!state.extractJobs.length) return;
  for (const j of state.extractJobs) {
    const row = document.createElement("div");
    row.className = "task-row";
    const fail = j.status === "failed";
    row.innerHTML = `
      <div class="task-top">
        <div class="task-title" title="${esc(j.sourceName)}">${esc(j.sourceName)}</div>
        <div class="task-quality">${esc(j.formatLabel)}</div>
        <div class="task-status ${j.status}">${j.statusText}</div>
      </div>
      <div class="task-bar"><div class="task-bar-fill ${fail ? "fail" : ""}" style="width:${Math.round(j.progress * 100)}%"></div></div>
      <div class="task-bottom">
        <span>${esc(j.detailText)}</span>
        <div class="task-actions">
          ${j.status === "finished" && j.outputPath ? `<button data-act="show" data-id="${j.id}">显示</button>` : ""}
          ${j.status === "failed" ? `<button data-act="retry" data-id="${j.id}">重试</button>` : ""}
          ${j.status === "running" ? `<button data-act="cancel" data-id="${j.id}">取消</button>` : ""}
          <button data-act="remove" data-id="${j.id}">移除</button>
        </div>
      </div>`;
    list.appendChild(row);
  }
}

$("ex-job-list").addEventListener("click", async (e) => {
  const btn = e.target.closest("button[data-act]");
  if (!btn) return;
  const { act, id } = btn.dataset;
  if (act === "show") {
    const j = state.extractJobs.find(j => j.id === id);
    if (j && j.outputPath) api.showInFolder(j.outputPath);
  } else if (act === "retry") await api.extractRetry(id);
  else if (act === "cancel") await api.extractCancel(id);
  else if (act === "remove") await api.extractRemove(id);
});
$("ex-clear-btn").addEventListener("click", () => api.extractClearFinished());

// 拖放（提取页）
setupDrop($("ex-drop"), (paths) => addExtractFiles(paths));

// ---------- 音频解锁页（网易云 NCM） ----------
document.querySelectorAll("input[name='ul-out']").forEach(r => {
  r.addEventListener("change", () => {
    const custom = r.value === "custom" && r.checked;
    $("ul-dir-btn").hidden = !custom;
    $("ul-dir-label").hidden = !custom;
    if (custom && !$("ul-dir-label").textContent) {
      $("ul-dir-label").textContent = state.settings.downloadDir;
    }
  });
});
$("ul-dir-btn").addEventListener("click", async () => {
  const dir = await api.selectDir();
  if (dir) {
    $("ul-dir-label").textContent = dir;
    saveSettings({ unlockOutputDir: dir });
  }
});
$("ul-rename-meta").addEventListener("change", () => saveSettings({ unlockRenameByMeta: $("ul-rename-meta").checked }));
$("ul-export-cover").addEventListener("change", () => saveSettings({ unlockExportCover: $("ul-export-cover").checked }));

$("ul-add-btn").addEventListener("click", async () => {
  const files = await api.selectFiles([{ name: "网易云加密音频", extensions: ["ncm"] }]);
  addUnlockFiles(files);
});

async function addUnlockFiles(files) {
  const result = await api.unlockAddFiles(files);
  let added = 0;
  for (const f of result.added || []) {
    if (!state.unlockQueue.includes(f)) { state.unlockQueue.push(f); added++; }
  }
  renderUnlockQueue();
  if (result.rejected) toast(`${result.rejected} 个文件不存在或不是 .ncm`);
  else if (added === 0 && files.length) toast("没有新增文件（已在队列中）");
}

function renderUnlockQueue() {
  const q = $("ul-queue");
  q.innerHTML = "";
  for (const f of state.unlockQueue) {
    const row = document.createElement("div");
    row.className = "file-row";
    const name = f.split(/[\\/]/).pop();
    row.innerHTML = `<span>🔒</span><span class="f-name" title="${esc(name)}">${esc(name)}</span><button class="f-del">✕</button>`;
    row.querySelector(".f-del").addEventListener("click", () => {
      state.unlockQueue = state.unlockQueue.filter(x => x !== f);
      renderUnlockQueue();
    });
    q.appendChild(row);
  }
  $("ul-start-btn").disabled = state.unlockQueue.length === 0;
}

$("ul-start-btn").addEventListener("click", async () => {
  const custom = document.querySelector("input[name='ul-out']:checked").value === "custom";
  const r = await api.unlockStart({
    files: state.unlockQueue,
    sameFolder: !custom,
    outputDir: custom ? $("ul-dir-label").textContent : null,
    renameByMeta: $("ul-rename-meta").checked,
    exportCover: $("ul-export-cover").checked,
  });
  if (r.error) { toast(r.error); if (r.jobs) { $("ul-jobs-panel").hidden = false; } return; }
  state.unlockQueue = [];
  renderUnlockQueue();
  $("ul-jobs-panel").hidden = false;
  state.unlockJobs = r.jobs || [];
  renderUnlockJobs();
  if (r.rejected && r.rejected.length) {
    toast(`${r.rejected.length} 个文件被跳过：${r.rejected[0].reason}`);
  }
});

function renderUnlockJobs() {
  const list = $("ul-job-list");
  list.innerHTML = "";
  $("ul-jobs-panel").hidden = !state.unlockJobs.length;
  if (!state.unlockJobs.length) return;
  for (const j of state.unlockJobs) {
    const row = document.createElement("div");
    row.className = "task-row";
    const fail = j.status === "failed";
    row.innerHTML = `
      <div class="task-top">
        <div class="task-title" title="${esc(j.sourceName)}">${esc(j.sourceName)}</div>
        <div class="task-quality">→ ${esc(j.outputName)}</div>
        <div class="task-status ${j.status}">${j.statusText}</div>
      </div>
      <div class="task-bar"><div class="task-bar-fill ${fail ? "fail" : ""}" style="width:${Math.round(j.progress * 100)}%"></div></div>
      <div class="task-bottom">
        <span>${esc(j.detailText)}</span>
        <div class="task-actions">
          ${j.status === "finished" && j.outputPath ? `<button data-act="show" data-id="${j.id}">显示</button>` : ""}
          ${j.status === "failed" ? `<button data-act="retry" data-id="${j.id}">重试</button>` : ""}
          ${j.status === "running" ? `<button data-act="cancel" data-id="${j.id}">取消</button>` : ""}
          <button data-act="remove" data-id="${j.id}">移除</button>
        </div>
      </div>`;
    list.appendChild(row);
  }
}

$("ul-job-list").addEventListener("click", async (e) => {
  const btn = e.target.closest("button[data-act]");
  if (!btn) return;
  const { act, id } = btn.dataset;
  if (act === "show") {
    const j = state.unlockJobs.find(j => j.id === id);
    if (j && j.outputPath) api.showInFolder(j.outputPath);
  } else if (act === "retry") await api.unlockRetry(id);
  else if (act === "cancel") await api.unlockCancel(id);
  else if (act === "remove") await api.unlockRemove(id);
});
$("ul-clear-btn").addEventListener("click", () => api.unlockClearFinished());

// 拖放（解锁页）
setupDrop($("ul-drop"), (paths) => addUnlockFiles(paths));

// ---------- 格式转换页 ----------
const CV_OUT = { audio: ["m4a", "mp3", "wav", "flac"], image: ["png", "jpg", "webp"] };
let cvDir = "";

$("cv-audio").addEventListener("click", () => setConvertKind("audio"));
$("cv-image").addEventListener("click", () => setConvertKind("image"));
function setConvertKind(kind) {
  state.convertKind = kind;
  $("cv-audio").classList.toggle("active", kind === "audio");
  $("cv-image").classList.toggle("active", kind === "image");
  const sel = $("cv-out-format");
  sel.innerHTML = "";
  for (const f of CV_OUT[kind]) {
    const o = document.createElement("option");
    o.value = f; o.textContent = f.toUpperCase();
    sel.appendChild(o);
  }
  // 换类型时清掉不匹配的队列
  state.convertQueue = [];
  renderConvertQueue();
}

$("cv-dir-btn").addEventListener("click", async () => {
  const dir = await api.selectDir();
  if (dir) { cvDir = dir; $("cv-dir-label").textContent = dir; }
});

$("cv-add-btn").addEventListener("click", async () => {
  const exts = state.convertKind === "audio"
    ? ["m4a", "mp3", "wav", "flac", "aac", "ogg", "opus", "wma", "aiff", "mp4", "mkv", "mov", "flv", "webm", "avi", "wmv", "ts"]
    : ["png", "jpg", "jpeg", "webp", "bmp", "tiff", "gif"];
  const files = await api.selectFiles([{ name: "文件", extensions: exts }]);
  addConvertFiles(files);
});

function addConvertFiles(files) {
  let added = 0;
  for (const f of files) {
    if (!state.convertQueue.includes(f)) { state.convertQueue.push(f); added++; }
  }
  renderConvertQueue();
  if (added === 0 && files.length) toast("没有新增文件");
}

function renderConvertQueue() {
  const q = $("cv-queue");
  q.innerHTML = "";
  for (const f of state.convertQueue) {
    const row = document.createElement("div");
    row.className = "file-row";
    const name = f.split(/[\\/]/).pop();
    row.innerHTML = `<span>📄</span><span class="f-name" title="${esc(name)}">${esc(name)}</span><button class="f-del">✕</button>`;
    row.querySelector(".f-del").addEventListener("click", () => {
      state.convertQueue = state.convertQueue.filter(x => x !== f);
      renderConvertQueue();
    });
    q.appendChild(row);
  }
  $("cv-start-btn").disabled = state.convertQueue.length === 0;
  $("cv-count-label").textContent = state.convertQueue.length ? `${state.convertQueue.length} 个文件` : "";
}

$("cv-start-btn").addEventListener("click", async () => {
  const r = await api.convertStart({
    files: state.convertQueue,
    kind: state.convertKind,
    outFormat: $("cv-out-format").value,
    outputDir: cvDir || null,
  });
  if (r.error) { toast(r.error); return; }
  state.convertQueue = [];
  renderConvertQueue();
  $("cv-jobs-panel").hidden = false;
  state.convertJobs = r.jobs || [];
  renderConvertJobs();
});

function renderConvertJobs() {
  const list = $("cv-job-list");
  list.innerHTML = "";
  $("cv-jobs-panel").hidden = !state.convertJobs.length;
  if (!state.convertJobs.length) return;
  for (const j of state.convertJobs) {
    const row = document.createElement("div");
    row.className = "task-row";
    const fail = j.status === "failed";
    row.innerHTML = `
      <div class="task-top">
        <div class="task-title" title="${esc(j.sourceName)}">${esc(j.sourceName)}</div>
        <div class="task-quality">→ ${esc(j.outputName)}</div>
        <div class="task-status ${j.status}">${j.statusText}</div>
      </div>
      <div class="task-bar"><div class="task-bar-fill ${fail ? "fail" : ""}" style="width:${Math.round(j.progress * 100)}%"></div></div>
      <div class="task-bottom">
        <span>${esc(j.detailText)}</span>
        <div class="task-actions">
          ${j.status === "finished" && j.outputPath ? `<button data-act="show" data-id="${j.id}">显示</button>` : ""}
          ${j.status === "running" ? `<button data-act="cancel" data-id="${j.id}">取消</button>` : ""}
          <button data-act="remove" data-id="${j.id}">移除</button>
        </div>
      </div>`;
    list.appendChild(row);
  }
}

$("cv-job-list").addEventListener("click", async (e) => {
  const btn = e.target.closest("button[data-act]");
  if (!btn) return;
  const { act, id } = btn.dataset;
  if (act === "show") {
    const j = state.convertJobs.find(j => j.id === id);
    if (j && j.outputPath) api.showInFolder(j.outputPath);
  } else if (act === "cancel") await api.convertCancel(id);
  else if (act === "remove") await api.convertRemove(id);
});
$("cv-clear-btn").addEventListener("click", () => api.convertClearFinished());

setupDrop($("cv-drop"), (paths) => addConvertFiles(paths));

// ---------- BPM 页 ----------
$("bpm-add-btn").addEventListener("click", async () => {
  const files = await api.selectFiles([
    { name: "音视频", extensions: ["mp3", "m4a", "wav", "flac", "aac", "ogg", "opus", "mp4", "mkv", "mov", "flv", "webm", "avi", "wmv", "ts"] },
  ]);
  if (files.length) setBpmFile(files[0]);
});

function setBpmFile(p) {
  state.bpmFile = p;
  state.bpmTaps = [];
  state.autoBpm = null;
  state.tapBpm = null;
  updateMixImportBtn();
  $("bpm-file").hidden = false;
  $("bpm-file").textContent = `🎯 ${p}`;
  $("bpm-go-btn").disabled = false;
  $("bpm-result-panel").hidden = true;
  $("bpm-tap-result").hidden = true;
  $("bpm-value").textContent = "--";
  $("bpm-conf").textContent = "";
}

$("bpm-go-btn").addEventListener("click", async () => {
  if (!state.bpmFile) return;
  $("bpm-go-btn").disabled = true;
  $("bpm-go-btn").textContent = "分析中…";
  const r = await api.bpmDetect(state.bpmFile);
  $("bpm-go-btn").disabled = false;
  $("bpm-go-btn").textContent = "开始测速";
  if (r.error) {
    $("bpm-result-panel").hidden = false;
    $("bpm-value").textContent = "--";
    $("bpm-conf").textContent = "自动检测失败，可直接使用下方手动打点校准";
    toast(r.error);
    return;
  }
  $("bpm-result-panel").hidden = false;
  $("bpm-value").textContent = r.bpm.toFixed(1);
  const pct = Math.round(r.confidence * 100);
  $("bpm-conf").textContent = `置信度 ${pct}%${pct < 45 ? " · 建议用下方打点校准" : ""}`;
  state.autoBpm = r.bpm;
  updateMixImportBtn();
});

// 手动打点
$("bpm-tap-btn").addEventListener("click", () => {
  const now = performance.now();
  // 2.2 秒没点就重置
  if (state.bpmTaps.length && now - state.bpmTaps[state.bpmTaps.length - 1] > 2200) {
    state.bpmTaps = [];
  }
  state.bpmTaps.push(now);
  if (state.bpmTaps.length >= 4) {
    const taps = state.bpmTaps;
    const intervals = [];
    for (let i = 1; i < taps.length; i++) intervals.push(taps[i] - taps[i - 1]);
    intervals.sort((a, b) => a - b);
    // 去掉离群值
    const mid = intervals[Math.floor(intervals.length / 2)];
    const ok = intervals.filter(v => Math.abs(v - mid) < mid * 0.35);
    const avg = ok.reduce((a, b) => a + b, 0) / ok.length;
    const bpm = 60000 / avg;
    state.tapBpm = bpm;
    updateMixImportBtn();
    $("bpm-tap-result").hidden = false;
    $("bpm-tap-result").textContent = `打点 BPM ≈ ${bpm.toFixed(1)}（${taps.length} 次打点）`;
  } else {
    $("bpm-tap-result").hidden = false;
    $("bpm-tap-result").textContent = `继续打点（已 ${state.bpmTaps.length} 次）…`;
  }
});

setupDrop($("bpm-drop"), (paths) => { if (paths.length) setBpmFile(paths[0]); });

// ---------- 混音助手 ----------
const MIX_PRESETS = [70, 90, 100, 120, 128, 140, 160, 174];
const MIX_IMAGE_DELAY_ITEMS = [
  // 严格按用户提供图片的数值口径：120 BPM 时为 500 / 250 / 125 / 63 / 31 / 16 ms。
  ["1/2", 1, "铺底 / 副歌回声"],
  ["1/4", 1 / 2, "流行人声 / 跟拍"],
  ["1/8", 1 / 4, "说唱 / 紧密节奏"],
  ["1/16", 1 / 8, "快速颗粒 / 滚动"],
  ["1/32", 1 / 16, "急促特效"],
  ["1/64", 1 / 32, "极短音序 / 特殊效果"],
];
const MIX_DELAY_ITEMS = [
  // [标准音符, 相对一拍的倍数, 常见场景]
  ["1/1 全音符", 4, "长氛围 / 铺底"],
  ["1/2 二分音符", 2, "副歌回声"],
  ["1/4 四分音符", 1, "跟拍延迟"],
  ["1/4 D 附点", 1.5, "跳跃律动"],
  ["1/4 T 三连音", 2 / 3, "三连音滚动"],
  ["1/8 八分音符", 0.5, "紧凑节奏"],
  ["1/8 D 附点", 0.75, "切分律动"],
  ["1/8 T 三连音", 1 / 3, "快速三连音"],
  ["1/16 十六分音符", 0.25, "高速颗粒"],
];
let mixTapTimes = [];

function updateMixImportBtn() {
  const has = state.autoBpm != null || state.tapBpm != null;
  $("mix-import-btn").hidden = !has;
}

function mixBeatMs() {
  const b = parseFloat($("mix-bpm").value);
  if (!isFinite(b) || b < 20 || b > 300) return null;
  return 60000 / b;
}

function mixDuration(ms) {
  return ms >= 1000 ? `${(ms / 1000).toFixed(2)} s` : `${Math.round(ms)} ms`;
}
function mixPair(a, b) { return `${mixDuration(a)} / ${mixDuration(b)}`; }
function mixSecondsPair(a, b) { return `${(a / 1000).toFixed(2)} s / ${(b / 1000).toFixed(2)} s`; }

function renderMix() {
  const beat = mixBeatMs();
  $("mix-results").hidden = beat == null;
  if (beat == null) return;

  // 120 BPM：短 / 中 / 长 = 16 / 31 / 63 ms。
  $("mix-pre-short").textContent = mixDuration(beat / 32);
  $("mix-pre-medium").textContent = mixDuration(beat / 16);
  $("mix-pre-long").textContent = mixDuration(beat / 8);

  // 房间 / 板式 / 大厅分别对应近场、平滑包裹和大空间长尾。
  $("mix-reverb-room").textContent = mixSecondsPair(beat / 2, beat);
  $("mix-reverb-plate").textContent = mixSecondsPair(beat * 2, beat * 4);
  $("mix-reverb-hall").textContent = mixSecondsPair(beat * 4, beat * 8);

  // 120 BPM：快 31/63 ms，中 125/250 ms，慢 500 ms/1 s。
  $("mix-release-fast").textContent = mixPair(beat / 16, beat / 8);
  $("mix-release-medium").textContent = mixPair(beat / 4, beat / 2);
  $("mix-release-slow").textContent = mixPair(beat, beat * 2);

  const imageGrid = $("mix-image-delay-grid");
  imageGrid.innerHTML = "";
  for (const [name, mult, scene] of MIX_IMAGE_DELAY_ITEMS) {
    const cell = document.createElement("div");
    cell.className = "mix-image-delay-cell";
    cell.innerHTML = `<div><b>${name}</b><span>${scene}</span></div><strong>${mixDuration(beat * mult)}</strong>`;
    imageGrid.appendChild(cell);
  }

  const grid = $("mix-delay-grid");
  grid.innerHTML = "";
  for (const [name, mult, scene] of MIX_DELAY_ITEMS) {
    const cell = document.createElement("div");
    cell.className = "mix-delay-cell";
    cell.innerHTML = `<span class="mix-dn">${name}<small>${scene}</small></span><span class="mix-dv">${Math.round(beat * mult)}<small> ms</small></span>`;
    grid.appendChild(cell);
  }
}

function handleMixTap() {
  const now = performance.now();
  if (mixTapTimes.length && now - mixTapTimes[mixTapTimes.length - 1] > 2200) mixTapTimes = [];
  mixTapTimes.push(now);
  if (mixTapTimes.length > 9) mixTapTimes.shift();
  if (mixTapTimes.length < 4) {
    $("mix-tap-status").textContent = `已点 ${mixTapTimes.length} 次，至少再点 ${4 - mixTapTimes.length} 次`;
    return;
  }
  const intervals = [];
  for (let i = 1; i < mixTapTimes.length; i++) intervals.push(mixTapTimes[i] - mixTapTimes[i - 1]);
  intervals.sort((a, b) => a - b);
  const median = intervals.length % 2
    ? intervals[(intervals.length - 1) / 2]
    : (intervals[intervals.length / 2 - 1] + intervals[intervals.length / 2]) / 2;
  const bpm = 60000 / median;
  if (!isFinite(bpm) || bpm < 20 || bpm > 300) {
    $("mix-tap-status").textContent = "打点过快或过慢，请跟着节拍重新点 4 次以上";
    return;
  }
  $("mix-bpm").value = bpm.toFixed(1);
  renderMix();
  $("mix-tap-status").textContent = `打点结果 ${bpm.toFixed(1)} BPM · 继续点击可校准，停顿 2.2 秒后重新计数`;
}

(function initMix() {
  const presets = $("mix-presets");
  for (const p of MIX_PRESETS) {
    const b = document.createElement("button");
    b.className = "mix-chip";
    b.textContent = p;
    b.addEventListener("click", () => { $("mix-bpm").value = p; renderMix(); });
    presets.appendChild(b);
  }
  $("mix-bpm").addEventListener("input", renderMix);
  $("mix-tap-btn").addEventListener("click", handleMixTap);
  document.addEventListener("keydown", (e) => {
    if (e.code !== "Space" || e.repeat || $("page-mix").hidden) return;
    const tag = (e.target.tagName || "").toLowerCase();
    if (["input", "textarea", "select", "button"].includes(tag) || e.target.isContentEditable) return;
    e.preventDefault();
    handleMixTap();
  });
  $("mix-import-btn").addEventListener("click", () => {
    const v = state.tapBpm != null ? state.tapBpm : state.autoBpm;
    if (v != null) {
      $("mix-bpm").value = v.toFixed(1);
      renderMix();
      toast(`已导入测速 BPM ${v.toFixed(1)}`);
    }
  });
  const qb = parseFloat(new URLSearchParams(location.search).get("bpm"));
  if (isFinite(qb) && qb >= 20 && qb <= 300) $("mix-bpm").value = qb;
  renderMix();
})();


// ---------- 拖放通用 ----------
function setupDrop(zone, cb) {
  if (!zone) return;
  zone.addEventListener("dragover", (e) => {
    e.preventDefault();
    zone.classList.add("dragover");
  });
  zone.addEventListener("dragleave", () => zone.classList.remove("dragover"));
  zone.addEventListener("drop", (e) => {
    e.preventDefault();
    zone.classList.remove("dragover");
    const paths = [...e.dataTransfer.files]
      .map(f => (window.webUtils && window.webUtils.getPathForFile) ? window.webUtils.getPathForFile(f) : f.path)
      .filter(Boolean);
    if (paths.length) cb(paths);
  });
}

// 防止文件拖到非投放区域时 Electron 导航走本地文件、离开应用界面。
document.addEventListener("dragover", (e) => e.preventDefault());
document.addEventListener("drop", (e) => e.preventDefault());

// ---------- 启动 ----------
init().catch((error) => {
  console.error(error);
  toast(`初始化失败：${error.message || error}`);
});
// 支持 ?page=download 直接开到某一页。
const startPage = new URLSearchParams(location.search).get("page");
if (startPage && PAGE_META[startPage]) goto(startPage);
