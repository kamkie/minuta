'use strict';
const $ = id => document.getElementById(id);
const invoke = window.__TAURI__.core.invoke;
const dateFormat = new Intl.DateTimeFormat('pl-PL', {weekday:'long', day:'numeric', month:'long'});
const pad = n => String(n).padStart(2, '0');
const clock = ms => [Math.floor(ms/3600000), Math.floor(ms/60000)%60, Math.floor(ms/1000)%60].map(pad).join(':');
const stamp = id => id.slice(6,8)+'.'+id.slice(4,6)+'.'+id.slice(0,4)+' · '+id.slice(8,10)+':'+id.slice(10,12);
let active = null, recording = false, paused = false, locked = false;
let meetings = [], doc = null, interval, polling = false;
const peaks = Array(92).fill(0);

function warn(message) {
  $('alert').textContent = String(message);
  $('alert').hidden = !message;
}
window.explainClose = () => warn(recording ? 'Najpierw zakończ nagranie.' : 'Trwa transkrypcja. Poczekaj na zapis notatki.');
function action(id, fn) {
  $(id).onclick = async () => {
    warn('');
    try { await fn(); } catch (e) { warn(e); }
  };
}
function controls() {
  $('record').hidden = recording;
  $('pause').hidden = $('stop').hidden = $('live').hidden = !recording;
  $('setup').hidden = recording;
  $('title').readOnly = recording || locked;
  document.body.classList.toggle('running',recording);
  for(const id of ['account','stt','teams','context','analysis','brain','writer','delay']) $(id).disabled = recording || locked || (id==='delay' && $('stt').value!=='gpt-live-transcribe');
  $('record').disabled = locked || !!needs() || !selected.length;
  for (const id of ['pause','stop','brief','full','sound','settings','theme','editPrompts']) $(id).disabled = locked;
  $('new').disabled = locked || recording;
  $('testTeams').disabled = locked || recording;
  for (const item of $('list').children) item.disabled = locked || recording;
  $('pause').textContent = paused ? 'Wznów' : 'Wstrzymaj';
  $('state').textContent = paused ? 'Wstrzymano' : recording ? 'Nagrywanie' : 'Gotowe do nagrania';
  $('studio').classList.toggle('recording', recording && !paused);
}
async function serial(fn) {
  if (locked) return;
  locked = true;
  controls();
  try { await fn(); }
  finally { locked = false; controls(); }
}

function wave() {
  const c = $('signal');
  if (!c.clientWidth) return;
  const scale = window.devicePixelRatio || 1;
  const w = c.clientWidth, h = c.clientHeight;
  c.width = w*scale; c.height = h*scale;
  const ctx = c.getContext('2d');
  ctx.scale(scale,scale);
  const step = w/peaks.length;
  ctx.lineWidth = Math.max(2,step*.53);
  ctx.lineCap = 'round';
  peaks.forEach((v,i) => {
    const x = (i+.5)*step;
    const envelope = Math.sin(i*Math.PI/peaks.length);
    const idle = envelope * (.12 + .88*Math.pow(Math.sin(i*.133+.7),4)) * (.34+.64*Math.abs(Math.cos(i*1.7)));
    const half = Math.max(.5,(recording ? v : idle)*h*.47);
    const mix = Math.sin(i*.065)**2;
    ctx.strokeStyle = 'rgba('+Math.round(56+36*mix)+','+Math.round(178+77*mix)+','+Math.round(255-36*mix)+',' + (recording ? .97 : .58+.42*envelope) + ')';
    ctx.beginPath(); ctx.moveTo(x,h/2-half); ctx.lineTo(x,h/2+half); ctx.stroke();
  });
}
new ResizeObserver(wave).observe($('signal'));

