  function chinesePage(pages) {
    const cn = /^(?:中(?:文|配|国|國|字)?|国语|普通话|简中|简体中文|汉语|漢語|CN|ZH|CHS)(?:版|配音|语音)?(?:$|[\s:：·_—-]|《)/i;
    const foreign = /^(?:日|英|韩|韓|日语|英语|韩语|日文|英文|韩文|日配|英配|韩配|JP|JA|EN|KR|KO)(?:版|配音|语音)?[\s:：·_—-]+/i;
    const names = pages.map(p => String(p.part || '').trim().replace(/^[【\[]([^】\]]+)[】\]]/, '$1-'));
    const matches = pages.filter((p,i) => cn.test(names[i]) || /[（(【](?:中文|国语|中配|普通话|CN)(?:版)?[）)】]/i.test(names[i]));
    if(matches.length===1) return matches[0].page;
    if(!matches.length && names[0] && !foreign.test(names[0]) && names.slice(1).every(n => foreign.test(n) && n.replace(foreign,'').trim()===names[0])) return pages[0].page;
    return null;
  }
function selectParts(pages,strategy,manual){
 if(manual&&pages?.length>1)return pages.filter(p=>manual.has(p.page)).map(p=>p.page);
 if(strategy==='first')return [1];
 if(!pages?.length)return [];
 if(pages.length===1)return [1];
 if(strategy==='zh')return [chinesePage(pages)].filter(Boolean);
 if(strategy==='all')return pages.map(p=>p.page);
 return [];
}
if(typeof module!=='undefined')module.exports={selectParts};
