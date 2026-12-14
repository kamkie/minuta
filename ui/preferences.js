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
function openSettings(tab='models'){
  for(const btn of document.querySelectorAll('[data-tab]')){
    const current=btn.dataset.tab===tab;
    btn.classList.toggle('active',current);
    $(btn.dataset.tab).hidden=!current;
  }
  if(!$('settingsPanel').open) $('settingsPanel').showModal();
  $('settingsPanel').scrollTop=0;
}
function selectTheme(dark){
  document.documentElement.classList.toggle('dark',dark);
  $('theme').textContent=dark?'☀':'☾';
  $('theme').title=dark?'Jasny motyw':'Ciemny motyw';
  localStorage.setItem('theme',dark?'dark':'light');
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
        delete modelCatalogs[profile];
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
  if(models.includes(''))return 'Wybierz modele analizy.';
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
    $(id).textContent=names[provider(model)]+' · '+model;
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
  const analysisNames=[...new Set(['brain','writer'].map(id=>names[provider($(id).value.trim())]))].join(' i ');
  $('notice').textContent=(offline?'Whisper przetwarza audio lokalnie. ':'Dźwięk trafia do '+names[provider(model)]+'. ')+
    (ai?'Transkrypcja i prompty trafiają do '+analysisNames+'. ':'')+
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
  if(!$('audioPanel').open)$('audioPanel').showModal();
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
  bindModelPicker();
  for(const value of (localStorage.getItem('languages')??'pl,en').split(','))addEntry('language',value.toLowerCase());
  for(const value of (localStorage.getItem('keywords')||'').split(','))addEntry('term',value);
  selectTheme(localStorage.getItem('theme')!=='light');
  $('theme').onclick=()=>selectTheme(!document.documentElement.classList.contains('dark'));
  document.querySelectorAll('[data-tab]').forEach(btn=>btn.onclick=()=>openSettings(btn.dataset.tab));
  document.querySelectorAll('[data-close]').forEach(btn=>btn.onclick=()=>btn.closest('dialog').close());
  document.querySelectorAll('dialog').forEach(d=>d.onclick=e=>{if(e.target===d&&e.clientX<d.getBoundingClientRect().left)d.close();});
  $('settingsPanel').onclose=()=>{$('keyForms').querySelectorAll('input').forEach(input=>input.value='');};
  $('settings').onclick=$('modelQuick').onclick=$('configure').onclick=()=>openSettings();
  $('languageQuick').onclick=$('manageTerms').onclick=()=>openSettings('terms');
  $('editPrompts').onclick=()=>openSettings('prompts');
  $('toKeys').onclick=()=>openSettings('keys');
  $('keyAccount').onchange=keyForms;
  $('account').onchange=()=>{$('keyAccount').value=$('account').value||'personal';$('keyMessage').textContent='';keyForms();};
  $('keyAccount').value=$('account').value||'personal';keyForms();
  for(const id of ['sound','sourceQuick','reloadAudio'])action(id,openAudio);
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

const presets={
  openai:['gpt-6.3-astra','gpt-6.2-sol','gpt-6.1-terra','gpt-6-luna','gpt-5.4-mini','gpt-5.4'],
  gemini:['gemini-4-carbon','gemini-4-neon','gemini-4-hydrogen','gemini-3.8-flash'],
  claude:['claude-opus-5-5','claude-sonnet-5-5','claude-haiku-5-5','claude-fable-5-2']
};
const modelCatalogs={};
function bindModelPicker(){
  const dialog=$('picker'), search=$('modelSearch'), list=$('catalog'), refresh=$('refreshModels');
  let field, profile;
  const configured=()=>providers.filter((_,index)=>keys[profile]?.[index]);
  function choose(id){
    field.value=id;
    field.dispatchEvent(new Event('input'));
    dialog.close();
  }
  function draw(){
    const query=search.value.trim();
    const needle=query.toLowerCase();
    const remote=modelCatalogs[profile]||{};
    const saved=[$('brain').value,$('writer').value];
    list.replaceChildren();
    let exact=false;
    const extras=[];
    function group(service,ids,extra=false){
      const matches=ids.filter(id=>(names[service]+' '+id).toLowerCase().includes(needle));
      if(!matches.length)return;
      const heading=document.createElement('h3');
      heading.textContent=(extra?'Więcej · ':'')+names[service];
      const state=document.createElement('span');
      state.textContent=!configured().includes(service)?'Brak klucza':remote[service]?'Z API: '+remote[service].length:'Klucz ustawiony';
      heading.append(state);
      list.append(heading);
      for(const id of matches){
        if(id===query)exact=true;
        const row=button(id,()=>choose(id),'modelOption');
        row.dataset.model=id;
        row.setAttribute('aria-pressed',String(field.value===id));
        const mark=document.createElement('span');
        mark.textContent=[remote[service]?.includes(id)?'API':'',field.value===id?'✓':''].filter(Boolean).join('  ');
        row.append(mark);
        list.append(row);
      }
    }
    for(const service of providers){
      const ids=[...new Set([...presets[service],...saved.filter(id=>provider(id)===service)])];
      group(service,ids);
      extras.push([service,(remote[service]||[]).filter(id=>!ids.includes(id))]);
    }
    for(const [service,ids] of extras)group(service,ids,true);
    if(!exact && /^[a-zA-Z0-9][a-zA-Z0-9._:-]*$/.test(query)){
      const custom=button('Użyj własnego ID · '+query,()=>choose(query),'modelOption manual');
      list.append(custom);
    }
    if(!list.childElementCount)list.textContent='Nie znaleziono modelu.';
    list.scrollTop=0;
  }
  function status(){
    const data=modelCatalogs[profile];
    $('catalogStatus').textContent=data?.status || (configured().length?'Katalog wbudowany':'Wybierz konto i ustaw klucz, aby odświeżyć.');
    refresh.disabled=!configured().length||!!data?.busy;
  }
  for(const id of ['brain','writer']){
    $(id).onclick=()=>{
      field=$(id);profile=$('account').value;
      $('pickTitle').textContent=field.labels[0].textContent;
      search.value='';
      draw();status();
      dialog.showModal();
      search.focus();
    };
  }
  search.oninput=draw;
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
  refresh.onclick=async()=>{
    const account=profile;
    const data=modelCatalogs[account]={busy:true,status:'Pobieranie modeli…'};
    status();
    const messages=await Promise.all(configured().map(async service=>{
      try{
        const models=await invoke('list_models',{service,account});
        data[service]=models;
        return names[service]+' · '+models.length;
      }catch(e){return names[service]+' · '+String(e);}
    }));
    data.status=messages.join(' / ');
    data.busy=false;
    if(dialog.open && profile===account){draw();status();}
  };
}
