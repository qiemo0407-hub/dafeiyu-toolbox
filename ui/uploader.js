// UP 主批量下载页（独立于 renderer.js，零改动约定下新增的功能页）。
// 渲染 shim 暴露的 window.chumo API；任务入队复用 renderer.js 同款 payload 形状
// （downloadStart 的 webpage_url/title/audioOnly/audioFormat/selectedHeight），
// 下载执行、并发、限速、通知全部走 Rust 侧现有下载队列，无新增后端状态。
// 本页任务面板独立监听 tasks:list / task:update，与视频解析页互不干扰。
(() => {
  "use strict";
  const api = window.chumo;
  if (!api) return;
  const $ = (id) => document.getElementById(id);

  // ---------------------------------------------------------------- 页面注册
  // renderer.js 顶层 const PAGE_META 无法直接赋值，但全局词法环境的 const 对象
  // 的属性可以扩展：这里补上 uploader 页的标题/副标题，goto() 才能切换本页。
  try {
    PAGE_META.uploader = ["UP 主批量下载", "贴 UP 主页链接，勾选 TA 的视频组合批量下载"];
  } catch (e) {
    console.warn("PAGE_META 注册失败（renderer.js 加载顺序异常？）", e);
  }

  // ---------------------------------------------------------------- 状态
  let videos = [];        // UploaderVideo[]（Rust 侧返回）
  let audioOnly = false;  // 下载内容：视频 / 只要音频
  let audioFormat = "m4a";

  const fmtRow = $("up-fmt-row");
  const listBtn = $("up-list-btn");
  const listPanel = $("up-list-panel");
  const downloadBtn = $("up-download-btn");
  const msgEl = $("up-msg");

  // ---------------------------------------------------------------- 视频列表
  function fmtDuration(sec) {
    if (sec == null || isNaN(sec)) return "--:--";
    const s = Math.round(sec);
    const m = Math.floor(s / 60);
    const h = Math.floor(m / 60);
    if (h > 0) return `${h}:${String(m % 60).padStart(2, "0")}:${String(s % 60).padStart(2, "0")}`;
    return `${m}:${String(s % 60).padStart(2, "0")}`;
  }
  function fmtView(n) {
    if (n == null) return "";
    if (n >= 10000) return `${(n / 10000).toFixed(1)} 万播放`;
    return `${n} 播放`;
  }

  function renderList() {
    const box = $("up-list");
    box.innerHTML = "";
    for (const v of videos) {
      const row = document.createElement("label");
      row.className = "up-video-row";
      const dur = document.createElement("span");
      dur.className = "up-video-meta";
      dur.textContent = fmtDuration(v.duration);
      const cb = document.createElement("input");
      cb.type = "checkbox";
      cb.dataset.vid = v.id;
      const title = document.createElement("span");
      title.className = "up-video-title";
      title.textContent = v.title;
      title.title = v.title;
      const view = document.createElement("span");
      view.className = "up-video-meta";
      view.textContent = fmtView(v.view_count);
      row.append(cb, dur, title, view);
      row.addEventListener("change", updateDownloadBtn);
      box.appendChild(row);
    }
  }

  function checkedVideos() {
    return Array.from($("up-list").querySelectorAll("input[type=checkbox]"))
      .filter((cb) => cb.checked)
      .map((cb) => videos.find((v) => v.id === cb.dataset.vid))
      .filter(Boolean);
  }

  function updateDownloadBtn() {
    const n = checkedVideos().length;
    downloadBtn.disabled = n === 0;
    downloadBtn.textContent = n === 0 ? "下载选中的 0 条视频" : `下载选中的 ${n} 条视频`;
  }

  function setChecks(pred) {
    for (const cb of $("up-list").querySelectorAll("input[type=checkbox]")) {
      const v = videos.find((x) => x.id === cb.dataset.vid);
      cb.checked = pred(v);
    }
    updateDownloadBtn();
  }
  $("up-check-all").addEventListener("click", () => setChecks(() => true));
  $("up-check-none").addEventListener("click", () => setChecks(() => false));
  // 只选最近 10 条：列表按最新在前排列，按索引勾选
  $("up-check-recent").addEventListener("click", () => {
    setChecks(() => false);
    const cbs = Array.from($("up-list").querySelectorAll("input[type=checkbox]"));
    cbs.slice(0, 10).forEach((cb) => (cb.checked = true));
    updateDownloadBtn();
  });

  // ---------------------------------------------------------------- 列举
  function showMsg(text, kind) {
    msgEl.textContent = text;
    msgEl.className = `probe-msg ${kind}`;
    msgEl.hidden = !text;
  }

  listBtn.addEventListener("click", async () => {
    const input = $("up-input").value.trim();
    if (!input) { showMsg("先粘贴 UP 主页链接或纯数字 UID", "warn"); return; }
    const limit = parseInt($("up-limit").value, 10) || 0;
    listBtn.disabled = true;
    listBtn.textContent = "加载中…";
    showMsg("", "");
    const r = await api.uploaderList(input, limit);
    listBtn.disabled = false;
    listBtn.textContent = "列出视频";
    if (r.error) { showMsg(r.error, "error"); return; }
    videos = r.videos || [];
    showMsg("", "");
    $("up-uploader-name").textContent = r.uploader ? `${r.uploader} 的投稿` : "视频列表";
    $("up-count").textContent = `共 ${videos.length} 条`;
    listPanel.hidden = false;
    renderList();
    // 默认勾选前 10 条（列表最新在前）
    setChecks((v, i) => i < 10);
  });

  $("up-input").addEventListener("keydown", (e) => {
    if (e.key === "Enter") listBtn.click();
  });

  // ---------------------------------------------------------------- 下载模式
  function refreshMode() {
    $("up-mode-video").classList.toggle("active", !audioOnly);
    $("up-mode-audio").classList.toggle("active", audioOnly);
    fmtRow.hidden = !audioOnly;
  }
  $("up-mode-video").addEventListener("click", () => { audioOnly = false; refreshMode(); });
  $("up-mode-audio").addEventListener("click", () => { audioOnly = true; refreshMode(); });
  for (const pill of fmtRow.querySelectorAll("[data-ufmt]")) {
    pill.addEventListener("click", () => {
      audioFormat = pill.dataset.ufmt;
      for (const p of fmtRow.querySelectorAll("[data-ufmt]")) p.classList.toggle("active", p === pill);
    });
  }
  refreshMode();

  // ---------------------------------------------------------------- 入队（复用 renderer 的 payload 形状）
  downloadBtn.addEventListener("click", async () => {
    const picked = checkedVideos();
    if (!picked.length) return;
    downloadBtn.disabled = true;
    let added = 0;
    const errors = [];
    for (const v of picked) {
      const r = await api.downloadStart({
        webpage_url: v.url,
        title: v.title,
        input: v.url,
        audioOnly,
        audioFormat: audioOnly ? audioFormat : "m4a",
        selectedHeight: 0,
      });
      if (r.error) errors.push(`${v.title}：${r.error}`);
      else added += 1;
    }
    downloadBtn.disabled = false;
    updateDownloadBtn();
    if (added) showMsg(`已加入 ${added} 个下载任务`, "ok");
    if (errors.length) showMsg(`${errors.length} 条加入失败：${errors[0]}`, "error");
    renderTasks();
  });

  // ---------------------------------------------------------------- 独立任务面板
  let tasks = [];
  function taskRow(t) {
    const fail = t.status === "failed";
    const row = document.createElement("div");
    row.className = "task-row";
    row.innerHTML = `
      <div class="task-top">
        <div class="task-title" title="${esc(t.title || "")}">${esc(t.title || "未命名")}</div>
        <div class="task-quality">${esc(t.qualityText || "")}</div>
        <div class="task-status ${t.status}">${esc(t.statusText || t.status || "")}</div>
      </div>
      <div class="task-bar"><div class="task-bar-fill ${fail ? "fail" : ""}" style="width:${Math.round((t.progress || 0) * 100)}%"></div></div>
      <div class="task-bottom">
        <span>${esc(t.detailText || "")}</span>
        <div class="task-actions">
          <button data-act="cancel" data-id="${esc(t.id)}" ${t.status === "running" ? "" : "hidden"}>取消</button>
          <button data-act="retry" data-id="${esc(t.id)}" ${t.status === "failed" ? "" : "hidden"}>重试</button>
          <button data-act="remove" data-id="${esc(t.id)}">移除</button>
        </div>
      </div>`;
    return row;
  }
  function esc(s) {
    return String(s == null ? "" : s).replace(/[&<>"']/g, (c) => ({
      "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
    })[c]);
  }
  function renderTasks() {
    const box = $("up-task-list");
    if (!tasks.length) {
      box.innerHTML = `<div class="empty">
        <div class="empty-ico">📥</div>
        <div>还没有下载任务</div>
        <div class="empty-steps">1 粘贴 UP 主页 → 2 勾选视频 → 3 加入队列</div>
      </div>`;
      return;
    }
    box.innerHTML = "";
    for (const t of tasks) box.appendChild(taskRow(t));
  }
  $("up-clear-tasks-btn").addEventListener("click", async () => {
    await api.downloadClearFinished();
    renderTasks();
  });
  $("up-task-list").addEventListener("click", async (e) => {
    const btn = e.target.closest("button[data-act]");
    if (!btn) return;
    const { act, id } = btn.dataset;
    if (act === "cancel") await api.downloadCancel(id);
    else if (act === "retry") await api.downloadRetry(id);
    else if (act === "remove") await api.downloadRemove(id);
  });

  api.on("tasks:list", (list) => { tasks = list || []; renderTasks(); });
  api.on("task:update", (t) => {
    const idx = tasks.findIndex((x) => x.id === t.id);
    if (idx >= 0) tasks[idx] = t;
    else tasks.push(t);
    renderTasks();
  });
})();
