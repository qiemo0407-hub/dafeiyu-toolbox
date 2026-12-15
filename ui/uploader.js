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
    PAGE_META.uploader = ["UP 主批量下载", "点击语言标签可单独选择分 P，切换策略可恢复统一选择"];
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
  const emptyEl = $("up-empty");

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

  const strategy = $('up-strategy') || {value:'first'};
  let submitting = false;
  const storeKey='dfy.uploader.completed.v1';
  let records=[];
  try {const saved=JSON.parse(localStorage.getItem(storeKey)||'[]');if(Array.isArray(saved))records=saved.filter(x=>x?.key && x.path).slice(0,2000);}catch(_){}
  const tracked=new Map();
  function taskKey(id,page,audio,format,height,dir,group){
    return JSON.stringify([id,page,audio?format:'video',audio?0:height,dir,group]);
  }
  function showRecords(){
    const el=$('up-log-items');if(!el)return;
    el.textContent=records.length?`共 ${records.length} 条，显示最近 50 条`:'暂无记录，仅记录本版批量页完成且有输出路径的任务。';
    for(const entry of records.slice(0,50)){
      const row=document.createElement('div');row.textContent=entry.name+' · '+entry.mode+' · '+entry.time;row.title=entry.path;row.append(document.createElement('br'));
      const button=document.createElement('button');button.className='btn-mini';button.textContent='显示文件';button.onclick=async()=>{if((await api.uploaderSaved([entry.path]))[0])api.showInFolder(entry.path);else toast('原文件已移动或删除');};row.append(button);el.append(row);
    }
  }
  function completed(t){
    const item=tracked.get(t.id);if(!item)return;
    if(t.status==='finished'){
      tracked.delete(t.id);if(!t.outputPath)return;
      records=[{...item,path:t.outputPath,time:new Date().toLocaleString()},...records.filter(x=>x.key!==item.key)].slice(0,2000);
      try{localStorage.setItem(storeKey,JSON.stringify(records));}catch(_){showMsg('历史记录只能保留到本次关闭','warn');}showRecords();refreshHistory();
    }else if(['failed','cancelled'].includes(t.status))tracked.delete(t.id);
  }
  showRecords();
  function chosen(v){return selectParts(v.pages,strategy.value,v.picks);}
  function language(p, cn) {
    if (p.page === cn) return '中文';
    const name = String(p.part||'').trim().replace(/^[【\[]([^】\]]+)[】\]]/, '$1-');
    for (const [tag,rx] of [['日语',/^(?:日[语文配]?|JP|JA)(?:版|配音|语音)?(?:$|[\s:：·_—-])/i],['英语',/^(?:英[语文配]?|EN)(?:版|配音|语音)?(?:$|[\s:：·_—-])/i],['韩语',/^(?:[韩韓][语文配]?|KR|KO)(?:版|配音|语音)?(?:$|[\s:：·_—-])/i]]) {
      if (rx.test(name)) return tag;
    }
    return `P${p.page}`;
  }
  function pageUI(v,wrap,cb) {
    const pp=v.pages;
    if(!pp?.length || pp.length===1) return;
    const panel=document.createElement('div'); panel.className='up-parts';panel.hidden=true;
    const bar=document.createElement('div');bar.className='part-buttons';
    const head=document.createElement('button');head.className='part-more';head.setAttribute('aria-expanded','false');
    head.onclick=()=>{ panel.hidden=!panel.hidden;head.setAttribute('aria-expanded',String(!panel.hidden)); };
    const inputs=[], chips=[], cn=chinesePage(pp);
    const reset=document.createElement('button');
    reset.textContent='重置'; reset.title='恢复底部的分 P 策略';
    reset.onclick=()=>{if(!submitting){v.picks=null; v.sync(); applyFilter();}};
    function changePart(p,on){
      if(submitting)return;
      v.picks=new Set(cb.checked ? chosen(v) : []);
      if(on)v.picks.add(p.page);else v.picks.delete(p.page);
      cb.checked=v.picks.size>0;
      if (!cb.checked) v.picks=null;
      v.sync(); applyFilter();
    }
    for(const [index,p] of pp.entries()){
      if(index<4){
        const chip=document.createElement('button');chip.textContent=language(p,cn);
        chip.title=`P${p.page} · ${p.part}`;chip.setAttribute('aria-label',chip.title);
        chip.onclick=()=>changePart(p,!cb.checked||!chosen(v).includes(p.page));
        chips.push(chip);bar.append(chip);
      }
      const label=document.createElement('label'), input=document.createElement('input');input.type='checkbox';inputs.push(input);
      label.append(input,`P${p.page} · ${p.part}  ${fmtDuration(p.duration)}`);panel.append(label);
      input.onchange=()=>changePart(p,input.checked);
    }
    v.sync=()=>{const selected=chosen(v);
      reset.hidden=!v.picks;
      head.textContent=`${pp.length}P ▾`+(cb.checked&&!selected.length?' 请选择':'');
      head.title='展开全部分 P 和完整标题';
      const set=new Set(selected);
      inputs.forEach((el,i)=>{el.disabled=submitting;el.checked=cb.checked&&set.has(pp[i].page);});
      chips.forEach((el,i)=>el.setAttribute('aria-pressed',String(inputs[i].checked)));
    };
    bar.append(head, reset);wrap.querySelector('.up-copy').append(bar);wrap.append(panel);v.sync();
  }
  strategy.onchange=()=>{for(const v of videos){v.picks=null;v.sync?.();}applyFilter();updateDownloadBtn();};
  const details = new Map();
  let observer, pending = new Set(), active = 0, paused = false;
  function pumpDetails() {
    if (paused || active >= 2 || !pending.size) return;
    const row = pending.values().next().value;
    pending.delete(row);
    active++;
    row.loadDetail().finally(() => {
      setTimeout(() => { active--; pumpDetails(); }, 400);
    });
  }
  function coverUrl(url) {
    const src = String(url || '').replace(/^(?:http:)?\/\//i,'https://');
    return /^https:\/\/(?:[\w-]+\.)+hdslb\.com\//i.test(src) ? src : '';
  }
  function renderList() {
    const box = $("up-list");
    if (observer) observer.disconnect();
    pending.clear();
    paused = false;
    observer = new IntersectionObserver(entries => {
      for (const item of entries) {
        if (!item.isIntersecting) pending.delete(item.target);
        else {
          const image = item.target.querySelector('.up-cover img');
          if (image) image.loading = 'eager';
          if (!item.target.started && item.target.loadDetail) pending.add(item.target);
        }
      }
      pumpDetails(); pumpDetails();
    }, {root:$('page-uploader') || null, rootMargin:'160px 0px'});
    box.innerHTML = "";
    for (const v of videos) {
      Object.assign(v, details.get(v.id));
      const row = document.createElement("div");
      row.className = "up-video-row";
      row.onclick=e=>{if(!e.target.closest('button,input'))cb.click();};
      const dur = document.createElement("span");
      dur.className = "up-video-meta";
      dur.textContent = fmtDuration(v.duration);
      const cb = document.createElement("input");
      cb.type = "checkbox";
      cb.dataset.vid = v.id;
      const title = document.createElement("span");
      title.className = "up-video-title";
      const cover = document.createElement('span');
      cover.className = 'up-cover';
      const img = document.createElement('img');
      img.loading = 'lazy'; img.alt = ''; img.referrerPolicy = 'no-referrer';
      img.onerror = () => { img.hidden = true; };
      img.onload = () => { img.hidden = false; img.style.opacity = '1'; };
      // Keep a layout box: WebView2 cannot schedule hidden lazy images.
      img.style.opacity = '0';
      cover.append('暂无封面', img, dur);
      const copy = document.createElement('span');
      copy.className = 'up-copy';
      const view = document.createElement('span');
      view.className = 'up-video-meta';
      copy.append(title,view);
      const badge=document.createElement('span');badge.className='saved-state';badge.hidden=true;
      row.append(cb,cover,copy,badge);
      const hasTitle = () => v.title && v.title.trim() !== v.id && !/^BV[\da-z]{10}$/i.test(v.title.trim());
      function paint(fallback) {
        title.textContent = hasTitle() ? v.title : fallback;
        cb.setAttribute('aria-label',`选择 ${title.textContent}`);
        title.title = title.textContent;
        view.textContent = [hasTitle()?category(v.title):'',v.id,fmtView(v.view_count)].filter(Boolean).join(' · ');
        dur.textContent = fmtDuration(v.duration); dur.hidden = !(v.duration > 0);
        const src = coverUrl(v.thumbnail);
        if (src && img.src !== src) {
          img.hidden = false;
          img.style.opacity = '0';
          img.src = src;
        }
      }
      paint('等待加载标题');
      if (!v.pages?.length && api.uploaderDetail) {
        row.loadDetail = () => row.inflight ||= (async () => {
          row.started = true;
          paint('正在加载标题…');
          try {
            const d = await api.uploaderDetail(v.id);
            if (!row.isConnected) return;
            if (d.limited) {
              paused = true;
              showMsg('平台限制了详情请求，部分标题和封面暂时不可用，请稍后重新列出视频。','warn');
              for (const other of box.querySelectorAll('.up-video-title')) if(other.textContent==='等待加载标题') other.textContent='暂未获取标题';
            } else if (d.title) {
              const valid = Object.fromEntries(Object.entries(d).filter(([,x]) => x != null && x !== ''));
              Object.assign(v,valid); pageUI(v,wrap,cb);
              if (details.size >= 500) details.delete(details.keys().next().value);
              details.set(v.id,valid);
            }
          } catch (_) { /* 单条失败仍可勾选 */ }
          paint('暂未获取标题'); if(row.isConnected)applyFilter();
        })();
      }
      row.addEventListener("change", updateDownloadBtn);
      const wrap=document.createElement('div');wrap.className='up-item';wrap.append(row);box.appendChild(wrap);
      cb.addEventListener('change',()=>v.sync?.());
      observer.observe(row);
      if(v.pages?.length) pageUI(v,wrap,cb);
    }
  }

  const searchBox=$('up-find'), kindBox=$('up-kind');
  const missing=$('up-missing');
  let savedKeys=new Set(), preferences={}, revision=0;
  function qualityHeight(settings){return Math.min(Number($('up-quality')?.value||settings.maxHeight||1080),Number(settings.maxHeight)||1080);}
  async function refreshHistory(){
    if(!missing)return;
    const id=++revision;
    try{
      const [settings,exists]=await Promise.all([api.settingsGet(),records.length?api.uploaderSaved(records.map(x=>x.path)):[]]);
      if(id!==revision)return;
      preferences=settings;savedKeys=new Set(records.filter((x,i)=>exists[i]).map(x=>x.key));applyFilter();
    }catch(_){if(id===revision){savedKeys.clear();applyFilter();showMsg('未能核对下载历史，已保留全部投稿。','warn');}}
  }
  missing?.addEventListener('click',()=>{missing.setAttribute('aria-pressed',String(missing.getAttribute('aria-pressed')!=='true'));applyFilter();refreshHistory();});
  $('up-quality')?.addEventListener('change',applyFilter);
  $('up-organize')?.addEventListener('change',applyFilter);
  function category(title) {
    const t=title.replace(/\s/g,'').toUpperCase();
    if(/角色PV|角色预告/.test(t))return '角色PV';
    if(/角色演示|角色展示/.test(t))return '角色演示';
    if(/版本PV|版本预告/.test(t))return '版本PV';
    if(/剧情|动画|过场/.test(t))return '剧情动画';
    if(/音乐|MV|OST|原声|演奏/.test(t))return '音乐MV';
    if(/前瞻|直播/.test(t))return '前瞻直播';
    return '其他';
  }
  function applyFilter(){
    if(!searchBox)return;
    const q=searchBox.value.trim().toLowerCase(), kind=kindBox.value;
    let count=0,unknown=0;
    $('up-list').querySelectorAll('.up-item').forEach((row,i)=>{
      const v=videos[i];const known=v.title && v.title!==v.id;
      if(!known)unknown++;
      row.hidden=!(String(v.title+' '+v.id).toLowerCase().includes(q)&&(!kind||(known&&category(v.title)===kind)));
      if(missing){
        const nums=chosen(v),group=$('up-organize').checked?category(v.title):'';
        const saved=nums.length>0 && nums.every(n=>savedKeys.has(taskKey(v.id,n,audioOnly,audioFormat,qualityHeight(preferences),preferences.downloadDir||'',group)));
        const badge=row.querySelector('.saved-state');badge.hidden=!saved;badge.textContent=saved?'✓ 已下载':'';
        if(saved && missing.getAttribute('aria-pressed')==='true')row.hidden=true;
      }
      if(!row.hidden)count++;
    });
    $('up-summary').textContent=`显示 ${count} / ${videos.length} 条`+(unknown?` · ${unknown} 条标题待加载`:'');
    if($('up-no-match'))$('up-no-match').hidden=count!==0;
    updateDownloadBtn();
  }
  searchBox?.addEventListener('input',applyFilter);kindBox?.addEventListener('change',applyFilter);
  $('invert')?.addEventListener('click',()=>{for(const cb of $('up-list').querySelectorAll('input[data-vid]'))if(!cb.closest('.up-item').hidden)cb.checked=!cb.checked;videos.forEach(v=>v.sync?.());updateDownloadBtn();});
  function checkedVideos() {
    return Array.from($("up-list").querySelectorAll("input[data-vid]"))
      .map((cb,i) => cb.checked && !cb.closest(".up-item").hidden && videos[i])
      .filter(Boolean);
  }

  function updateDownloadBtn() {
    const selection=checkedVideos();const n=selection.length;
    const summary=$('up-total');
    if(summary){
      const counts=selection.map(chosen);
      const total=counts.some(x=>!x.length)?'待确认分 P':counts.reduce((s,x)=>s+x.length,0)+' 个任务';
      summary.textContent=`已选 ${n} 条 · ${total}`;
      summary.title=selection.some(v=>v.picks)?'包含单独指定的分 P，去重后实际入队数可能减少':'仅处理当前筛选的勾选项，去重后实际入队数可能减少';
    }
    downloadBtn.disabled = submitting || n === 0;
    const noun = audioOnly ? "音频" : "视频";
    downloadBtn.textContent = summary ? (submitting?'正在处理…':`下载${noun}`) : `下载选中的 ${n} 条${noun}`;
  }

  function setChecks(pred) {
    let index = 0;
    for (const cb of $("up-list").querySelectorAll("input[data-vid]")) {
      const v = videos[index];
      if (!cb.closest('.up-item').hidden) cb.checked = Boolean(v && pred(v,index));
      v.sync?.();
      index += 1;
    }
    updateDownloadBtn();
  }
  $("up-check-all").addEventListener("click", () => setChecks(() => true));
  $("up-check-none").addEventListener("click", () => setChecks(() => false));
  // 只选最近 10 条：列表按最新在前排列，按索引勾选
  $("up-check-recent").addEventListener("click", () => {
    setChecks(() => false);
    const cbs = Array.from($("up-list").querySelectorAll("input[data-vid]"));
    cbs.filter(cb=>!cb.closest(".up-item").hidden).slice(0, 10).forEach((cb) => (cb.checked = true));
    videos.forEach(v=>v.sync?.());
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
    // 发起新查询就清掉上一份列表，避免查询失败后仍能误下旧 UP 主的视频。
    if (observer) observer.disconnect();
    pending.clear();
    videos = [];
    $("up-list").innerHTML = "";
    listPanel.hidden = true;
    $("up-count").textContent = "";
    $("up-uploader-name").textContent = "视频列表";
    if (emptyEl) emptyEl.hidden = false;
    updateDownloadBtn();
    try {
      const r = await api.uploaderList(input, limit);
      if (!r || r.error) {
        showMsg((r && r.error) || "加载 UP 主视频失败", "error");
        return;
      }
      videos = Array.isArray(r.videos) ? r.videos : [];
      showMsg("", "");
      $("up-uploader-name").textContent = r.uploader ? `${r.uploader} 的投稿` : "视频列表";
      $("up-count").textContent = `共 ${videos.length} 条`;
      listPanel.hidden = false;
      if (emptyEl) emptyEl.hidden = true;
      if (typeof applyUploaderDefaults==='function') applyUploaderDefaults(window.savedPreferences || {});
      renderList();
      // 默认勾选前 10 条（列表最新在前）。
      if(searchBox){searchBox.value='';kindBox.value='';applyFilter();}
      setChecks((v, i) => i < 10);
      refreshHistory();
    } catch (error) {
      showMsg(`加载失败：${errorText(error)}`, "error");
    } finally {
      listBtn.disabled = false;
      listBtn.textContent = "列出视频";
    }
  });

  $("up-input").addEventListener("keydown", (e) => {
    if (e.key === "Enter") listBtn.click();
  });

  // ---------------------------------------------------------------- 下载模式
  function refreshMode() {
    $("up-mode-video").classList.toggle("active", !audioOnly);
    $("up-mode-audio").classList.toggle("active", audioOnly);
    fmtRow.hidden = !audioOnly; if($('up-quality'))$('up-quality').hidden=audioOnly;
    if(videos.length)applyFilter();
    updateDownloadBtn();
  }
  $("up-mode-video").addEventListener("click", () => { audioOnly = false; refreshMode(); });
  $("up-mode-audio").addEventListener("click", () => { audioOnly = true; refreshMode(); });
  for (const pill of fmtRow.querySelectorAll("[data-ufmt]")) {
    pill.addEventListener("click", () => {
      audioFormat = pill.dataset.ufmt;
      applyFilter();
      for (const p of fmtRow.querySelectorAll("[data-ufmt]")) p.classList.toggle("active", p === pill);
    });
  }
  refreshMode();

  // ---------------------------------------------------------------- 入队（复用 renderer 的 payload 形状）
  downloadBtn.addEventListener("click", async () => {
    const picked = checkedVideos();
    if (!picked.length || submitting) return;
    const modeAudioOnly=audioOnly,modeAudioFormat=audioFormat;
    const requestedHeight=$('up-quality')?.value;
    submitting=true;listBtn.disabled=true;strategy.disabled=true;updateDownloadBtn();
    const jobs=[];let skipped=0;
    const archive=!!$('up-organize')?.checked, skip=!!$('up-skip')?.checked;
    try {
      const settings=api.settingsGet?await api.settingsGet():{};
      const height=Math.min(Number(requestedHeight||settings.maxHeight||1080),Number(settings.maxHeight)||1080);
      const mode=modeAudioOnly?modeAudioFormat.toUpperCase():`视频 ≤${height}P`;
      const keys=new Set([...tracked.values()].map(x=>x.key));
      for(const [idx,v] of picked.entries()) {
        if((strategy.value!=='first'||archive) && !v.pages?.length) {
          showMsg(`核对分 P：${idx+1}/${picked.length}`,'ok');
          const row=$('up-list').querySelectorAll('.up-video-row')[videos.indexOf(v)];
          if(!paused && row && row.loadDetail){ pending.delete(row); await row.loadDetail(); await new Promise(resolve=>setTimeout(resolve,400)); }
          if(!v.pages?.length) throw Error(`${v.title}：分 P 信息暂不可用，请稍后重试`);
        }
        const selected=chosen(v);
        if(!selected.length) throw Error(`${v.title}：请选择手动模式，展开分 P 勾选需要的版本`);
        for(const n of selected){
          const part=v.pages?.find(p=>p.page===n);
          const url=new URL(v.url);url.searchParams.set('p',n);
          const group=archive?category(v.title):'';
          const key=taskKey(v.id,n,modeAudioOnly,modeAudioFormat,height,settings.downloadDir||'',group);
          if(skip && keys.has(key)){skipped++;continue;}
          keys.add(key);
          jobs.push({url:url.href,title:v.pages?.length>1?`P${n} · ${part?.part || v.title}`:v.title,key,mode,group,n,height});
        }
      }
      if(skip && records.length){
        const byKey=new Map(records.map(x=>[x.key,x.path]));
        const matches=jobs.filter(x=>byKey.has(x.key));
        if(matches.length){
          const present=await api.uploaderSaved(matches.map(x=>byKey.get(x.key)));
          const found=new Set(matches.filter((x,i)=>present[i]).map(x=>x.key));
          for(let i=jobs.length-1;i>=0;i--)if(found.has(jobs[i].key)){jobs.splice(i,1);skipped++;}
        }
      }
    } catch(e){submitting=false;listBtn.disabled=false;strategy.disabled=false;videos.forEach(v=>v.sync?.());updateDownloadBtn();showMsg(errorText(e)+'。本批尚未入队。','warn');return;}
    // 入队是逐条异步的；固定本次操作的模式和格式，避免中途切换造成混合队列。
    
    
    downloadBtn.disabled = true;
    let added = 0;
    const errors = [];
    if(jobs.length>picked.length && !window.confirm(`已选 ${picked.length} 条投稿，共 ${jobs.length} 个分 P，确定加入队列？`)){
      submitting=false;listBtn.disabled=false;strategy.disabled=false;videos.forEach(v=>v.sync?.());updateDownloadBtn();showMsg('已取消，本批未入队。','warn');return;
    }
    try {
      for (const v of jobs) {
        try {
          const r = await api.downloadStart({
            archiveGroup:v.group, archivePart:v.n,
            webpage_url: v.url,
            title: v.title,
            input: v.url,
            audioOnly: modeAudioOnly,
            audioFormat: modeAudioOnly ? modeAudioFormat : "m4a",
            selectedHeight: v.height,
          });
          if (!r || r.error) errors.push(`${v.title}：${(r && r.error) || "加入失败"}`);
          else {
            added++;
            if(r.id){tracked.set(r.id,{key:v.key,name:v.title,mode:v.mode});const latest=tasks.find(t=>t.id===r.id);if(latest)completed(latest);}
          }
        } catch (error) {
          errors.push(`${v.title}：${errorText(error)}`);
        }
      }
    } finally {
      submitting=false;listBtn.disabled=false;strategy.disabled=false;videos.forEach(v=>v.sync?.());downloadBtn.disabled = false;
      updateDownloadBtn();
    }
    if(!added && !errors.length && skipped)showMsg(`已跳过 ${skipped} 个重复任务，未新增下载。`,'ok');
    if (added && errors.length) {
      showMsg(`已加入 ${added} 个下载任务；${errors.length} 条失败：${errors[0]}`, "error");
    } else if (added) {
      showMsg(`已加入 ${added} 个下载任务`+(skipped?`，跳过 ${skipped} 个重复任务`:''), "ok");
    } else if (errors.length) {
      showMsg(`${errors.length} 条加入失败：${errors[0]}`, "error");
    }
    renderTasks();
    if(added && window.savedPreferences?.stayAfterTask===false) goto("center");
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
          ${t.status==='finished'&&t.outputPath?`<button data-act="show" data-id="${esc(t.id)}">显示文件</button>`:''}
          <button data-act="cancel" data-id="${esc(t.id)}" ${["queued", "running", "merging"].includes(t.status) ? "" : "hidden"}>取消</button>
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
  function errorText(error) {
    return (error && error.message) ? error.message : String(error || "未知错误");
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
    const kind=$('up-task-filter')?.value;
    for (const t of tasks) if(!kind||kind===t.status||(kind==='running'&&t.status==='merging'))box.appendChild(taskRow(t));
    if(!box.children.length)box.innerHTML='<div class="empty">该分类下暂无任务</div>';
  }
  $('up-task-filter')?.addEventListener('change',renderTasks);
  $("up-clear-tasks-btn").addEventListener("click", async () => {
    await api.downloadClearFinished();
    renderTasks();
  });
  $("up-task-list").addEventListener("click", async (e) => {
    const btn = e.target.closest("button[data-act]");
    if (!btn) return;
    const { act, id } = btn.dataset;
    if (act === 'show') {const t=tasks.find(t=>t.id===id);if(t?.outputPath)api.showInFolder(t.outputPath);}
    else if (act === "cancel") await api.downloadCancel(id);
    else if (act === "retry") await api.downloadRetry(id);
    else if (act === "remove") await api.downloadRemove(id);
  });

  api.on("tasks:list", (list) => { tasks = list || []; tasks.forEach(completed); for(const id of tracked.keys())if(!tasks.some(t=>t.id===id))tracked.delete(id);renderTasks(); });
  api.on("task:update", (t) => {
    completed(t);
    const idx = tasks.findIndex((x) => x.id === t.id);
    if (idx >= 0) tasks[idx] = t;
    else tasks.push(t);
    renderTasks();
  });
})();
