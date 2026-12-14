'use strict';
const providers=['openai','gemini','claude'];
const names={openai:'OpenAI',gemini:'Gemini',claude:'Claude',whisper:'Whisper'};
const keyNames=['OPENAI_API_KEY','GEMINI_API_KEY','ANTHROPIC_API_KEY'];
const provider=model=>model==='whisper'?'whisper':model.startsWith('gemini-')?'gemini':model.startsWith('claude-')?'claude':'openai';
let keys={},devices=[], selected=[], activeSuggestions=[], lastAdded=[];
const ignored=new Set();
const dict={language:[],term:[]};
const languageCodes='pl en de fr es it uk cs sk nl pt da sv no fi ru zh ja ko ar he hi tr bg hr sr sl hu ro el et lv lt id vi th af am az be bn bs ca cy eu fa ga gl gu hy is ka kk km kn lo mk ml mn mr ms mt my ne pa ps si sq sw ta te ur uz yue zh-cn zh-tw zh-hk'.split(' ');
const polish=new Intl.DisplayNames(['pl'],{type:'language',fallback:'none'});
const english=new Intl.DisplayNames(['en'],{type:'language',fallback:'none'});
function label(code,locale=polish){
  try {return locale.of(code)||code;} catch {return code;}
}
const normalize=s=>s.toLowerCase().replaceAll('ł','l').normalize('NFD').replace(/\p{M}/gu,'');
const tag=(kind,value)=>kind==='language'?label(value):value;
const identity=(kind,v)=>kind+':'+normalize(v);
function button(title,fn,cls=''){
  const b=document.createElement('button');
  b.type='button'; b.className=cls; b.textContent=title; b.onclick=fn;
  return b;
}
function openPanel(id){
  for(const name of ['picker','settingsPanel','audioPanel','costPanel']){
    if(name!==id && $(name).open)$(name).close();
  }
  if(id && !$(id).open)$(id).show();
}
function bindPanels(){
  const bar=$('splitter');
  let preferred=Number(localStorage.getItem('panelWidth'));
  function resize(value){
    const max=Math.min(700,Math.floor(innerWidth*.46));
    const width=Math.round(Math.min(max,Math.max(326,value||innerWidth*.35)));
    document.body.style.setProperty('--panel',width+'px');
    bar.setAttribute('aria-valuemin',326);
    bar.setAttribute('aria-valuemax',max);
    bar.setAttribute('aria-valuenow',width);
    bar.setAttribute('aria-valuetext',width+' px');
    return width;
  }
  function save(value){
    preferred=value;
    localStorage.setItem('panelWidth',value);
    resize(preferred);
  }
  resize(preferred);
  window.addEventListener('resize',()=>resize(preferred));
  bar.onpointerdown=e=>{
    if(e.button===0)bar.setPointerCapture(e.pointerId);
  };
  bar.onpointermove=e=>{
    if(bar.hasPointerCapture(e.pointerId))resize(innerWidth-e.clientX);
  };
  bar.onpointerup=e=>{
    if(bar.hasPointerCapture(e.pointerId))save(Number(bar.getAttribute('aria-valuenow')));
  };
  bar.ondblclick=()=>save(0);
  bar.onkeydown=e=>{
    if(!['ArrowLeft','ArrowRight'].includes(e.key))return;
    e.preventDefault();
    save(resize(Number(bar.getAttribute('aria-valuenow'))+(e.key==='ArrowLeft'?20:-20)));
  };
  document.addEventListener('keydown',e=>{
    if(e.key!=='Escape'||e.defaultPrevented||$('diagnostics').open)return;
    const panel=$('picker').open?$('picker'):document.querySelector('dialog[open]');
    if(panel){e.preventDefault();panel.close();}
  });
}
function openSettings(tab='models'){
  for(const btn of document.querySelectorAll('[data-tab]')){
    const current=btn.dataset.tab===tab;
    btn.classList.toggle('active',current);
    $(btn.dataset.tab).hidden=!current;
  }
  openPanel('settingsPanel');
  $('settingsPanel').scrollTop=0;
}
function selectTheme(dark){
  document.documentElement.classList.toggle('dark',dark);
  $('theme').textContent=dark?'☀':'☾';
  $('theme').title=dark?'Jasny motyw':'Ciemny motyw';
}

