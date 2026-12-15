function createSettingsSave({write,onStatus,onCommit}) {
  let pending={},running=null,failed=false;
  async function drain(){
    while(Object.keys(pending).length){
      const patch=pending;pending={};onStatus('saving');
      try{
        const r=await write(patch);
        if(!r||r.error||r.ok===false)throw Error(r?.error||'未确认写入');
        const data=r.settings||r, fresh={};
        for(const key of Object.keys(patch)) if(!(key in pending))fresh[key]=data[key]??patch[key];
        onCommit(fresh);
      }catch(e){pending={...patch,...pending};failed=true;onStatus('failed',e.message||String(e));return false;}
    }
    onStatus('saved');return true;
  }
  function flush(){if(failed)return Promise.resolve(false);if(!running)running=drain().finally(()=>{running=null;if(!failed&&Object.keys(pending).length)flush()});return running;}
  return {enqueue(patch){Object.assign(pending,patch);return flush()},retry(){failed=false;return flush()},flush};
}
if(typeof module!=='undefined')module.exports=createSettingsSave;
