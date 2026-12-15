'use strict';
const providers=['openai','gemini','claude'];
const names={openai:'OpenAI',gemini:'Gemini',claude:'Claude',whisper:'Whisper'};
const keyNames=['OPENAI_API_KEY','GEMINI_API_KEY','ANTHROPIC_API_KEY'];
const provider=model=>model==='whisper'?'whisper':model.startsWith('gemini-')?'gemini':model.startsWith('claude-')?'claude':'openai';
let keys={},devices=[], selected=[], activeSuggestions=[], lastAdded=[];
const ignored=new Set();
const dict={language:[],term:[]};
const vocabularyKeys=new Set();
const termOrder=new Intl.Collator('pl',{numeric:true,sensitivity:'base'});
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
const isOn=id=>$(id).ariaPressed==='true';
const panelHistory=[];
function rememberPanel(panel){
  if(panel.id==='picker')rememberPanel($('modelsPanel'));
  const i=panelHistory.indexOf(panel);
  if(i>=0)panelHistory.splice(i,1);
  panelHistory.push(panel);
}
function openPanel(id){
  if(id!=='qaPanel')zoomQA(false);
  const panel=$(id);
  // Only the settings toggle restores a hidden group of panels.
  if($('dock').hidden){
    for(const other of $('panels').querySelectorAll('dialog[open]')){
      if(other!==panel)closePanel(other);
    }
  }
  $('dock').hidden=false;
  if(id==='modelsPanel')$('picker').close();
  if(!panel.open){
    const open=panelHistory.filter(p=>p.open && p.id!=='picker');
    if(open.length>=2)closePanel(open[0]);
    panel.show();
  }
  rememberPanel(panel);
  panel.scrollIntoView({block:'nearest'});
}
function closePanel(panel){
  if(panel.id==='qaPanel')zoomQA(false);
  if(panel.id==='keysPanel')clearKeyFields();
  if(panel.id==='modelsPanel')$('picker').close();
  panel.close();
  if(!$('panels').querySelector('dialog[open]'))$('dock').hidden=true;
}
function hideIfVisible(id){
  if(!$(id).open || !$(id).offsetHeight)return false;
  closePanel($(id));
  return true;
}
function clearKeyFields(){
  $('keyForms').querySelectorAll('input').forEach(input=>input.value='');
}
function divider(above,below){
  const bar=document.createElement('div');
  bar.className='divider';
  bar.tabIndex=0;
  bar.setAttribute('role','separator');
  bar.setAttribute('aria-label','Podział wysokości paneli');
  bar.setAttribute('aria-controls',above.id+' '+below.id);
  bar.title='Przeciągnij, aby zmienić wysokość. Dwuklik wyrównuje panele.';
  // Split only the space remaining above each panel's minimum height.
  const weight=p=>Number(p.style.getPropertyValue('--weight'))||100;
  const ratio=()=>weight(above)/(weight(above)+weight(below));
  function split(value){
    const total=weight(above)+weight(below);
    const upper=Math.max(1,Math.min(total-1,value*total));
    above.style.setProperty('--weight',upper);
    below.style.setProperty('--weight',total-upper);
    for(const handle of $('panels').querySelectorAll('.divider'))handle.updateRatio();
  }
  bar.updateRatio=()=>bar.setAttribute('aria-valuenow',Math.round(ratio()*100));
  bar.updateRatio();
  let start,initial,available;
  bar.onpointerdown=e=>{
    if(e.button!==0)return;
    start=e.clientY;
    initial=ratio();
    available=[above,below].reduce((sum,p)=>sum+p.getBoundingClientRect().height-parseFloat(getComputedStyle(p).flexBasis),0);
    bar.setPointerCapture(e.pointerId);
  };
  bar.onpointermove=e=>{
    if(bar.hasPointerCapture(e.pointerId) && available>0)split(initial+(e.clientY-start)/available);
  };
  bar.ondblclick=()=>split(.5);
  bar.onkeydown=e=>{
    if(!['ArrowDown','ArrowUp'].includes(e.key))return;
    e.preventDefault();
    split(ratio()+(e.key==='ArrowDown' ? .05 : -.05));
  };
  return bar;
}
function syncDividers(){
  const dock=$('panels');
  for(const handle of dock.querySelectorAll('.divider'))handle.remove();
  const open=Array.from(dock.querySelectorAll('dialog[open]'))
    .filter(p=>p.id!=='modelsPanel'||!$('picker').open);
  for(let i=1;i<open.length;i++)open[i].before(divider(open[i-1],open[i]));
}
function bindLiveDivider(){
  const bar=$('liveDivider'), column=bar.parentElement;
  const initial=30;
  const saved=Number(localStorage.getItem('hintShare'));
  let share=saved>0 && saved<100?saved:initial;
  function bounds(){
    const height=column.clientHeight-bar.offsetHeight;
    const style=getComputedStyle(column);
    const min=height>0?100*parseFloat(style.getPropertyValue('--minHint'))/height:0;
    const max=height>0?100-100*parseFloat(style.getPropertyValue('--minNote'))/height:100;
    return {height,min,max:Math.max(min,max)};
  }
  function render(){
    // Apply the stored split even before the first frame of a resumed meeting.
    column.style.setProperty('--hintSize',share+'fr');
    column.style.setProperty('--noteSize',(100-share)+'fr');
    const {height,min,max}=bounds();
    if(height<=0 || !bar.offsetHeight)return;
    const value=Math.min(max,Math.max(min,share));
    bar.ariaValueMin=String(Math.round(min));
    bar.ariaValueMax=String(Math.round(max));
    bar.ariaValueNow=String(Math.round(value));
    bar.ariaValueText='Podpowiedź '+Math.round(value)+'%, notatka '+Math.round(100-value)+'%';
  }
  function set(value){
    share=value;
    render();
    localStorage.setItem('hintShare',String(share));
  }
  let offset=0;
  bar.onpointerdown=e=>{
    if(e.button!==0)return;
    offset=e.clientY-bar.getBoundingClientRect().top;
    bar.setPointerCapture(e.pointerId);
  };
  bar.onpointermove=e=>{
    if(!bar.hasPointerCapture(e.pointerId))return;
    const {height,min,max}=bounds();
    if(height>0){
      const value=100*(e.clientY-column.getBoundingClientRect().top-offset)/height;
      share=Math.min(max,Math.max(min,value));
      render();
    }
  };
  bar.onlostpointercapture=()=>set(share);
  bar.ondblclick=()=>set(initial);
  bar.onkeydown=e=>{
    const {min,max}=bounds();
    const current=Math.min(max,Math.max(min,share));
    const change={ArrowUp:current-5,ArrowDown:current+5,Home:min,End:max}[e.key];
    if(change===undefined)return;
    e.preventDefault();
    set(Math.min(max,Math.max(min,change)));
  };
  const observer=new ResizeObserver(render);
  observer.observe(column);
  observer.observe(bar);
  render();
}
function bindPanels(){
  bindLiveDivider();
  const panels=$('panels'), dock=$('dock');
  const tools=$('rail').querySelectorAll('[data-panel]');
  const settingsVisible=()=>!panels.classList.contains('zoomQA') && !!panels.querySelector('dialog[open]:not(#qaPanel,#manualPanel)');
  function sync(){
    syncDividers();
    syncMeetings();
    $('settings').setAttribute('aria-expanded',String(!dock.hidden && settingsVisible()));
    const questions=!dock.hidden && $('qaPanel').open;
    $('historyQA').title=questions?'Schowaj pytania':'Napisz pytanie';
    $('historyQA').setAttribute('aria-label',$('historyQA').title);
    $('historyQA').querySelector('span').textContent=$('historyQA').title;
    const pair=questions && !!panels.querySelector('dialog[open]:not(#qaPanel,#picker)');
    $('expandQA').hidden=!pair;
    if(!pair && panels.classList.contains('zoomQA'))zoomQA(false);
    for(const tool of tools){
      tool.setAttribute('aria-expanded',String(!dock.hidden && $(tool.dataset.panel).open &&
        (!panels.classList.contains('zoomQA') || tool.dataset.panel==='qaPanel')));
    }
    for(const [shortcut,tool] of shortcuts){
      shortcut.setAttribute('aria-expanded',tool.getAttribute('aria-expanded'));
    }
    const costsOpen=$('toolCosts').ariaExpanded==='true';
    $('spending').ariaExpanded=String(costsOpen && !billDetails);
    $('liveCost').ariaExpanded=String(costsOpen && billDetails && recording);
    $('savedCost').ariaExpanded=String(costsOpen && billDetails && !recording);
  }
  const shortcuts=Object.entries({
    historyQA:'toolQA', editPrompts:'toolPrompts', sound:'toolAudio', menuKeys:'toolKeys', prepareTopics:'toolTopics',
    sourceQuick:'toolAudio', modelQuick:'toolModels', languageQuick:'toolTerms', manageTerms:'toolTerms'
  }).map(([alias,id])=>{
    const entry=$(alias),tool=$(id);
    entry.setAttribute('aria-controls',tool.dataset.panel);
    entry.onclick=()=>tool.click();
    return [entry,tool];
  });
  const changes=new MutationObserver(sync);
  changes.observe(panels,{attributes:true,attributeFilter:['open'],subtree:true});
  new MutationObserver(sync).observe(panels,{attributes:true,attributeFilter:['class']});
  new MutationObserver(sync).observe(dock,{attributes:true,attributeFilter:['hidden']});
  new MutationObserver(sync).observe($('periodLabel'),{attributes:true,attributeFilter:['hidden']});
  $('settings').setAttribute('aria-controls','dock');
  $('settings').onclick=()=>{
    if(panels.classList.contains('zoomQA')){
      zoomQA(false);
      if(settingsVisible())return;
    }
    if(!settingsVisible())openPanel('modelsPanel');
    else dock.hidden=!dock.hidden;
    if(dock.hidden)clearKeyFields();
  };
  for(const tool of tools){
    const panel=$(tool.dataset.panel);
    tool.setAttribute('aria-controls',panel.id);
    tool.onclick=async()=>{
      if(tool.getAttribute('aria-expanded')==='true')return closePanel(panel);
      if(panel.id==='costPanel'){
        const bill=recording?$('liveCost'):$('savedCost');
        if((recording||!$('result').hidden) && !bill.hidden)bill.click();
        else $('spending').click();
        return;
      }
      if(panel.id==='audioPanel' && !panel.open){
        try {await openAudio();}catch(e){warn(e);}
        return;
      }
      openPanel(panel.id);
      if(panel.id==='manualPanel')$('manual').focus();
      if(panel.id==='qaPanel')$('question').focus({preventScroll:true});
    };
  }
  for(const name of ['Hint','Summary']){
    const tool=$('tool'+name);
    tool.onclick=()=>{
      const hidden=document.body.classList.toggle('hide'+name);
      tool.setAttribute('aria-pressed',String(!hidden));
    };
  }
  for(const event of ['pointerdown','focusin'])panels.addEventListener(event,e=>{
    const panel=e.target.closest('dialog');
    if(panel)rememberPanel(panel);
  });
  sync();
  const bar=$('splitter');
  let preferred=Number(localStorage.getItem('panelWidth'));
  function resize(value){
    const min=Math.max(254,Math.min(326,innerWidth-390));
    const max=Math.max(min,Math.min(700,Math.floor(innerWidth*.46),innerWidth-430));
    const width=Math.round(Math.min(max,Math.max(min,value||Math.min(460,innerWidth*.32))));
    document.body.style.setProperty('--panel',width+'px');
    syncMeetings();
    bar.setAttribute('aria-valuemin',min);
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
  let grabOffset;
  bar.onpointerdown=e=>{
    if(e.button===0){
      grabOffset=e.clientX+dock.offsetWidth;
      bar.setPointerCapture(e.pointerId);
    }
  };
  bar.onpointermove=e=>{
    if(bar.hasPointerCapture(e.pointerId))resize(grabOffset-e.clientX);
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
    if(e.key!=='Escape'||e.defaultPrevented||$('diagnostics').open||$('speakerEditor').open||$('updatePanel').open)return;
    if(dock.hidden)return;
    const panel=panelHistory.findLast(p=>p.open && p.offsetHeight);
    e.preventDefault();
    if(panel)closePanel(panel);
    else dock.hidden=true;
  });
}
function selectTheme(dark){
  document.documentElement.classList.toggle('dark',dark);
  $('themeDark').setAttribute('aria-pressed',String(dark));
  $('themeLight').setAttribute('aria-pressed',String(!dark));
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
    field.placeholder='Wklej klucz '+names[p];
    field.title=keyNames[i]+'_'+profile.toUpperCase();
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
const modelFields={hint:'brain',ask:'questionModel',summary:'writer',final:'finalModel'};
const modelIds=Object.values(modelFields);
function bindPromptEditors(){
  const ask=$('askPrompt'),editor=$('askEditor');
  editor.value=ask.value;
  ask.addEventListener('input',()=>{if(editor.value!==ask.value)editor.value=ask.value;});
  editor.addEventListener('input',()=>{
    ask.value=editor.value;
    ask.dispatchEvent(new Event('input'));
  });
  for(const section of $('prompts').querySelectorAll('details')){
    const field=section.querySelector('textarea');
    const reset=section.querySelector('.resetPrompt');
    section.addEventListener('toggle',()=>{
      const panel=$('promptsPanel');
      if(section.open && panel.clientHeight){
        section.scrollIntoView({block:section.offsetHeight>panel.clientHeight-50?'start':'nearest'});
      }
    });
    const sync=()=>{reset.disabled=field.value===field.defaultValue;};
    if(field===editor)ask.addEventListener('input',sync);
    field.addEventListener('input',sync);
    reset.onclick=()=>{
      field.value=field.defaultValue;
      field.dispatchEvent(new Event('input'));
      field.focus();
    };
    sync();
  }
}
const activeModels=()=>modelIds.filter(id=>id!=='finalModel'||isOn('finalSummary')).map(id=>$(id).value.trim());
function needs(){
  const stt=$('stt').value;
  const profile=$('account').value;
  if(profile && isOn('analysis') && !configured(profile).length)return 'Brak klucza API.';
  const models=[stt];
  if(isOn('analysis')) models.push(...activeModels());
  if(models.includes(''))return !$('account').value?'Wybierz konto API.':catalogBusy()?'Pobieranie modeli…':'Wybierz modele analizy.';
  const cloud=[...new Set(models.map(provider).filter(p=>p!=='whisper'))];
  if(stt==='whisper' && !keys.whisper)return 'Brak plików Whisper. Uruchom whisper.ps1.';
  if(cloud.length && !profile)return 'Wybierz konto API.';
  const missing=cloud.filter(p=>!keys[profile]?.[providers.indexOf(p)]);
  return missing.length?'Brak klucza API · '+missing.map(p=>names[p]).join(', '):'';
}
function renderSettings(){
  for(const id of modelIds){
    const model=$(id).value;
    $(id).textContent=model?names[provider(model)]+' · '+model:'Wybierz model';
  }
  for(const section of $('prompts').querySelectorAll('details')){
    const label=section.querySelector('summary small');
    const name=$(modelFields[section.dataset.task]).value||'Wybierz model w ustawieniach';
    label.title=label.textContent=name;
  }
  const model=$('stt').value, offline=model==='whisper', ai=isOn('analysis');
  $('geminiTermsLimit').hidden=!model.startsWith('gemini-') || dict.term.length<=1000;
  const account=$('account').selectedOptions[0]?.textContent;
  $('modelTag').textContent=(offline?'Whisper':model)+(ai||!offline?' · '+account:' · lokalnie');
  $('termsTag').textContent=(dict.language.map(c=>c.toUpperCase()).join(' + ')||'Wykryj')+' · Pojęcia: '+dict.term.length;
  $('delay').disabled=model!=='gpt-live-transcribe'||recording||locked;
  $('delayHelp').hidden=model!=='gpt-live-transcribe';
  $('adaptiveControls').hidden=!model.startsWith('gpt-');
  $('polishContext').hidden=!model.startsWith('gpt-') || !dict.language.includes('pl') || !dict.language.includes('en');
  $('analysisSettings').hidden=!ai;
  $('analysisOff').hidden=ai;
  const reason=needs();
  $('apiHelp').textContent=reason;
  $('configure').hidden=!reason;
  $('configure').textContent=reason.startsWith('Brak klucza API')?'Ustaw klucz API':reason+' Otwórz ustawienia';
  const analysisNames=new Intl.ListFormat('pl').format([...new Set(activeModels().filter(Boolean).map(id=>names[provider(id)]))]);
  $('notice').textContent=(offline?'Whisper przetwarza audio lokalnie. ':'Dźwięk trafia do '+names[provider(model)]+'. ')+
    (ai && analysisNames?'Transkrypcja i prompty trafiają do '+analysisNames+'. ':'')+
    (ai && isOn('finalSummary')?'Pełna notatka uwzględnia też Twoje notatki, słownik i zaznaczone pytania lub odpowiedzi. ':'')+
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
      const choice=button(name,()=>{choice.ariaPressed=String(choice.ariaPressed!=='true');},'quiet device');
      choice.value=key;
      choice.ariaPressed=String(selected.includes(key));
      box.append(choice);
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
  const ids=Array.from(document.querySelectorAll('#audioPanel .device[aria-pressed=true]'),el=>el.value);
  if(!ids.length){$('audioError').textContent='Wybierz przynajmniej jedno urządzenie.';return;}
  $('applyAudio').disabled=true;
  try {
    if(recording) await invoke('switch_audio',{id:active,ids});
    selected=ids;
    localStorage.setItem('devices',JSON.stringify(ids));
    labels();
    closePanel($('audioPanel'));
  } catch(e){$('audioError').textContent=String(e);}
  finally{$('applyAudio').disabled=false;}
}

let saveTimer;
const vocabularyKey=field=>'vocabulary.'+($('account').value||'local')+'.'+field;
function readVocabulary(languages,terms){
  for(const code of languages.split(','))addEntry('language',code.toLowerCase());
  for(const value of terms.split(','))addEntry('term',value);
}
function loadVocabulary(){
  clearTimeout(saveTimer);
  resetDiscovery();
  vocabularyKeys.clear();
  dict.language.length=dict.term.length=0;
  for(const id of ['termInput','termSearch','languageSearch'])$(id).value='';
  hideLanguages();
  readVocabulary(localStorage.getItem(vocabularyKey('languages'))??'pl,en',localStorage.getItem(vocabularyKey('keywords'))||'');
  $('importTerms').hidden=localStorage.getItem('languages')===null && localStorage.getItem('keywords')===null;
  renderVocabulary();
}
function vocabularyChanged(){
  localStorage.setItem(vocabularyKey('languages'),dict.language.join(', '));
  localStorage.setItem(vocabularyKey('keywords'),dict.term.join(', '));
  renderVocabulary();
  labels();
  clearTimeout(saveTimer);
  if(recording){
    const id=active;
    saveTimer=setTimeout(()=>{
      if(recording && id===active)invoke('vocabulary',{id,languages:dict.language,keywords:speechKeywords(),polishContext:isOn('polishContext')}).catch(warn);
    },350);
  }
}
function addEntry(kind,raw){
  const value=raw.trim().replace(/\s+/g,' ');
  const key=identity(kind,value);
  if(!value||value.length>100||/[<>]/.test(value)||vocabularyKeys.has(key))return false;
  dict[kind].push(value);
  vocabularyKeys.add(key);
  ignored.delete(key);
  return true;
}
function removeEntry(kind,value){
  dict[kind]=dict[kind].filter(t=>t!==value);
  vocabularyKeys.delete(identity(kind,value));
  ignored.add(identity(kind,value));
  lastAdded=lastAdded.filter(x=>x.value!==value);
  vocabularyChanged();
}
function filterTerms(resetScroll=false){
  const list=$('keywords'),query=normalize($('termSearch').value.trim().replace(/\s+/g,' '));
  let matches=0;
  for(const row of list.children){
    if(row.classList.contains('termEmpty'))continue;
    const visible=row.dataset.search.includes(query);
    if(row.hidden===visible)row.hidden=!visible;
    if(visible)matches++;
  }
  const total=dict.term.length;
  $('termCount').textContent=query?matches+' / '+total:String(total);
  const empty=list.lastElementChild;
  empty.hidden=matches!==0;
  if(!matches)empty.textContent=total?'Brak pasujących pojęć.':'Słownik jest pusty.';
  if(resetScroll)list.scrollTop=0;
}
function renderVocabulary(){
  $('languages').replaceChildren(...dict.language.map(value=>{
    const b=button(tag('language',value)+' ×',()=>removeEntry('language',value),'chip');
    b.title='Usuń · '+value;return b;
  }));
  // Sorting affects only the view. Keep the provider's vocabulary and its order intact.
  const list=$('keywords'), rows=document.createDocumentFragment();
  for(const value of [...dict.term].sort(termOrder.compare)){
    const row=line(rows,'li','');
    row.dataset.search=normalize(value);
    line(row,'span',value);
    const remove=button('×',()=>removeEntry('term',value),'quiet');
    remove.title='Usuń ze słownika · '+value;
    remove.setAttribute('aria-label','Usuń pojęcie '+value);
    row.append(remove);
  }
  line(rows,'li','').className='termEmpty';
  list.replaceChildren(rows);
  filterTerms();
  renderSuggestions();
}
function discover(candidates){
  activeSuggestions=candidates;
  let changed=false;
  for(const {kind,value,confident} of candidates){
    if(ignored.has(identity(kind,value)))continue;
    const mode=$(kind==='language'?'langMode':'termMode').value;
    const unexpected=kind==='language' && dict.language.includes('pl') && dict.language.includes('en')
      && ['ru','uk','be','sr','bg','mk','kk','mn','ky','tg'].includes(value);
    if(confident && !unexpected && mode==='auto' && addEntry(kind,value)){
      lastAdded.unshift({kind,value});
      lastAdded=lastAdded.slice(0,4);
      changed=true;
    }
  }
  if(changed)vocabularyChanged(); else renderSuggestions();
}
function renderSuggestions(){
  const candidates=activeSuggestions.filter(({kind,value})=>$(kind==='language'?'langMode':'termMode').value!=='off' &&
    !ignored.has(identity(kind,value)) && !vocabularyKeys.has(identity(kind,value)));
  for(const [id,limit] of [['suggestions',1],['moreSuggestions',128]]){
    const box=$(id);
    const signature=JSON.stringify([lastAdded,candidates.slice(0,limit)]);
    if(box.signature===signature)continue;
    box.signature=signature;
    box.replaceChildren();
    for(const {kind,value} of lastAdded.slice(0,id==='suggestions'?(candidates.length?0:1):4)){
      box.append(button('Dodano '+tag(kind,value)+' · Cofnij',()=>removeEntry(kind,value),'chip undo'));
    }
    for(const {kind,value} of candidates.slice(0,limit)){
      const item=document.createElement('span');item.className='suggest';
      const name=tag(kind,value);
      const label=line(item,'span','');
      label.className='suggestLabel';
      line(label,'span',kind==='language'?'Dodać język?':'Dodać do słownika?');
      line(label,'strong',name).title=name;
      const add=button('Dodaj',()=>{
        if(addEntry(kind,value)){
          lastAdded=[{kind,value},...lastAdded].slice(0,4);
          vocabularyChanged();
        }
      },'addTerm');
      const skip=button('Pomiń',()=>{ignored.add(identity(kind,value));renderSuggestions();});
      add.setAttribute('aria-label','Dodaj '+name);
      skip.setAttribute('aria-label','Pomiń '+name);
      item.append(add,skip);
      box.append(item);
    }
  }
  $('manageTerms').textContent=candidates.length>1?'Słownik (+'+(candidates.length-1)+') ›':'Słownik ›';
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
  $('importTerms').onclick=()=>{
    readVocabulary(localStorage.getItem('languages')||'',localStorage.getItem('keywords')||'');
    vocabularyChanged();
    localStorage.removeItem('languages');
    localStorage.removeItem('keywords');
    $('importTerms').hidden=true;
  };
  selectTheme(document.documentElement.classList.contains('dark'));
  systemLight.onchange=()=>{if(!localStorage.getItem('theme'))selectTheme(!systemLight.matches);};
  for(const dark of [false,true])$(dark?'themeDark':'themeLight').onclick=()=>{
    selectTheme(dark);
    localStorage.setItem('theme',dark?'dark':'light');
  };
  document.querySelectorAll('[data-close]').forEach(btn=>btn.onclick=()=>closePanel(btn.closest('dialog')));
  $('diagnostics').onclick=e=>{if(e.target===$('diagnostics')&&e.clientX<$('diagnostics').getBoundingClientRect().left)$('diagnostics').close();};
  $('configure').onclick=()=>openPanel(needs().startsWith('Brak klucza API')?'keysPanel':'modelsPanel');
  $('toKeys').onclick=()=>openPanel('keysPanel');
  $('polishContext').addEventListener('click',vocabularyChanged);
  $('keyAccount').onchange=keyForms;
  $('account').onchange=()=>{$('keyAccount').value=$('account').value||'personal';$('keyMessage').textContent='';keyForms();loadProfile();};
  $('keyAccount').value=$('account').value||'personal';keyForms();
  action('reloadAudio',openAudio);
  $('applyAudio').onclick=applyAudio;
  const search=$('languageSearch');
  search.onfocus=search.oninput=listLanguages;search.onblur=hideLanguages;
  search.onkeydown=e=>{
    if(e.key==='Escape' && !$('choices').hidden){e.preventDefault();hideLanguages();return;}
    const opts=$('choices').children;
    if(!opts.length)return;
    if(e.key==='Enter'){e.preventDefault();opts[focusIndex].click();return;}
    if(!['ArrowDown','ArrowUp'].includes(e.key))return;
    e.preventDefault();
    opts[focusIndex].setAttribute('aria-selected','false');
    focusIndex=(focusIndex+(e.key==='ArrowDown'?1:-1)+opts.length)%opts.length;
    opts[focusIndex].setAttribute('aria-selected','true');opts[focusIndex].scrollIntoView({block:'nearest'});
  };
  const filter=$('termSearch');
  filter.oninput=()=>filterTerms(true);
  filter.onkeydown=e=>{
    if(e.key==='Escape' && filter.value){
      e.preventDefault();
      filter.value='';
      filterTerms(true);
    }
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
  loadVocabulary();
  for(const id of modelIds){
    const key=choiceKey(account,id);
    // Migrate explicit choices from earlier releases only into the active profile.
    if(account && localStorage.getItem(id)){
      if(!localStorage.getItem(key))localStorage.setItem(key,localStorage.getItem(id));
      localStorage.removeItem(id);
    }
    const saved=account?localStorage.getItem(key)||'':'';
    $(id).value=saved.trim().toLowerCase()==='whisper'?'':saved;
  }
  // Split previously shared choices once per profile, before catalog suggestions.
  const migrated=choiceKey(account,'split');
  if(account && !localStorage.getItem(migrated)){
    for(const [id,source] of [['questionModel','brain'],['finalModel','writer']]){
      if(!$(id).value && $(source).value){
        $(id).value=$(source).value;
        localStorage.setItem(choiceKey(account,id),$(id).value);
      }
    }
    localStorage.setItem(migrated,'1');
  }
  syncCatalog();
}
function compareModels(a,b){
  const snapshot=id=>/-\d{4}-?\d{2}-?\d{2}$/.test(id);
  return Number(snapshot(a))-Number(snapshot(b))||b.localeCompare(a,'en',{numeric:true});
}
function suggestDefault(){
  const account=$('account').value;
  if(!account || recording || !isOn('analysis'))return;
  const services=configured(account);
  const preferred=provider($('stt').value);
  const source=services.includes(preferred)?preferred:services[0];
  if(!source)return;
  const ids=catalog(account,source).ids;
  // Only suggest a quick model actually present on this account. Never change
  // a saved choice, even when the provider stops listing it.
  const quick=ids.find(id=>/(?:^gpt-[\d.]+-luna|^gemini-[\d.]+-hydrogen|^claude-haiku-[\d-]+)$/.test(id)) ||
    ids.find(id=>/-(mini|flash-lite|flash)$/.test(id));
  if(quick)for(const id of modelIds)if(!$(id).value)$(id).value=quick;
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
  if(isOn('analysis') && account){
    for(const service of configured(account))void fetchModels(account,service,force);
    suggestDefault();
  }
  labels();redrawCatalog();
}
function bindModelPicker(){
  const dialog=$('picker'), search=$('modelSearch'), list=$('catalog'), refresh=$('refreshModels');
  let field, profile, filter='';
  function choose(id){
    if(locked || !profile || profile!==$('account').value || id.trim().toLowerCase()==='whisper')return;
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
    status.textContent=!services.length?(profile?'Ustaw klucz API dla tego konta.':'Wybierz konto API.'):
      [busy?'Pobieranie w tle…':'Modele z API · '+counts.reduce((sum,n)=>sum+n,0),...errors].join(' / ');
    refresh.disabled=busy||!services.length;
    if(needle==='whisper'){
      line(list,'p','Whisper służy wyłącznie do transkrypcji.','empty');
    }else if(!exact && profile && /^[a-zA-Z0-9][a-zA-Z0-9._:-]*$/.test(query)){
      const custom=button('Użyj własnego ID · '+query,()=>choose(query),'modelOption manual');
      list.append(custom);
    }
    if(!services.length && profile){
      list.append(button('Ustaw klucz API',()=>{dialog.close();openPanel('keysPanel');}));
    }else if(!results && !list.childElementCount){
      const msg=document.createElement('p');msg.className='empty';
      msg.textContent=busy?'Czekam na listę modeli…':!profile?'Wybierz profil w ustawieniach modeli.':'Brak pasujących modeli. Możesz wpisać własny identyfikator.';
      list.append(msg);
    }
    list.scrollTop=scroll;
    if(focused)Array.from(list.querySelectorAll('button')).find(b=>b.dataset.model===focused)?.focus({preventScroll:true});
  }
  redrawCatalog=()=>{if(dialog.open && profile===$('account').value)draw(true);};
  for(const id of modelIds){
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
      $('modelsPanel').after(dialog);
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
  $('analysis').addEventListener('click',()=>syncCatalog());
  $('stt').addEventListener('change',()=>syncCatalog());
  setInterval(()=>{if(!recording && !locked && !$('diagnostics').open)syncCatalog();},hour);
  loadProfile();
}