function keyForms(){
  const profile=$('keyAccount').value;
  $('keyForms').replaceChildren();
  providers.forEach((p,i)=>{
    const state=keys[profile]?.[i]||'';
    const box=document.createElement('form');
    const heading=document.createElement('strong');
    heading.textContent=names[p]+' · '+(state||'brak klucza');
    const field=document.createElement('input');
    field.type='password'; field.autocomplete='new-password';
    field.placeholder=keyNames[i]+'_'+profile.toUpperCase();
    field.setAttribute('aria-label','Klucz '+names[p]);
    const submit=button('Zapisz',null);submit.type='submit';
    const change=async cmd=>{
      const value=field.value.trim();
      field.value='';
      try{
        await invoke(cmd,{account:profile,provider:p,...(cmd==='save_key'?{value}:{})});
        keys=await invoke('accounts');
        invalidateCatalog(profile,p);
        $('keyMessage').textContent=cmd==='save_key'?'Zapisano w Windows.':'Usunięto zapisany klucz.';
        keyForms();labels();
      }catch(e){$('keyMessage').textContent=String(e);}
    };
    box.onsubmit=e=>{e.preventDefault();if(field.value.trim())change('save_key');};
    box.append(heading,field,submit);
    if(state==='Windows') box.append(button('Usuń',()=>change('forget_key'),'quiet'));
    $('keyForms').append(box);
  });
}
function needs(){
  const stt=$('stt').value;
  const models=[stt];
  if($('analysis').checked) models.push($('brain').value.trim(),$('writer').value.trim());
  if(models.includes(''))return !$('account').value?'Wybierz konto API.':catalogBusy()?'Pobieranie modeli…':'Wybierz modele analizy.';
  const cloud=[...new Set(models.map(provider).filter(p=>p!=='whisper'))];
  if(stt==='whisper' && !keys.whisper)return 'Brak plików Whisper. Uruchom whisper.ps1.';
  const profile=$('account').value;
  if(cloud.length && !profile)return 'Wybierz konto API.';
  const missing=cloud.filter(p=>!keys[profile]?.[providers.indexOf(p)]);
  return missing.length?'Brak klucza API · '+missing.map(p=>names[p]).join(', '):'';
}
function renderSettings(){
  for(const id of ['brain','writer']){
    const model=$(id).value;
    $(id).textContent=model?names[provider(model)]+' · '+model:'Wybierz model';
  }
  const model=$('stt').value, offline=model==='whisper', ai=$('analysis').checked;
  const account=$('account').selectedOptions[0]?.textContent;
  $('modelTag').textContent=(offline?'Whisper':model)+(ai||!offline?' · '+account:' · lokalnie');
  $('termsTag').textContent=(dict.language.map(c=>c.toUpperCase()).join(' + ')||'Wykryj')+' · Pojęcia: '+dict.term.length;
  $('delay').disabled=model!=='gpt-live-transcribe'||recording||locked;
  $('contextLabel').hidden=model.startsWith('gemini-');
  $('analysisSettings').hidden=!ai;
  $('apiHelp').textContent=needs();
  $('configure').hidden=!needs();
  $('configure').textContent=needs()+' Otwórz ustawienia';
  const analysisNames=[...new Set(['brain','writer'].map(id=>$(id).value.trim()).filter(Boolean).map(id=>names[provider(id)]))].join(' i ');
  $('notice').textContent=(offline?'Whisper przetwarza audio lokalnie. ':'Dźwięk trafia do '+names[provider(model)]+'. ')+
    (ai && analysisNames?'Transkrypcja i prompty trafiają do '+analysisNames+'. ':'')+
    (!offline||ai?'API jest płatne. ':'')+'Poinformuj uczestników o nagrywaniu.';
  $('sourceCount').textContent=selected.length;
  const chosen=selected.map(id=>devices.find(d=>d[0]===id)?.[1]||'Odłączone urządzenie');
  $('sourceTag').textContent=chosen.join(' · ')||'Wybierz urządzenia';
  document.body.classList.toggle('no-ai',!ai);
}
async function enumerate(){
  devices=await invoke('devices');
  const stored=localStorage.getItem('devices');
  if(!selected.length) selected=stored?JSON.parse(stored):['default-mic','default-output'];
  for(const [id,mic] of [['microphones',true],['outputs',false]]){
    const box=$(id);box.replaceChildren();
    for(const [key,name,input] of devices){
      if(input!==mic)continue;
      const line=document.createElement('label');
      line.className='device';
      const check=document.createElement('input');check.type='checkbox';check.value=key;
      check.checked=selected.includes(key);
      line.append(check,document.createTextNode(name));box.append(line);
    }
  }
  $('audioError').textContent=selected.some(id=>!devices.some(d=>d[0]===id))?'Urządzenie odłączone. Wybierz dostępne źródła.':'';
  labels();
}
async function openAudio(){
  await enumerate();
  openPanel('audioPanel');
}
async function applyAudio(){
  const ids=Array.from(document.querySelectorAll('#audioPanel input:checked'),el=>el.value);
  if(!ids.length){$('audioError').textContent='Wybierz przynajmniej jedno urządzenie.';return;}
  $('applyAudio').disabled=true;
  try {
    if(recording) await invoke('switch_audio',{id:active,ids});
    selected=ids;
    localStorage.setItem('devices',JSON.stringify(ids));
    labels();
    $('audioPanel').close();
  } catch(e){$('audioError').textContent=String(e);}
  finally{$('applyAudio').disabled=false;}
}