async function refresh() {
  meetings = await invoke('history');
  $('list').replaceChildren();
  if (!meetings.length) {
    const p = document.createElement('p');
    p.textContent = 'Tutaj znajdziesz swoje nagrania i notatki.';
    $('list').append(p);
  }
  for (const m of meetings) {
    const item = document.createElement('button');
    item.textContent = item.title;
    item.title = m.title;
    item.classList.toggle('active', m.id === active);
    const when = document.createElement('small');
    when.textContent = stamp(m.id);
    item.append(when);
    item.onclick = () => serial(async () => {
      warn('');
      const data = await invoke('open_meeting', {id:m.id});
      active = m.id;
      showResult();
      display(data);
    }).catch(warn);
    $('list').append(item);
  }
  controls();
}
function showResult() {
  $('savedCost').hidden=true;
  const m = meetings.find(m=>m.id===active);
  $('studio').hidden = true; $('result').hidden = false;
  $('date').textContent = stamp(active);
  $('name').textContent = m?.title || 'Spotkanie';
  $('duration').textContent = clock(m?.duration || 0);
  $('text').className = 'busy';
  $('text').textContent = 'Kończę zapis spotkania…';
  for (const [i,item] of Array.from($('list').children).entries()) item.classList.toggle('active', meetings[i]?.id === active);
}
function appendSummary(parent,source){
  for(const raw of source.split('\n')){
    const text=raw.trim();
    if(!text)continue;
    const heading=/^#{1,6}\s+/.test(text);
    const node=line(parent,heading?'h2':'div','');
    const body=text.replace(/^#{1,6}\s+/,'').replace(/^[-*] \[ \] /,'☐ ').replace(/^[-*] /,'• ');
    for(const [index,part] of body.split(/\*\*([^*]+)\*\*/g).entries()){
      if(index%2)line(node,'strong',part);
      else node.append(part);
    }
  }
}
function display(data, full=false) {
  doc = data;
  renderBill($('savedCost'),data.costs);
  $('brief').classList.toggle('active', !full);
  $('full').classList.toggle('active', full);
  const text = $('text');
  text.className = '';
  text.replaceChildren();
  if (full) {
    text.textContent = data.transcript || 'Brak transkrypcji.';
    return;
  }
  const add = (tag,str) => {
    const element = document.createElement(tag);
    element.textContent = str;
    text.append(element);
  };
  const manual = meetings.find(m=>m.id===active)?.manual;
  if (manual) { add('h2','Moje notatki'); add('div',manual); }
  appendSummary(text,data.summary);
  if (!data.transcript) add('p','Brak transkrypcji. Nagranie znajdziesz w plikach spotkania.');
  else if (!data.summary) add('p','Brak podsumowania. Otwórz transkrypcję.');
  else add('p','Podsumowanie AI · Minuta.md');
}
async function fresh() {
  active = null;
  $('date').textContent = dateFormat.format(new Date());
  $('studio').hidden = false; $('result').hidden = true;
  $('title').value = $('manual').value = $('context').value = '';
  $('clock').textContent = clock(0);
  peaks.fill(0); wave();
  resetDiscovery();
  await enumerate();
  await refresh();
}

let revision=0, transcript='', summary='', lastError='';
const pending = new Map(), seen = {}, next = {}, failed = new Set();
const preferences=['account','stt','delay','hintPrompt','summaryPrompt','hintTime','summaryTime','analysis','teams','langMode','termMode'];

function settings() {
  return {account:$('account').value, model:$('stt').value, delay:$('delay').value,
    keywords:dict.term,languages:dict.language, context:$('context').value};
}
function labels(){
  renderSettings();
  const timing = id=>+$(id).value ? $(id).value+' s' : 'ręcznie';
  $('timing').textContent = timing('hintTime')+' / '+timing('summaryTime');
  controls();
}
async function initialize(){
  keys=await invoke('accounts');
  for(const id of preferences){
    const value=localStorage.getItem(id);
    const check=$(id).type==='checkbox';
    if(value!==null) {
      if(check) $(id).checked=value==='true';
      else $(id).value=value;
    }
    $(id).addEventListener('input',()=>{
      localStorage.setItem(id,check?$(id).checked:$(id).value);
      labels();
    });
  }
  const saved=['personal','work'].filter(account=>keys[account].includes('Windows'));
  if(!$('account').value && saved.length===1 && $('stt').value!=='whisper'){
    $('account').value=saved[0];
  }
  bindPreferences();
  labels();
  await fresh();
}

function request(mode,question=''){
  if(!$('analysis').checked)return;
  if (pending.has(mode)) return pending.get(mode);
  const target=mode==='ask'?'answer':mode;
  const button=$(mode==='ask'?'ask':mode+'Now');
  const id=active;
  const req={mode, account:$('account').value, model:$(mode==='summary'?'writer':'brain').value,
    prompt:mode==='ask'?'':$(mode+'Prompt').value,previous:summary,question};
  button.disabled=true;
  $(target).classList.add('busy');
  const work=invoke('assist',{id,request:req}).then(answer=>{
    if (active!==id) return;
    if (mode==='summary') {
      summary=answer;
      $(target).replaceChildren();
      appendSummary($(target),answer);
    } else $(target).textContent=mode==='ask'?question+'\n'+answer:answer;
    failed.delete(mode);
  }).catch(e=>{
    failed.add(mode);
    if (active===id) warn(String(e)+' Po poprawieniu ustawień ponów ręcznie.');
  }).finally(()=>{
    $(target).classList.remove('busy');
    button.disabled=false;
    pending.delete(mode);
  });
  pending.set(mode,work);
  return work;
}
function update(mode,force=false){
  if (!recording || locked || !transcript) {
    if(force) warn('Poczekaj na pierwszą pełną wypowiedź.');
    return;
  }
  const now=Date.now(), seconds=Number($(mode+'Time').value);
  if(pending.has(mode)) return;
  if(!force && (!seconds || paused || failed.has(mode) || seen[mode]===revision || now<next[mode])) return;
  seen[mode]=revision;
  next[mode]=now+seconds*1000;
  return request(mode);
}
async function poll(){
  if (polling || locked || !recording) return;
  polling=true;
  try {
    const info=await invoke('meter',{revision});
    if(!info || !recording || locked) return;
    $('clock').textContent=clock(info.ms);
    renderBill($('liveCost'),info.costs);
    const [a,b]=info.levels.map(Math.sqrt);
    $('m1').value=a; $('m2').value=b;
    peaks.shift(); peaks.push(Math.max(a,b)); wave();
    if(info.error && info.error!==lastError) {lastError=info.error;warn(info.error);}
    $('speaker').textContent=info.speaker?'Teams · '+info.speaker:($('teams').checked?'Ja / Rozmówcy':'');
    $('speaker').title=info.speaker?'Ostatni mówca widoczny w panelu Teams':'Brak aktywnego panelu transkrypcji Teams';
    if(info.suggestions)discover(info.suggestions);
    const scroll=$('scroll');
    const follow=scroll.scrollHeight-scroll.scrollTop-scroll.clientHeight<45;
    if(info.text!==null){
      revision=info.revision;
      transcript=info.text;
      $('captions').textContent=transcript;
    }
    $('preview').textContent=info.preview || (revision?'':'Czekam na pierwszą wypowiedź…');
    if(follow) scroll.scrollTop=scroll.scrollHeight;
    if($('analysis').checked){update('hint'); update('summary');}
  } catch(e){warn(e);}
  finally{polling=false;}
}

action('record',()=>serial(async()=>{
  const config=settings();
  $('record').textContent='Uruchamianie…';
  try {
    active=await invoke('start',{title:$('title').value,settings:config,
      teams:$('teams').checked,ids:selected});
  } finally {$('record').replaceChildren(document.createElement('i'),'Rozpocznij nagrywanie');}
  recording=true; paused=false; revision=0;
  $('liveCost').hidden=true;
  transcript=summary=lastError='';
  failed.clear();
  for(const mode of ['hint','summary']){
    seen[mode]=0;
    next[mode]=Date.now()+(mode==='hint'?0:10000);
  }
  $('hint').textContent='Po pierwszej wypowiedzi pojawi się tu sugestia.';
  $('summary').textContent='Tutaj zbiorę decyzje, zadania i otwarte pytania.';
  for(const id of ['captions','preview','answer']) $(id).textContent='';
  $('question').value='';
  $('speaker').textContent='';
  resetDiscovery();
  document.querySelector('main').scrollTop=0;
  interval=setInterval(poll,150);
}));
action('pause',()=>serial(async()=>{
  await invoke('pause',{paused:!paused});
  paused=!paused;
}));
action('stop',()=>serial(async()=>{
  clearInterval(interval);
  $('stop').textContent='Zapisywanie…';
  let failure;
  try {
    const result=await invoke('stop',{manual:$('manual').value});
    failure=result?.error;
    recording=false;
    if(result?.suggestions)discover(result.suggestions);
  }
  catch(e){ failure=String(e); }
  recording=paused=false;
  $('stop').replaceChildren(document.createElement('i'),'Zakończ');
  await refresh();
  showResult();
  let data=await invoke('open_meeting',{id:active});
  const needsUpdate=seen.summary!==revision || data.transcript!==transcript;
  await Promise.allSettled([...pending.values()]);
  if($('analysis').checked && data.transcript && +$('summaryTime').value && !failed.has('summary') && (needsUpdate || !summary)) {
    $('text').textContent='Zapisuję ostatnie ustalenia…';
    await request('summary');
  }
  data=await invoke('open_meeting',{id:active});
  display(data);
  if(failure) warn(failure);
}));
action('new',()=>serial(fresh));
action('brief',()=>display(doc));
action('full',()=>display(doc,true));
action('all',()=>invoke('show_files',{id:null}));
action('files',()=>invoke('show_files',{id:active}));
action('hintNow',()=>update('hint',true));
action('summaryNow',()=>update('summary',true));
$('questionForm').onsubmit=e=>{
  e.preventDefault();
  const question=$('question').value.trim();
  if(!question || locked || !recording) return;
  if(!transcript) return warn('Poczekaj na pierwszą pełną wypowiedź.');
  $('question').value='';
  request('ask',question);
};
const amount=usd=>usd==null?'brak stawki':new Intl.NumberFormat('pl-PL',{minimumFractionDigits:2,maximumFractionDigits:6}).format(usd)+' USD';
function line(parent,tagName,text){
  const node=document.createElement(tagName);
  node.textContent=text;
  parent.append(node);
  return node;
}
function billValues(box,costs){
  const partial=costs.missing || costs.audio_usd==null;
  const unpriced=costs.missing && !costs.llm_usd;
  const total=(costs.audio_usd||0)+costs.llm_usd;
  box.replaceChildren();
  for(const [name,value] of [
    ['Transkrypcja',amount(costs.audio_usd)],
    ['LLM',unpriced?'brak wyceny':amount(costs.llm_usd)],
    [partial?'Suma częściowa':'Razem ≈',partial&&!total?'brak wyceny':amount(total)]
  ]){
    const item=line(box,'span',name+' ');
    line(item,'b',value);
  }
}
let selectedBill, billDetails=false;
function renderBill(target,costs){
  target.hidden=!costs;
  if(!costs)return;
  selectedBill=costs;
  billValues(target,costs);
  if($('costPanel').open && billDetails)showBill();
}
function showBill(){
  const costs=selectedBill;
  const content=$('costContent');
  content.replaceChildren();
  line(content,'h3','To spotkanie');
  billValues(line(content,'div',''),costs);
  line(content,'h3','Transkrypcja');
  line(content,'strong',costs.speech);
  const seconds=costs.audio_ms.map(ms=>(ms/1000).toLocaleString('pl-PL',{maximumFractionDigits:2})+' s');
  line(content,'p',costs.speech==='whisper'?'Przetwarzanie lokalne · 0 USD':'Wysłane audio · Mikrofon '+seconds[0]+' · Komputer '+seconds[1]);
  line(content,'h3','Analiza rozmowy');
  if(!costs.tasks.length)line(content,'p','Brak odpowiedzi modelu.');
  const modes={hint:'Podpowiedzi',summary:'Podsumowania',ask:'Pytania'};
  for(const task of costs.tasks){
    const row=line(content,'section','');
    const top=line(row,'div','');top.className='row';
    line(top,'strong',(modes[task.mode]||task.mode)+' × '+task.calls);
    line(top,'b',task.missing===task.calls?'brak wyceny':amount(task.usd));
    line(row,'small',task.model);
    line(row,'p','Tokeny wejścia '+task.input+' (w tym z pamięci '+task.cached+') · wyjścia '+task.output);
  }
  if(costs.missing)line(content,'p','Brak danych o zużyciu lub stawki dla '+costs.missing+' wywołań. Suma ich nie obejmuje.');
}
for(const id of ['liveCost','savedCost'])action(id,()=>{
  billDetails=true;
  $('periodLabel').hidden=true;
  showBill();
  $('costPanel').showModal();
});
action('spending',async()=>{
  const history=await invoke('spending');
  const period=$('period');
  billDetails=false;
  $('periodLabel').hidden=false;
  period.replaceChildren(new Option('Wszystkie spotkania',''));
  for(const month of new Set(history.map(m=>m.id.slice(0,6)))){
    period.add(new Option(month.slice(4)+'.'+month.slice(0,4),month));
  }
  period.onchange=()=>{
    const rows=history.filter(m=>m.id.startsWith(period.value));
    const reports=rows.map(m=>m.costs).filter(Boolean);
    const box=$('costContent');box.replaceChildren();
    const total={audio_usd:0,llm_usd:0,missing:0};
    for(const bill of reports){
      total.audio_usd+=bill.audio_usd||0;
      total.llm_usd+=bill.llm_usd;
      total.missing+=bill.missing+Number(bill.audio_usd==null);
    }
    if(reports.length)billValues(line(box,'div',''),total);
    line(box,'p','Spotkania z wyceną: '+reports.length+' z '+rows.length+'. Starsze spotkania bez danych pomijam.');
    if(total.missing)line(box,'p','W sumie pominięto pozycje bez wyceny.');
    for(const {title,id,costs} of rows){
      const item=line(box,'section','');
      line(item,'strong',title);
      line(item,'small',stamp(id));
      if(costs)billValues(line(item,'div',''),costs);
      else line(item,'small','Brak danych o kosztach');
    }
  };
  period.onchange();$('costPanel').showModal();
});

const probeStates={
  starting:['Sprawdzam Teams…',''],
  no_window:['Brak widocznego okna Teams','Otwórz desktopowy Teams i przywróć okno rozmowy.'],
  no_call:['Widzę Teams, ale nie widzę rozmowy','Sprawdź, czy widać okno spotkania z przyciskiem opuszczenia rozmowy.'],
  no_panel:['Nie widzę panelu transkrypcji','W oknie rozmowy wybierz „Pokaż transkrypcję”.'],
  empty:['Panel widoczny · brak wypowiedzi','Poczekaj na pierwsze słowa w panelu.'],
  unrecognized:['Panel widoczny · brak przypisania','Nie udało się rozpoznać nazwiska i wypowiedzi. Sprawdź, czy widzisz oba w Teams.'],
  active:['Panel widoczny · ostatni mówca',''],
  stale:['Panel widoczny · brak nowych wypowiedzi','Ostatnie wpisy poniżej. Minuta czeka na świeże dane.'],
  ambiguous:['Kilka otwartych paneli','Zostaw widoczny panel tylko w jednej rozmowie.'],
  error:['Błąd odczytu UI Automation','Sprawdź, czy okno Teams odpowiada.']
};
function showTest(data){
  const {status,rows=[],windows=0,age_ms=0,read_ms=0}=data;
  const [title,note]=probeStates[status]||probeStates.error;
  $('testStatus').textContent=title;
  $('testWindows').textContent='Widoczne okna · '+windows;
  $('testCard').classList.toggle('accent',status==='active');
  $('testName').textContent=status==='active'?rows.at(-1)?.name||'':note;
  $('testAge').textContent=(rows.length?'Ostatnia zmiana '+Math.floor(age_ms/1000)+' s temu · ':'')+'Odczyt '+Math.floor(read_ms/1000)+' s temu';
  const box=$('testRows');
  box.replaceChildren(...rows.slice().reverse().map(row=>{
    const item=document.createElement('div');
    const name=document.createElement('strong');
    name.textContent=row.name+(row.time?' · '+row.time:'');
    const text=document.createElement('p');text.textContent=row.text;
    item.append(name,text);
    return item;
  }));
  if(!rows.length) box.textContent='Czekam na dane z Teams.';
  $('testMatch').textContent=!$('testPhrase').value.trim()?'':data.matched?'Dopasowanie · '+data.matched:'Brak pewnego dopasowania · Rozmówcy';
}
let probeId=0,probeTimer;
action('testTeams',async()=>{
  const session=++probeId;
  const dialog=$('diagnostics');
  showTest({status:'starting'});
  dialog.showModal();
  async function check(action){
    const phrase=$('testPhrase').value;
    try {
      const state=await invoke('teams_test',{action,phrase});
      if(session!==probeId || !dialog.open)return;
      showTest(state);
      probeTimer=setTimeout(()=>check('poll'),650);
    }catch(error){
      if(session!==probeId)return;
      showTest({status:'error'});$('testName').textContent=String(error);
    }
  }
  await check('start');
});
$('diagnostics').onclose=()=>{
  probeId++;clearTimeout(probeTimer);
  $('testPhrase').value='';
  showTest({status:'starting'});
  invoke('teams_test',{action:'stop',phrase:''}).catch(warn);
};
serial(initialize).catch(warn);
