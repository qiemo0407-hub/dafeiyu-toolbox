function applyUploaderDefaults(s){
 const val=['first','zh','all','manual'].includes(s.upStrategy)?s.upStrategy:'first';
 $('up-strategy').value=val;$('up-skip').checked=s.upSkip!==false;$('up-organize').checked=!!s.upOrganize;
 let grid=false;try{grid=localStorage.getItem('dfy.grid')==='true'}catch{}
 window.setDefaultView?.(s.upView==='last'||!s.upView?grid:s.upView==='tiles');
}
(()=>{
 const page=$('page-settings'),find=$('sc-search'),nav=$('sc-nav');
 const cats=[['常规与通知','管理窗口、剪贴板识别和任务完成提示。'],['下载与存储','管理文件位置、画质、带宽和命名规则。'],['UP 主批量','默认值用于下一次加载，不改变当前勾选或正在下载的任务。'],['音频与转换','选择提取格式、输出目录和资源管理器菜单。'],['外观','即时预览颜色、卡片与背景。'],['账号与引擎','查看 B 站登录状态与随包媒体引擎。']];
 const groups=Array.from(page.querySelectorAll('.settings-group'));const indexes=[0,0,1,2,3,4,5];
 const fields={
 'set-stay-after-task':['stayAfterTask',true], 'set-minimize-tray':['minimizeToTray',false],'set-clipboard-monitor':['clipboardMonitor',true],'set-auto-probe':['autoProbeClipboard',false],'set-notify':['notifyOnComplete',false],'set-sound':['soundOnComplete',false],
 'set-concurrent':['maxConcurrent',2],'set-new-task-position':['newTaskPosition','last'],'set-rate-limit':['downloadRateLimitKB',0],'set-max-height':['maxHeight',2160],'set-audio-format':['audioFormat','m4a'],'set-filename-template':['filenameTemplate','{title} [{bvid}].{format}'],'set-download-dir':['downloadDir',''],'set-playlist':['wholePlaylist',true],'set-playlist-single-folder':['playlistSingleFolder',false],
 'pref-strategy':['upStrategy','first'],'pref-view':['upView','last'],'pref-skip':['upSkip',true],'pref-group':['upOrganize',false],
 'pref-extract':['extractFormat','m4a'],'pref-same':['extractSameFolder',true],'pref-rename':['unlockRenameByMeta',true],'pref-cover':['unlockExportCover',false],'set-context-extract':['contextExtract',false],'set-context-convert-mp4':['contextConvertMp4',false],
 'set-theme':['theme','light'],'set-hide-promotions':['hidePromotions',false],'set-background-overlay':['backgroundOverlay',20],'set-card-blur':['cardBlur',10]
 };
 let active=2,previous='home',status='loaded',failure='',picked=new Set();
 const drafts=new Map(),invalid=new Map(),timers=new Map();
 const sample=['一夜安眠','日-一夜安眠','英-一夜安眠','韩-一夜安眠'].map((part,i)=>({part,page:i+1}));
 function preview(){
  const s=state.settings;if(!s)return;let mode=s.upStrategy||'first';let nums=selectParts(sample,mode,mode==='manual'?picked:null);
  $('sc-number').textContent=`预计 ${nums.length} 个任务`;
  $('sc-parts').innerHTML=['中文','日语','英语','韩语'].map((n,i)=>`<button class="btn-mini" data-p="${i+1}" aria-pressed="${nums.includes(i+1)}">P${i+1} ${n}</button>`).join('');
  $('sc-example-path').textContent=s.upOrganize&&nums.length?`示例：角色PV / P0${nums[0]}-一夜安眠.mp4`:'';
 }
 $('sc-parts').onclick=e=>{const n=Number(e.target.dataset.p);if(!n)return;const mode=state.settings.upStrategy;if(mode!=='manual')picked=new Set(selectParts(sample,mode));if(picked.has(n))picked.delete(n);else picked.add(n);saveSettings({upStrategy:'manual'});$('sc-parts').querySelector(`[data-p="${n}"]`)?.focus()};
 function renderStatus(){const error=invalid.size?[...invalid.values()][0]:failure;const bad=status==='failed';$('sc-error').textContent=error;$('sc-error').hidden=!error;$('sc-retry').hidden=!bad;$('sc-retry').disabled=!!invalid.size;
 $('sc-status').textContent=invalid.size?'请检查输入':bad?'保存失败':drafts.size?'待保存':({saving:'保存中…',saved:'✓ 已保存',loaded:'已加载'})[status];$('sc-status').classList.toggle('bad',!!error);
 $('settings-btn').title=error||'设置';$('settings-btn').classList.toggle('sc-warning',!!error);
 }
 window.showSaveStatus=(s,msg)=>{status=s;failure=msg||'';renderStatus();if(s==='failed'&&page.hidden)toast('设置保存失败，请打开设置重试')};
 function sync(patch){const s=state.settings;if(!s)return;for(const [id,[key,def]] of Object.entries(fields)){
  if(!(key in patch)||drafts.has(id))continue;const el=$(id);if(typeof def==='boolean')el.checked=!!s[key];else el.value=s[key]??def;
 }
 $('set-auto-probe').disabled=!s.clipboardMonitor;
 $('pref-out').disabled=!!s.extractSameFolder;$('pref-path').textContent=s.extractSameFolder?'与源文件相同':s.extractOutputDir||s.downloadDir;
 if('extractFormat' in patch){state.extractFormat=s.extractFormat;document.querySelectorAll('.extract-fmt [data-xfmt]').forEach(b=>b.classList.toggle('active',b.dataset.xfmt===s.extractFormat));}
 if('extractSameFolder' in patch||'extractOutputDir' in patch||'downloadDir' in patch){document.querySelectorAll('[name=ex-out]').forEach(el=>el.checked=el.value===(s.extractSameFolder?'same':'custom'));$('ex-dir-btn').hidden=$('ex-dir-label').hidden=!!s.extractSameFolder;$('ex-dir-label').textContent=s.extractOutputDir||s.downloadDir;}
 if('audioFormat' in patch){state.audioFormat=s.audioFormat;syncAudioFormatControls();}
 $('ul-rename-meta').checked=s.unlockRenameByMeta!==false;$('ul-export-cover').checked=!!s.unlockExportCover;
 $('background-overlay-value').textContent=s.backgroundOverlay+'%';$('card-blur-value').textContent=s.cardBlur;
 document.querySelectorAll('.rate-preset').forEach(b=>b.classList.toggle('active',Number(b.dataset.rate)===Number(s.downloadRateLimitKB)));
 preview();renderStatus();}
 window.syncPreferenceExtras=sync;
 function discard(id){clearTimeout(timers.get(id));timers.delete(id);drafts.delete(id);invalid.delete(id);$(id).removeAttribute('aria-invalid');}
 function flush(id){if(!drafts.has(id)||invalid.has(id))return;const value=drafts.get(id);discard(id);saveSettings({[fields[id][0]]:value});}
 window.flushPreferenceFields=()=>{for(const id of [...drafts.keys()])flush(id);return prefQueue.flush()};
 $('sc-retry').onclick=()=>{window.flushPreferenceFields();prefQueue.retry()};
 for(const [id,[key,def]] of Object.entries(fields)){
  const el=$(id),row=el.closest('.setting-row');const label=row.querySelector('label');if(label)label.htmlFor=id;
  if(el.type==='checkbox')el.setAttribute('role','switch');
  if(el.readOnly||el.type==='range')continue;
  if(el.type==='number'||el.type==='text'){
    el.oninput=()=>{discard(id);const v=el.type==='number'?el.valueAsNumber:el.value.trim();drafts.set(id,v);
      if(el.type==='number'&&(!Number.isSafeInteger(v)||!el.validity.valid))invalid.set(id,id==='set-concurrent'?'同时下载任务数需为 1–10 的整数':'限速需为 0–1048576 的整数');
      if(el.type==='text'&&(!v||/[\\/:*?"<>|]/.test(v)))invalid.set(id,'文件名模板不能为空或包含 Windows 禁用字符');
      if(invalid.has(id))el.setAttribute('aria-invalid','true');else timers.set(id,setTimeout(()=>flush(id),480));renderStatus();};
    el.onblur=()=>flush(id);el.onchange=()=>flush(id);
  }else el.addEventListener('change',()=>{const v=el.type==='checkbox'?el.checked:typeof def==='number'?Number(el.value):el.value;saveSettings({[key]:v});});
 }
 document.querySelectorAll('.rate-preset').forEach(b=>b.onclick=()=>{discard('set-rate-limit');saveSettings({downloadRateLimitKB:Number(b.dataset.rate)})});
 function choose(id,key){$(id).onclick=async()=>{try{const dir=await api.selectDir();if(dir)await saveSettings({[key]:dir})}catch(e){toast(String(e))}}}
 choose('set-dir-btn','downloadDir');choose('pref-out','extractOutputDir');$('pref-login').onclick=openLogin;$('pref-engine').onclick=async()=>{try{updateEnvBadge(await api.envInfo());toast('已刷新引擎状态')}catch(e){toast(String(e))}};
 function filter(){const norm=x=>x.toLowerCase().replace(/\s/g,'');const query=norm(find.value);let count=0;
  groups.forEach((g,i)=>{const k=indexes[i];let visible=0;const heading=cats[k][0]+g.querySelector('h4').textContent;for(const row of g.querySelectorAll('.setting-row')){row.hidden=query?!norm(heading+row.textContent+(row.querySelector('#pref-strategy')?'多P语种':'')).includes(query):k!==active;if(!row.hidden)visible++}g.hidden=!visible;count+=visible;});
  $('sc-empty').hidden=!!count;$('sc-title').textContent=query?'搜索结果':cats[active][0];$('sc-intro').textContent=query?`找到 ${count} 项 · 清除搜索返回原分类`:cats[active][1];
  $('sc-example').hidden=!!query||active!==2;$('sc-reset').hidden=!!query||active===5;
  [...nav.children].forEach((el,i)=>el.setAttribute('aria-current',!query&&active===i?'page':'false'));$('sc-scroll').scrollTop=0;
 }
 const icons=[0,8,2,3,7,4];cats.forEach(([label],k)=>{const b=document.createElement('button');b.className='sc-category';b.append(document.querySelectorAll('.nav-ico svg')[icons[k]].cloneNode(true),label);b.onclick=()=>{window.flushPreferenceFields();active=k;find.value='';filter()};nav.append(b)});
 find.oninput=filter;
 window.openSettings=(k=active)=>{if(!state.settings){toast('正在载入设置，请稍后再试');return}if(page.hidden)previous=document.querySelector('.page:not([hidden])')?.id.slice(5)||'home';active=k;find.value='';goto('settings');filter();preview();renderStatus();refreshDirStats().catch(e=>toast(String(e)))};
 $('settings-btn').onclick=()=>window.openSettings();$('settings-close-btn').onclick=()=>goto(previous);
 document.addEventListener('keydown',e=>{if(!$('login-modal').hidden||$('sc-dialog').open)return;if(e.ctrlKey&&e.key.toLowerCase()==='k'){e.preventDefault();if(page.hidden)window.openSettings();find.focus();find.select()}else if(e.key==='Escape'&&!page.hidden){if(find.value){find.value='';filter()}else goto(previous)}});
 $('sc-reset').onclick=()=>{$('sc-confirm').textContent=`恢复「${cats[active][0]}」默认值？`;$('sc-dialog').showModal()};$('sc-cancel').onclick=()=>$('sc-dialog').close();
 $('sc-yes').onclick=()=>{const patch={};for(const [id,[key,def]] of Object.entries(fields)){const i=groups.indexOf($(id).closest('.settings-group'));if(indexes[i]!==active||key.startsWith('context'))continue;discard(id);patch[key]=def;}
 if(active===3)patch.extractOutputDir='';if(active===2)picked.clear();$('sc-dialog').close();saveSettings(patch)};
 window.settingsLoaded=()=>{sync(state.settings);if(!$('up-list').children.length)applyUploaderDefaults(state.settings)};
 if(state.settings)window.settingsLoaded();
})();