let saveTimer;
function vocabularyChanged(){
  localStorage.setItem('languages',dict.language.join(', '));
  localStorage.setItem('keywords',dict.term.join(', '));
  renderVocabulary();
  labels();
  clearTimeout(saveTimer);
  if(recording){
    const id=active;
    saveTimer=setTimeout(()=>{
      if(recording && id===active)invoke('vocabulary',{id,languages:dict.language,keywords:dict.term}).catch(warn);
    },350);
  }
}
function addEntry(kind,raw){
  const value=raw.trim().replace(/\s+/g,' ');
  if(!value||value.length>100||/[<>]/.test(value)||dict[kind].some(x=>normalize(x)===normalize(value)))return false;
  dict[kind].push(value);
  ignored.delete(identity(kind,value));
  return true;
}
function removeEntry(kind,value){
  dict[kind]=dict[kind].filter(t=>t!==value);
  ignored.add(identity(kind,value));
  lastAdded=lastAdded.filter(x=>x.value!==value);
  vocabularyChanged();
}
function renderVocabulary(){
  for(const [kind,id] of [['language','languages'],['term','keywords']]){
    const buttons=dict[kind].map(value=>{
      const b=button(tag(kind,value)+' ×',()=>removeEntry(kind,value),'chip');
      b.title='Usuń · '+value;return b;
    });
    $(id).replaceChildren(...buttons);
  }
  renderSuggestions();
}
function discover(candidates){
  activeSuggestions=candidates;
  let changed=false;
  for(const {kind,value,confident} of candidates){
    if(ignored.has(identity(kind,value)))continue;
    const mode=$(kind==='language'?'langMode':'termMode').value;
    if(confident && mode==='auto' && addEntry(kind,value)){
      lastAdded.unshift({kind,value});
      lastAdded=lastAdded.slice(0,4);
      changed=true;
    }
  }
  if(changed)vocabularyChanged(); else renderSuggestions();
}
function renderSuggestions(){
  const candidates=activeSuggestions.filter(({kind,value})=>$(kind==='language'?'langMode':'termMode').value!=='off' &&
    !ignored.has(identity(kind,value)) && !dict[kind].some(x=>normalize(x)===normalize(value)));
  for(const [id,limit] of [['suggestions',3],['moreSuggestions',128]]){
    const box=$(id);box.replaceChildren();
    for(const {kind,value} of lastAdded.slice(0,id==='suggestions'?1:4)){
      box.append(button('Dodano '+tag(kind,value)+' · Cofnij',()=>removeEntry(kind,value),'chip undo'));
    }
    for(const {kind,value} of candidates.slice(0,limit)){
      const item=document.createElement('span');item.className='suggest';
      item.append(button('＋ '+tag(kind,value),()=>{addEntry(kind,value);vocabularyChanged();}),
        button('×',()=>{ignored.add(identity(kind,value));renderSuggestions();}));
      item.lastChild.title='Pomiń '+value;
      box.append(item);
    }
  }
  $('learning').hidden=!$('suggestions').childElementCount;
}
function resetDiscovery(){
  ignored.clear();activeSuggestions=[];lastAdded=[];renderSuggestions();
}
let focusIndex=0;
function listLanguages(){
  const search=$('languageSearch'),box=$('choices'), q=normalize(search.value.trim());
  const choices=languageCodes.filter(c=>!dict.language.includes(c)&&[c,label(c),label(c,english)].some(s=>normalize(s).includes(q)));
  choices.sort((a,b)=>Number(b===q)-Number(a===q));
  focusIndex=0;
  box.replaceChildren(...choices.map((code,i)=>{
    const opt=button(label(code)+' · '+code.toUpperCase(),()=>{
      addEntry('language',code);search.value='';hideLanguages();vocabularyChanged();
    });
    opt.setAttribute('role','option');opt.id='opt-'+code;
    opt.onmousedown=e=>e.preventDefault();
    opt.setAttribute('aria-selected',String(i===0));
    return opt;
  }));
  box.hidden=false;search.setAttribute('aria-expanded','true');
  if(!choices.length)box.textContent='Brak pasujących języków';
  box.scrollTop=0;
}
function hideLanguages(){
  $('choices').hidden=true;$('languageSearch').setAttribute('aria-expanded','false');
}
function bindPreferences(){
  bindPanels();
  bindModelPicker();
  for(const value of (localStorage.getItem('languages')??'pl,en').split(','))addEntry('language',value.toLowerCase());
  for(const value of (localStorage.getItem('keywords')||'').split(','))addEntry('term',value);
  selectTheme(document.documentElement.classList.contains('dark'));
  systemLight.onchange=()=>{if(!localStorage.getItem('theme'))selectTheme(!systemLight.matches);};
  $('theme').onclick=()=>{
    const dark=!document.documentElement.classList.contains('dark');
    selectTheme(dark);
    localStorage.setItem('theme',dark?'dark':'light');
  };
  document.querySelectorAll('[data-tab]').forEach(btn=>btn.onclick=()=>openSettings(btn.dataset.tab));
  document.querySelectorAll('[data-close]').forEach(btn=>btn.onclick=()=>btn.closest('dialog').close());
  $('diagnostics').onclick=e=>{if(e.target===$('diagnostics')&&e.clientX<$('diagnostics').getBoundingClientRect().left)$('diagnostics').close();};
  $('settingsPanel').onclose=()=>{$('keyForms').querySelectorAll('input').forEach(input=>input.value='');};
  $('modelQuick').onclick=$('configure').onclick=()=>openSettings();
  $('settings').onclick=()=>$('settingsPanel').open?openPanel(null):openSettings();
  $('languageQuick').onclick=$('manageTerms').onclick=()=>openSettings('terms');
  $('editPrompts').onclick=()=>openSettings('prompts');
  $('toKeys').onclick=()=>openSettings('keys');
  $('keyAccount').onchange=keyForms;
  $('account').onchange=()=>{$('keyAccount').value=$('account').value||'personal';$('keyMessage').textContent='';keyForms();loadProfile();};
  $('keyAccount').value=$('account').value||'personal';keyForms();
  for(const id of ['sourceQuick','reloadAudio'])action(id,openAudio);
  action('sound',()=>$('audioPanel').open?$('audioPanel').close():openAudio());
  $('applyAudio').onclick=applyAudio;
  const search=$('languageSearch');
  search.onfocus=search.oninput=listLanguages;search.onblur=hideLanguages;
  search.onkeydown=e=>{
    if(e.key==='Escape'){e.preventDefault();hideLanguages();return;}
    const opts=$('choices').children;
    if(!opts.length)return;
    if(e.key==='Enter'){e.preventDefault();opts[focusIndex].click();return;}
    if(!['ArrowDown','ArrowUp'].includes(e.key))return;
    e.preventDefault();
    opts[focusIndex].setAttribute('aria-selected','false');
    focusIndex=(focusIndex+(e.key==='ArrowDown'?1:-1)+opts.length)%opts.length;
    opts[focusIndex].setAttribute('aria-selected','true');opts[focusIndex].scrollIntoView({block:'nearest'});
  };
  $('termForm').onsubmit=e=>{
    e.preventDefault();$('termInput').value.split(',').forEach(x=>addEntry('term',x));
    $('termInput').value='';vocabularyChanged();
  };
  for(const mode of ['langMode','termMode'])$(mode).onchange=()=>discover(activeSuggestions);
  renderVocabulary();
}

