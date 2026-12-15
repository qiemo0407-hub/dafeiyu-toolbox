(()=>{
const get=id=>document.getElementById(id),up=get('page-uploader'),list=get('up-list'),panel=get('up-list-panel');
const paths=['M3 10L12 3L21 10V21H15V14H9V21H3Z','M10 13a5 5 0 0 0 7 0l3-3a5 5 0 0 0-7-7l-2 2M14 11a5 5 0 0 0-7 0l-3 3a5 5 0 0 0 7 7l2-2','M3 6h18v14H3z M7 3h10 M10 10l5 3-5 3z','M5 15a4 4 0 1 0 4 4V5l12-2v13a4 4 0 1 1-4-4 M5 15h4','M6 10h13v11H5V10h1 M8 10V7a5 5 0 0 1 10 0 M12 14v3','M3 7h17l-5-5 M21 17H4l5 5','M2 12h5l3-9 4 18 3-9h5','M5 3v6m0 4v8M12 3v11m0 4v3M19 3v3m0 4v11M2 9h6v4H2z M9 14h6v4H9z M16 6h6v4h-6z','M12 3v12m-5-5 5 5 5-5M3 16v5h18v-5'];
document.querySelectorAll('.nav-ico').forEach((el,i)=>{if(paths[i])el.innerHTML=`<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="${paths[i]}"/></svg>`});
const iconMarkup = (d) => `<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="${d}"/></svg>`;
const buttons = Array.from(document.querySelectorAll('.nav-item'));
document.querySelectorAll('.home-card').forEach(card=>{
  const i=buttons.findIndex(b=>b.dataset.page===card.dataset.goto);
  if(paths[i])card.querySelector('.home-ico').innerHTML=iconMarkup(paths[i]);
});
get('settings-btn').innerHTML=iconMarkup('M4 7h5m4 0h7M4 17h9m4 0h3M9 4h4v6H9zM13 14h4v6h-4z')+'设置';
get('open-dir-btn').innerHTML=iconMarkup('M3 5h7l2 3h9v12H3z M3 10h18')+'下载目录';
get('quick-theme').innerHTML=iconMarkup('M21 14A9 9 0 0 1 10 3a9 9 0 1 0 11 11Z');
get('quick-theme').title='切换浅色 / 深色主题';
get('quick-theme').setAttribute('aria-label','切换浅色 / 深色主题');
document.querySelector('header [data-goto="center"]').prepend(...new DOMParser().parseFromString(iconMarkup(paths[8]),'text/html').body.children);
get('center-main').append(up.querySelector('.dl-side'),document.querySelector('#page-parse .recent'));
const dock=document.createElement('div');dock.className='dock';dock.append(get('up-mode-video').parentElement,get('up-fmt-row'),get('up-total'),get('up-download-btn'));up.append(dock);
get('quick-theme').onclick=()=>{const sel=get('set-theme');sel.value=document.documentElement.dataset.theme==='dark'?'light':'dark';sel.dispatchEvent(new Event('change',{bubbles:true}))};
function view(grid,remember=true){list.classList.toggle('tileMode',grid);get('rows').classList.toggle('selected',!grid);get('tiles').classList.toggle('selected',grid);if(remember)try{localStorage.setItem('dfy.grid',String(grid))}catch{}}
get('rows').innerHTML=iconMarkup('M4 5h16M4 12h16M4 19h16')+'列表';
get('tiles').innerHTML=iconMarkup('M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z')+'网格';
window.setDefaultView=grid=>view(grid,false); get('tiles').onclick=()=>view(true);get('rows').onclick=()=>view(false);try{view(localStorage.getItem('dfy.grid')==='true')}catch{view(false)}
})();
