// Tauri 适配层：把原 Electron preload 暴露的 window.chumo / window.webUtils 形状原样还原，
// 让 renderer.js（1,336 行界面逻辑）零改动跑在 WebView2 里。
(() => {
  const tauri = window.__TAURI__;
  if (!tauri) {
    console.error("__TAURI__ 未注入：请确认 withGlobalTauri=true");
    return;
  }
  const invoke = tauri.core.invoke;
  const listen = tauri.event.listen;

  // IPC 通道名 → Rust 命令名（':' 换成 '_'，camelCase 转 snake_case）。
  const COMMANDS = {
    "settings:get": "settings_get",
    "settings:set": "settings_set",
    "env:info": "env_info",

    probe: "probe",
    "probe:batch": "probe_batch",
    "download:start": "download_start",
    "download:batch": "download_batch",
    "download:cancel": "download_cancel",
    "download:cancelAll": "download_cancel_all",
    "download:retry": "download_retry",
    "download:remove": "download_remove",
    "download:clearFinished": "download_clear_finished",
    "download:log": "download_log",
    "download:recent": "download_recent",
    "download:dirStats": "download_dir_stats",
    "download:openFolder": "download_open_folder",

    "login:start": "login_start",
    "login:cancel": "login_cancel",
    "login:logout": "login_logout",
    "login:status": "login_status",

    "extract:addFiles": "extract_add_files",
    "extract:start": "extract_start",
    "extract:cancel": "extract_cancel",
    "extract:retry": "extract_retry",
    "extract:remove": "extract_remove",
    "extract:clearFinished": "extract_clear_finished",

    "convert:matrix": "convert_matrix",
    "convert:start": "convert_start",
    "convert:cancel": "convert_cancel",
    "convert:remove": "convert_remove",
    "convert:clearFinished": "convert_clear_finished",

    "unlock:addFiles": "unlock_add_files",
    "unlock:start": "unlock_start",
    "unlock:cancel": "unlock_cancel",
    "unlock:retry": "unlock_retry",
    "unlock:remove": "unlock_remove",
    "unlock:clearFinished": "unlock_clear_finished",

    "bpm:detect": "bpm_detect",

    "uploader:list": "uploader_list",

    "dialog:selectDir": "dialog_select_dir",
    "dialog:selectFiles": "dialog_select_files",
    "shell:openPath": "shell_open_path",
    "shell:showInFolder": "shell_show_in_folder",
    "desktop:createShortcut": "desktop_create_shortcut",
    "appearance:get": "appearance_get",
    "appearance:choose": "appearance_choose",
    "appearance:clear": "appearance_clear",
    "docs:tech": "docs_tech",
  };

  // 参数名与 Rust 侧参数名保持一致（见 src-tauri/src/commands.rs）。
  const ARG_NAMES = {
    "settings:set": "patch",
    "probe": "input",
    "probe:batch": "list",
    "download:start": "payload",
    "download:batch": "payloads",
    "download:cancel": "id",
    "download:retry": "id",
    "download:remove": "id",
    "download:log": "id",
    "extract:addFiles": "paths",
    "extract:start": "payload",
    "extract:cancel": "id",
    "extract:retry": "id",
    "extract:remove": "id",
    "convert:start": "payload",
    "convert:cancel": "id",
    "convert:remove": "id",
    "unlock:addFiles": "paths",
    "unlock:start": "payload",
    "unlock:cancel": "id",
    "unlock:retry": "id",
    "unlock:remove": "id",
    "bpm:detect": "path",
    "dialog:selectFiles": "filters",
    "shell:openPath": "path",
    "shell:showInFolder": "path",
  };

  function call(channel, value) {
    const command = COMMANDS[channel];
    if (!command) return Promise.reject(new Error(`未知通道：${channel}`));
    const argName = ARG_NAMES[channel];
    const args = argName === undefined ? {} : { [argName]: value };
    return invoke(command, args);
  }

  // ---------- 拖放：WebView2 的文件拖放由 Tauri 接管，这里转成 DOM drop 事件 ----------
  let droppedPaths = [];
  function getPathForFile(file) {
    if (!file) return "";
    if (droppedPaths.length === 1) return droppedPaths[0];
    const hit = droppedPaths.find((p) => p.split(/[\\/]/).pop() === file.name);
    return hit || file.name;
  }
  window.webUtils = { getPathForFile };

  function elementAt(position) {
    const scale = window.devicePixelRatio || 1;
    const x = position ? position.x / scale : window.innerWidth / 2;
    const y = position ? position.y / scale : window.innerHeight / 2;
    return document.elementFromPoint(x, y) || document.body;
  }

  function dispatchDrop(paths, position) {
    droppedPaths = paths;
    const target = elementAt(position);
    const dt = new DataTransfer();
    for (const path of paths) {
      const name = path.split(/[\\/]/).pop();
      try {
        dt.items.add(new File([], name));
      } catch (e) {
        /* 个别环境下 File 构造受限，忽略 */
      }
    }
    target.dispatchEvent(
      new DragEvent("drop", { bubbles: true, cancelable: true, dataTransfer: dt })
    );
  }

  try {
    const webview = tauri.webview.getCurrentWebview();
    webview.onDragDropEvent((event) => {
      const payload = event.payload || {};
      if (payload.type === "enter" || payload.type === "over") {
        if (payload.paths && payload.paths.length) droppedPaths = payload.paths;
      } else if (payload.type === "drop") {
        dispatchDrop(payload.paths || [], payload.position);
      }
    });
  } catch (e) {
    console.warn("拖放事件桥接失败：", e);
  }

  // ---------- window.chumo ----------
  window.chumo = {
    settingsGet: () => call("settings:get"),
    settingsSet: (patch) => call("settings:set", patch),
    envInfo: () => call("env:info"),

    probe: (input) => call("probe", input),
    probeBatch: (list) => call("probe:batch", list),
    downloadStart: (payload) => call("download:start", payload),
    downloadBatch: (payloads) => call("download:batch", payloads),
    downloadCancel: (id) => call("download:cancel", id),
    downloadCancelAll: () => call("download:cancelAll"),
    downloadRetry: (id) => call("download:retry", id),
    downloadRemove: (id) => call("download:remove", id),
    downloadClearFinished: () => call("download:clearFinished"),
    downloadLog: (id) => call("download:log", id),
    downloadRecent: () => call("download:recent"),
    downloadDirStats: () => call("download:dirStats"),
    openDownloadFolder: () => call("download:openFolder"),

    loginStart: () => call("login:start"),
    loginCancel: () => call("login:cancel"),
    loginLogout: () => call("login:logout"),
    loginStatus: () => call("login:status"),

    extractAddFiles: (paths) => call("extract:addFiles", paths),
    extractStart: (payload) => call("extract:start", payload),
    extractCancel: (id) => call("extract:cancel", id),
    extractRetry: (id) => call("extract:retry", id),
    extractRemove: (id) => call("extract:remove", id),
    extractClearFinished: () => call("extract:clearFinished"),

    convertMatrix: () => call("convert:matrix"),
    convertStart: (payload) => call("convert:start", payload),
    convertCancel: (id) => call("convert:cancel", id),
    convertRemove: (id) => call("convert:remove", id),
    convertClearFinished: () => call("convert:clearFinished"),

    unlockAddFiles: (paths) => call("unlock:addFiles", paths),
    unlockStart: (payload) => call("unlock:start", payload),
    unlockCancel: (id) => call("unlock:cancel", id),
    unlockRetry: (id) => call("unlock:retry", id),
    unlockRemove: (id) => call("unlock:remove", id),
    unlockClearFinished: () => call("unlock:clearFinished"),

    bpmDetect: (path) => call("bpm:detect", path),

    uploaderSaved: (paths) => invoke("uploader_saved", {paths}),
    uploaderDetail: (id) => invoke("uploader_detail", { id }),
    uploaderList: (input, limit) => invoke("uploader_list", { input, limit: limit || null }),

    selectDir: () => call("dialog:selectDir"),
    selectFiles: (filters) => call("dialog:selectFiles", filters),
    openPath: (path) => call("shell:openPath", path),
    showInFolder: (path) => call("shell:showInFolder", path),
    createShortcut: () => call("desktop:createShortcut"),
    appearanceGet: () => call("appearance:get"),
    appearanceChoose: () => call("appearance:choose"),
    appearanceClear: () => call("appearance:clear"),

    openTechDoc: () => call("docs:tech"),

    on: (channel, cb) => {
      let disposed = false;
      let unlisten = null;
      listen(channel, (event) => cb(event.payload)).then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      });
      return () => {
        disposed = true;
        if (unlisten) unlisten();
      };
    },
  };

  // ---------- 前端就绪上报（替代 Rust 侧写死的 1.5 秒盲等） ----------
  // 对应 Electron 版 did-finish-load → rendererReady。load 时所有脚本都已执行完，
  // renderer.js 的事件监听（app:navigate / app:toast / 各任务 list/update）都已装好，
  // 此时通知 Rust 消费 pending 的右键动作与 --page= 跳转。
  window.addEventListener("load", () => {
    try {
      invoke("frontend_ready").catch(() => { /* 兜底线程会兜住 */ });
    } catch (e) { /* 忽略：Rust 侧 3 秒兜底 */ }
  });
})();