// IDs and successful fetch times only. Credentials stay in the native client.
const catalogEntries=new Map();
const catalogKey=(account,service)=>'catalog.v1.'+account+'.'+service;
const configured=account=>providers.filter((_,index)=>keys[account]?.[index]);
const choiceKey=(account,id)=>'model.'+account+'.'+id;
const hour=60*60*1000;
let redrawCatalog=()=>{};
function catalog(account,service){
  const key=catalogKey(account,service);
  if(!catalogEntries.has(key)){
    let cached;
    try{cached=JSON.parse(localStorage.getItem(key));}catch{ /* fetch a fresh copy */ }
    const ids=Array.isArray(cached?.ids)?cached.ids.filter(id=>typeof id==='string' && provider(id)===service):[];
    catalogEntries.set(key,{ids,time:Number(cached?.time)||0,busy:false,error:'',attempt:0});
  }
  return catalogEntries.get(key);
}
function catalogBusy(){
  const profile=$('account').value;
  return configured(profile).some(service=>catalog(profile,service).busy);
}
function invalidateCatalog(account,service){
  const key=catalogKey(account,service);
  catalogEntries.delete(key);
  localStorage.removeItem(key);
  if(account===$('account').value)syncCatalog();
}
function loadProfile(){
  const account=$('account').value;
  for(const id of ['brain','writer']){
    const key=choiceKey(account,id);
    // Migrate explicit choices from earlier releases only into the active profile.
    if(account && localStorage.getItem(id)){
      if(!localStorage.getItem(key))localStorage.setItem(key,localStorage.getItem(id));
      localStorage.removeItem(id);
    }
    $(id).value=account?localStorage.getItem(key)||'':'';
  }
  syncCatalog();
}
function compareModels(a,b){
  const snapshot=id=>/-\d{4}-?\d{2}-?\d{2}$/.test(id);
  return Number(snapshot(a))-Number(snapshot(b))||b.localeCompare(a,'en',{numeric:true});
}
function suggestDefault(){
  const account=$('account').value;
  if(!account || recording || !$('analysis').checked)return;
  const services=configured(account);
  const preferred=provider($('stt').value);
  const source=services.includes(preferred)?preferred:services[0];
  if(!source)return;
  const ids=catalog(account,source).ids;
  // Only suggest a quick model actually present on this account. Never change
  // a saved choice, even when the provider stops listing it.
  const quick=ids.find(id=>/(?:^gpt-[\d.]+-luna|^gemini-[\d.]+-hydrogen|^claude-haiku-[\d-]+)$/.test(id)) ||
    ids.find(id=>/-(mini|flash-lite|flash)$/.test(id));
  if(quick)for(const id of ['brain','writer'])if(!$(id).value)$(id).value=quick;
}
async function fetchModels(account,service,force){
  const data=catalog(account,service);
  if(data.busy || (!force && (data.error || Date.now()-data.attempt<hour)))return;
  data.busy=true;
  data.attempt=Date.now();
  data.error='';
  const key=catalogKey(account,service);
  try{
    const ids=await invoke('list_models',{service,account});
    if(catalogEntries.get(key)!==data)return;
    data.ids=[...new Set(ids)].sort(compareModels);
    data.time=Date.now();
    try{localStorage.setItem(key,JSON.stringify({ids:data.ids,time:data.time}));}catch{ /* keep in-memory results */ }
  }catch(e){
    data.error=String(e);
  }finally{
    data.busy=false;
    if(account===$('account').value && catalogEntries.get(key)===data){
      suggestDefault();labels();redrawCatalog();
    }
  }
}
function syncCatalog(force=false){
  const account=$('account').value;
  if($('analysis').checked && account){
    for(const service of configured(account))void fetchModels(account,service,force);
    suggestDefault();
  }
  labels();redrawCatalog();
}
function bindModelPicker(){
  const dialog=$('picker'), search=$('modelSearch'), list=$('catalog'), refresh=$('refreshModels');
  let field, profile, filter='';
  function choose(id){
    if(!profile || profile!==$('account').value)return;
    field.value=id;
    localStorage.setItem(choiceKey(profile,field.id),id);
    labels();dialog.close();
  }
  function draw(preserve=false){
    const query=search.value.trim();
    const needle=query.toLowerCase();
    const scroll=preserve?list.scrollTop:0;
    const focused=document.activeElement?.dataset.model;
    const services=configured(profile);
    const errors=[], counts=[];
    let busy=false,exact=false,results=0;
    list.replaceChildren();
    for(const service of services){
      const data=catalog(profile,service);
      const {ids,busy:loading,error}=data;
      busy ||= loading;
      counts.push(ids.length);
      if(error)errors.push(names[service]+' · '+error);
      if(filter && filter!==service)continue;
      const matches=ids.filter(id=>(names[service]+' '+id).toLowerCase().includes(needle));
      if(!matches.length)continue;
      const heading=document.createElement('h3');
      heading.textContent=names[service];
      const state=document.createElement('span');
      const saved=new Date(data.time).toLocaleString('pl-PL',{dateStyle:'short',timeStyle:'short'});
      state.textContent=matches.length+' · '+((loading||error)?'z pamięci · ':'')+saved;
      heading.append(state);list.append(heading);
      for(const id of matches){
        if(id===query)exact=true;
        const row=button(id,()=>choose(id),'modelOption');
        row.dataset.model=id;
        row.setAttribute('aria-pressed',String(field.value===id));
        if(field.value===id){
          const mark=document.createElement('span');mark.textContent='✓';row.append(mark);
        }
        list.append(row);
        results++;
      }
    }
    const status=$('catalogStatus');
    status.classList.toggle('error',errors.length>0);
    status.textContent=!services.length?'Wybierz konto i ustaw klucz API.':
      [busy?'Pobieranie w tle…':'Modele z API · '+counts.reduce((sum,n)=>sum+n,0),...errors].join(' / ');
    refresh.disabled=busy||!services.length;
    if(!exact && profile && /^[a-zA-Z0-9][a-zA-Z0-9._:-]*$/.test(query)){
      const custom=button('Użyj własnego ID · '+query,()=>choose(query),'modelOption manual');
      list.append(custom);
    }
    if(!results && !list.childElementCount){
      const msg=document.createElement('p');msg.className='empty';
      msg.textContent=busy?'Czekam na listę modeli…':!profile?'Wybierz profil w ustawieniach modeli.':'Brak pasujących modeli. Możesz wpisać własny identyfikator.';
      list.append(msg);
    }
    list.scrollTop=scroll;
    if(focused)Array.from(list.querySelectorAll('button')).find(b=>b.dataset.model===focused)?.focus({preventScroll:true});
  }
  redrawCatalog=()=>{if(dialog.open && profile===$('account').value)draw(true);};
  for(const id of ['brain','writer']){
    $(id).onclick=()=>{
      field=$(id);profile=$('account').value;filter='';
      $('pickTitle').textContent=field.labels[0].textContent;
      search.value='';
      const filters=$('catalogFilters');
      filters.replaceChildren();
      if(configured(profile).length>1)for(const service of ['',...configured(profile)]){
        const tab=button(names[service]||'Wszystkie',()=>{
          filter=service;
          for(const node of filters.children)node.setAttribute('aria-pressed',String(node===tab));
          draw();
        });
        tab.setAttribute('aria-pressed',String(!service));
        filters.append(tab);
      }
      syncCatalog();
      draw();dialog.show();search.focus();
    };
  }
  search.oninput=()=>draw();
  search.onkeydown=e=>{
    const first=list.querySelector('button');
    if(e.key==='ArrowDown'){e.preventDefault();first?.focus();}
    if(e.key==='Enter'){e.preventDefault();first?.click();}
  };
  list.onkeydown=e=>{
    if(!['ArrowDown','ArrowUp'].includes(e.key))return;
    e.preventDefault();
    const rows=[...list.querySelectorAll('button')];
    const index=rows.indexOf(e.target)+(e.key==='ArrowDown'?1:-1);
    (rows[index]||search).focus();
  };
  refresh.onclick=()=>syncCatalog(true);
  $('analysis').addEventListener('change',()=>syncCatalog());
  $('stt').addEventListener('change',()=>syncCatalog());
  setInterval(()=>{if(!recording && !locked && !$('diagnostics').open)syncCatalog();},hour);
  loadProfile();
}
