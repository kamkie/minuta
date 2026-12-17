'use strict';
const $ = id => document.getElementById(id);
const invoke = window.__TAURI__.core.invoke;
const dateFormat = new Intl.DateTimeFormat(uiLocale, {weekday:'long', day:'numeric', month:'long'});
const pad = n => String(n).padStart(2, '0');
const clock = ms => [Math.floor(ms/3600000), Math.floor(ms/60000)%60, Math.floor(ms/1000)%60].map(pad).join(':');
function stamp(id){
  const date=uiLanguageCode==='pl'?id.slice(6,8)+'.'+id.slice(4,6)+'.'+id.slice(0,4)
    :id.slice(0,4)+'-'+id.slice(4,6)+'-'+id.slice(6,8);
  return date+' · '+id.slice(8,10)+':'+id.slice(10,12);
}
let active = null, recording = false, paused = false, locked = false;
let meetings = [], doc = null, interval, polling = false;
const peaks = Array(92).fill(0);
let showMeetings=true, showDuringRecording=false;
function crowded(){
  if($('dock').hidden)return false;
  const sidebar=parseFloat(getComputedStyle($('meetings')).width);
  return innerWidth<=1020 || innerWidth-sidebar-$('dock').offsetWidth-$('rail').offsetWidth-$('splitter').offsetWidth<450;
}
function syncMeetings(){
  const visible=(recording?showDuringRecording:showMeetings) && !crowded();
  $('meetings').hidden=!visible;
  $('toggleMeetings').setAttribute('aria-expanded',String(visible));
  $('toggleMeetings').title=visible?localize('Hide meeting list'):localize('Show meeting list');
}
$('toggleMeetings').onclick=()=>{
  const visible=$('meetings').hidden;
  if(visible && crowded()){
    $('dock').hidden=true;
    clearKeyFields();
  }
  if(recording)showDuringRecording=visible;else showMeetings=visible;
  syncMeetings();
};
window.addEventListener('resize',syncMeetings);

function warn(message) {
  $('alert').textContent = String(message);
  $('alert').hidden = !message;
}
window.explainClose = () => {
  if($('updatePanel').open && $('closeUpdate').disabled){
    $('updateMessage').textContent=localize('Updating Minuta. The app will restart when the update finishes.');
    return;
  }
  warn(recording ? localize('Stop recording first.') : pending.has('ask')?localize('Saving the answer.'):localize('Wait for the meeting and notes to finish saving.'));
};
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
  syncMeetings();
  for(const id of ['account','stt','teams','pair','pairName','autoRepair','context','adaptive','analysis','delay']) $(id).disabled = recording || locked || (id==='delay' && !supportsDelay($('stt').value));
  $('voices').disabled=recording||locked||!keys.voices;
  for(const id of [...modelIds,'finalSummary'])$(id).disabled=locked;
  $('record').disabled = locked || !!needs() || !selected.length;
  for (const id of ['pause','stop','brief','full','quality','questionsTab','sound','settings','themeDark','themeLight','editPrompts','qaModel','resume']) $(id).disabled = locked;
  $('new').disabled = locked || recording;
  $('testTeams').disabled = locked || recording;
  $('updates').disabled = locked || recording;
  $('uiLanguage').disabled = locked || recording || pending.size>0;
  for(const id of ['rename','saveTitle','cancelTitle','suggestTitle'])$(id).disabled=locked;
  $('confirmTitle').disabled=locked || !$('saveTitle').value.trim();
  for (const item of $('list').children) item.disabled = locked || recording;
  $('pause').textContent = paused ? localize('Resume') : localize('Pause');
  $('state').textContent = paused ? localize('Paused') : recording ? localize('Recording') : localize('Ready to record');
  $('studio').classList.toggle('recording', recording && !paused);
}
async function serial(fn) {
  if (locked) return;
  locked = true;
  controls();
  try { await fn(); }
  finally {
    locked = false;
    controls();
    if(deferredPrices && !recording)void syncPrices(true);
  }
}

function wave() {
  const c = $('signal');
  if (!c.clientWidth) return;
  const scale = window.devicePixelRatio || 1;
  const w = c.clientWidth, h = c.clientHeight;
  if(c.width!==Math.round(w*scale))c.width=Math.round(w*scale);
  if(c.height!==Math.round(h*scale))c.height=Math.round(h*scale);
  const ctx = c.getContext('2d');
  ctx.setTransform(scale,0,0,scale,0,0);
  ctx.clearRect(0,0,w,h);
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

let historyRequest=0;
async function refresh() {
  const request=++historyRequest;
  let rows;
  try { rows=await invoke('history'); }
  catch(error) {
    if(request===historyRequest)throw error;
    return;
  }
  if(request!==historyRequest)return;
  meetings = rows;
  $('list').replaceChildren();
  if (!meetings.length) {
    const p = document.createElement('p');
    p.textContent = localize('Your recordings and notes will appear here.');
    $('list').append(p);
  }
  for (const m of meetings) {
    const item = document.createElement('button');
    item.textContent = m.title;
    item.title = m.title;
    item.classList.toggle('active', m.id === active);
    const when = document.createElement('small');
    when.textContent = stamp(m.id);
    item.append(when);
    item.onclick = () => serial(async () => {
      warn('');
      await savingTopics;
      const data = await invoke('open_meeting', {id:m.id});
      suggestedTitle='';
      openTopics(data);
      active = m.id;
      showResult();
      display(data);
    }).catch(warn);
    $('list').append(item);
  }
  controls();
}
let suggestedTitle='',titleChoices=[];
function closeTitleEditor(){
  $('titleForm').hidden=true;
  $('resultTitle').hidden=false;
}
function titleSuggestions(data){
  const choices=[suggestedTitle];
  for(const line of data.summary.split('\n')){
    const text=line.trim().replace(/^[-•*+\d. )]+/,'').replace(/[*_`]/g,'').trim();
    if(!text.startsWith('#') && text.length>=8 && text.length<=90 && !/[<>|]/.test(text)){
      choices.push(text.replace(/[.]$/,''));
    }
    if(choices.length>=4)break;
  }
  return [...new Set(choices.filter(Boolean))];
}
function editTitle(){
  const current=$('name').textContent;
  titleChoices=titleSuggestions(doc);
  $('saveTitle').value=current;
  $('suggestTitle').hidden=!titleChoices.some(s=>s!==current);
  $('titleStatus').textContent=current===suggestedTitle?localize('Title from summary'):localize('Meeting saved');
  $('resultTitle').hidden=true;
  $('titleForm').hidden=false;
  $('confirmTitle').disabled=locked || !current;
  document.querySelector('main').scrollTop=0;
  if(!locked)$('saveTitle').select();
}
async function saveTitle(title){
  if(title!==$('name').textContent){
    await invoke('rename_meeting',{id:active,title});
    $('name').title=$('name').textContent=title;
    await refresh();
  }
}
$('rename').onclick=editTitle;
$('cancelTitle').onclick=closeTitleEditor;
$('saveTitle').oninput=()=>$('confirmTitle').disabled=locked || !$('saveTitle').value.trim();
$('saveTitle').onkeydown=e=>{
  if(e.key==='Escape'){e.preventDefault();closeTitleEditor();}
};
$('suggestTitle').onclick=()=>{
  const field=$('saveTitle');
  field.value=titleChoices[(titleChoices.indexOf(field.value)+1)%titleChoices.length];
  $('titleStatus').textContent=localize('Suggested from summary');
  $('confirmTitle').disabled=false;
  field.select();
};
$('titleForm').onsubmit=e=>{
  e.preventDefault();
  const title=$('saveTitle').value.trim();
  if(!title || locked)return;
  serial(async()=>{
    await saveTitle(title);
    closeTitleEditor();
  }).catch(warn);
};
function showResult() {
  closeTitleEditor();
  resetQuestions();
  document.querySelector('main').scrollTop=0;
  $('savedCost').hidden=true;
  const m = meetings.find(m=>m.id===active);
  $('studio').hidden = true; $('result').hidden = false;
  $('date').textContent = stamp(active);
  $('name').title=$('name').textContent=m?.title || localize('Meeting');
  $('duration').textContent = clock(m?.duration || 0);
  $('text').className = 'busy';
  $('text').textContent = localize('Finishing the save…');
  for (const [i,item] of Array.from($('list').children).entries()) item.classList.toggle('active', meetings[i]?.id === active);
}
function display(data, full=false) {
  doc = data;
  $('savedQA').hidden=true;
  $('text').hidden=false;
  $('questionsTab').classList.remove('active');
  $('questionsTab').textContent=localize('Questions')+(data.questions?.length?' · '+data.questions.length:'');
  renderBill($('savedCost'),data.costs,meetings.find(m=>m.id===active)?.duration);
  $('brief').classList.toggle('active', !full);
  $('full').classList.toggle('active', full);
  const text = $('text');
  text.scrollTop=0;
  text.className = '';
  text.replaceChildren();
  if (full) {
    text.className='turns';
    renderTranscript(text,data.transcript || localize('No transcript.'));
    return;
  }
  const add = (tag,str) => {
    const element = document.createElement(tag);
    element.textContent = str;
    text.append(element);
  };
  const manual = meetings.find(m=>m.id===active)?.manual;
  if (manual) { add('h2',localize('My notes')); add('div',manual); }
  appendSummary(text,data.summary);
  displaySelected(line(text,'section',''),data.questions||[]);
  if (!data.transcript) add('p',localize('No transcript. Find the recording in the meeting files.'));
  else if (!data.summary) add('p',localize('No summary. Open the transcript.'));
  else add('p',localize('AI summary · Minuta.md'));
}
async function fresh(initialDevices) {
  openTopics();
  resetQuestions();
  doc=null;
  if(billDetails && $('costPanel').open)closePanel($('costPanel'));
  active = null;
  $('date').textContent = dateFormat.format(new Date());
  $('studio').hidden = false; $('result').hidden = true;
  $('title').value = $('manual').value = $('context').value = '';
  $('clock').textContent = clock(0);
  peaks.fill(0); wave();
  resetDiscovery();
  await enumerate(initialDevices);
  if(initialDevices)void refresh().catch(warn);
  else await refresh();
}

let revision=0, voiceRevision=0, transcript='', summary='', lastError='', lastQA='';
const pending = new Map(), seen = {}, lastStart = {}, failed = new Set();
const waitingSince={}, started={}, lastTotal={};
let elapsed=0;
const seconds=ms=>(ms/1000).toLocaleString(uiLocale,{maximumFractionDigits:2})+' s';
const preferences=['autoRepair','account','delay','adaptive','polishContext','hintPrompt','summaryPrompt','askPrompt','finalPrompt','hintTime','summaryTime','finalSummary','analysis','teams','voices','langMode','termMode','useQA','listenHints','showMetrics'];

let logWarning=false, meterFailed=false;
function logEvent(kind,details={},id=active){
  if(!id)return;
  const event={kind,ms:elapsed,revision,...details};
  void invoke('log_event',{id,event}).catch(()=>{
    if(active!==id||logWarning)return;
    logWarning=true;
    if($('alert').hidden)warn(localize('Could not write the meeting log.'));
  });
}

const speechKeywords=()=>$('stt').value.startsWith('gemini-')?dict.term.slice(0,1000):dict.term;
function settings() {
  return {account:$('account').value, model:$('stt').value, delay:$('delay').value,
    adaptive:isOn('adaptive'),polish_context:isOn('polishContext'),voices:!!keys.voices&&isOn('voices'),
    keywords:speechKeywords(),languages:dict.language, context:$('context').value};
}
function labels(){
  renderSettings();
  $('repairSettings').hidden=!$('stt').value.startsWith('gpt-');
  document.body.classList.toggle('showMetrics',isOn('showMetrics'));
  $('toggleMetrics').setAttribute('aria-pressed',String(isOn('showMetrics')));
  $('qaModel').textContent=[$('account').value?$('account').selectedOptions[0].textContent:localize('Choose an account'),$('questionModel').value||localize('Choose a model')].join(' · ');
  const timing = id=>+$(id).value ? $(id).selectedOptions[0].textContent.replace(/^(Co|Every) /,'') : localize('manual');
  $('timing').textContent = timing('hintTime')+' / '+timing('summaryTime');
  controls();
}
async function initialize(){
  await invoke('set_ui_language',{language:uiLanguageCode});
  $('answer').dataset.empty=localize('What would you like to ask? You can also paste a screenshot.');
  const [accounts,inputs]=await Promise.all([invoke('accounts'),invoke('devices')]);
  keys=accounts;
  $('voices').ariaPressed=String(!!keys.voices);
  $('voicesHelp').textContent=localize(keys.voices?
    'Numbers voices in computer audio after a few seconds. Teams names and manual edits take priority.':
    'Run pyannote.ps1 to install speaker detection, then restart Minuta.');
  $('askPrompt').defaultValue=$('askEditor').defaultValue;
  if(localStorage.getItem('finalSummary')===null){
    const oldTime=localStorage.getItem('summaryTime');
    localStorage.setItem('finalSummary',String(oldTime!=='0'));
    if(oldTime==='45')localStorage.removeItem('summaryTime');
  }
  for(const id of preferences){
    if(id==='voices'&&!keys.voices)continue;
    if(id==='hintPrompt' && localStorage.getItem(id)==='Podpowiedz w jednym zdaniu, co teraz powiedzieć lub o co zapytać.'){
      localStorage.removeItem(id);
    }
    const value=localStorage.getItem(id);
    const field=$(id);
    const toggle=field.hasAttribute('aria-pressed');
    if(value!==null && !(id.endsWith('Prompt') && isDefaultPrompt(field,value))){
      if(toggle)field.ariaPressed=String(value==='true');
      else field.value=value;
    }
    field.addEventListener(toggle?'click':'input',()=>{
      if(toggle)field.ariaPressed=String(!isOn(id));
      if(id.endsWith('Prompt') && field.value===field.defaultValue)localStorage.removeItem(id);
      else localStorage.setItem(id,toggle?field.ariaPressed:field.value);
      labels();
    });
  }
  const saved=['personal','work'].filter(account=>keys[account].includes('Windows'));
  if(!$('account').value && saved.length===1 && (localStorage.getItem(choiceKey('','stt'))||localStorage.getItem('stt'))!=='whisper'){
    $('account').value=saved[0];
  }
  $('toggleMetrics').onclick=()=>$('showMetrics').click();
  bindPreferences();
  bindTopics();
  bindScroll();
  bindQuestions();
  bindPromptEditors();
  labels();
  await fresh(inputs);
}

function request(task,question='',wait_ms=null,image=null,retry=null){
  const mode=task==='final'?'summary':task;
  const after=mode==='ask' && archivedQuestions();
  if(!isOn('analysis'))return;
  if (pending.has(mode)) return pending.get(mode);
  const asking=mode==='ask';
  const button=$(mode==='ask'?'ask':mode+'Now');
  const id=active;
  const req={mode:task, account:$('account').value, model:$(modelFields[task]).value,
    prompt:$(task+'Prompt').value,previous:after?'':summary,question};
  if(task==='final')req.glossary=[...dict.term];
  if(asking){
    req.request_id=retry?.request_id||crypto.randomUUID();
    req.reply_to=retry?retry.reply_to:after?replyTo:null;
  }
  if(after){
    req.after=true;
    if(!retry)selectReply(null);
  }
  req.extra=sharedContext();
  if(asking){
    if(image)req.extra.image=image;
    req.extra.requirements=requirementsFor(question,after?doc.transcript:transcript);
  }
  const box=asking?(retry?.box||beginQuestion(question,image)):$(mode);
  if(retry)box.textContent=localize('Retrying question…');
  const wasEmpty=box.classList.contains('placeholder');
  const previous=Array.from(box.childNodes);
  button.disabled=true;
  const onDelta=new window.__TAURI__.core.Channel();
  let partial='', first=null, finished=false;
  button.classList.add('busy');
  function showAnswer(text){
    box.classList.remove('placeholder');
    const top=box.scrollTop;
    box.replaceChildren();
    appendSummary(box,text);
    box.scrollTop=top;
  }
  const start=started[mode]=performance.now();
  const duration=()=>Math.round(performance.now()-start);
  onDelta.onmessage=part=>{
    if(finished || active!==id)return;
    if(task==='final'){
      $('text').textContent=part;
      return;
    }
    partial+=part;
    if(!partial.trim())return;
    if(first===null){
      first=duration();
      button.classList.remove('busy');
      box.scrollTop=0;
    }
    showAnswer(partial);
  };
  const work=invoke('assist',{id,request:req,onDelta}).then(async ({text:answer,question_index,suggested_title})=>{
    finished=true;
    if (active!==id) return;
    const total_ms=duration();
    logEvent('request_finished',{mode:after?'followup':task,duration_ms:total_ms},id);
    const first_ms=first??total_ms;
    lastTotal[mode]=total_ms;
    if(mode==='summary'){
      summary=answer;
      if(suggested_title)suggestedTitle=suggested_title;
    }
    if(asking && !after)lastQA=localize('Question: ')+Array.from(question).slice(0,350).join('')+localize('\nAnswer: ')+Array.from(answer).slice(0,1100).join('');
    if(first===null && mode!=='summary')box.scrollTop=0;
    showAnswer(answer);
    if(asking && !after)finishLiveQuestion(box,question_index,question,answer);
    button.classList.remove('busy');
    failed.delete(mode);
    try {
      await invoke('record_timing',{id,mode:after?'followup':task,model:req.model,sample:{wait_ms,first_ms,total_ms}});
    } catch(e){warn(localize('Could not save response time. ')+e);}
  }).catch(e=>{
    finished=true;
    logEvent('request_failed',{mode:after?'followup':task,duration_ms:duration()},id);
    if(asking){
      if(active===id)failedQuestion(box,req,image,String(e));
      return false;
    }
    if(active!==id)return;
    if(first!==null){
      box.classList.toggle('placeholder',wasEmpty);
      box.replaceChildren(...previous);
    }
    failed.add(mode);
    if (active===id) warn(task==='final'?localize('Could not generate the final summary. ')+e:String(e)+localize(' Check your settings, then retry manually.'));
  }).finally(()=>{
    button.classList.remove('busy');
    delete started[mode];
    button.disabled=false;
    pending.delete(mode);
    $('uiLanguage').disabled=locked||recording||pending.size>0;
  });
  pending.set(mode,work);
  $('uiLanguage').disabled=true;
  return work;
}
function update(mode,force=false){
  if(mode==='hint'&&reading&&!force)return;
  const interim=mode==='hint'&&hintPreviewReady(force);
  if (!recording || locked || (!transcript&&!interim)) {
    if(force){
      if(recording&&!locked&&mode==='hint')logEvent('hint_skipped',{mode,reason:'no_turn',manual:true});
      warn(localize('Wait for the first complete turn.'));
    }
    return;
  }
  const now=performance.now(), cadence=Number($(mode+'Time').value);
  const time=mode==='summary'?elapsed:now;
  const next=lastStart[mode]==null?time:lastStart[mode]+cadence*1000;
  const dirty=seen[mode]!==revision||interim;
  const automatic=cadence && !paused && !failed.has(mode) && dirty;
  const stats=$(mode+'Stats');
  const label=lastTotal[mode]!=null?(lastTotal[mode]/1000).toLocaleString(uiLocale,{minimumFractionDigits:2,maximumFractionDigits:2})+' s':'—';
  if(stats.textContent!==label)stats.textContent=label;
  const left=Math.ceil((next-time)/1000);
  const remaining=started[mode]!=null?Math.floor((now-started[mode])/1000)+' s…':
    automatic && left>0?localize('In ')+(left>=60?Math.floor(left/60)+':'+pad(left%60):left+' s'):'';
  if($(mode+'Next').textContent!==remaining)$(mode+'Next').textContent=remaining;
  if(pending.has(mode)) return;
  if(mode==='hint'&&!force&&now<retryAnalysisAt)return;
  if(!force && (!automatic || (time<next && !(mode==='hint'&&urgentHint))))return;
  const wait=force?null:Math.max(0,elapsed-(waitingSince[mode]??elapsed));
  seen[mode]=revision;
  lastStart[mode]=time;
  waitingSince[mode]=null;
  return mode==='hint'?requestHints(wait):request(mode,'',wait);
}
async function poll(){
  if (polling || locked || !recording) return;
  polling=true;
  try {
    const info=await invoke('meter',{revision,voiceRevision});
    if(!info || !recording || locked) return;
    meterFailed=false;
    const time=clock(info.ms);
    if($('clock').textContent!==time)$('clock').textContent=time;
    elapsed=info.ms;
    tickHints();
    renderBill($('liveCost'),info.costs,elapsed);
    const [a,b]=info.levels.map(Math.sqrt);
    $('m1').value=a; $('m2').value=b;
    peaks.shift(); peaks.push(Math.max(a,b)); wave();
    if(info.error && info.error!==lastError) {lastError=info.error;logEvent('speech_warning');warn(info.error);}
    const detection=info.voices==='failed'?localize('pyannote unavailable'):
      info.voices==='starting'?localize('Starting pyannote…'):
      info.voices==='ready'?'pyannote · '+(info.voiceCount||0):'';
    const speaker=[detection,info.speaker?'Teams · '+info.speaker:''].filter(Boolean).join(' / ')||
      (isOn('teams')?localize('Me / Others'):'');
    if($('speaker').textContent!==speaker){
      $('speaker').textContent=speaker;
      $('speaker').title=detection?speaker:info.speaker?localize('Last speaker visible in the Teams panel'):localize('No active Teams transcript panel');
    }
    if(info.suggestions)discover(info.suggestions);
    const scroll=$('scroll');
    const follow=nearEnd(scroll);
    if(info.text!==null){
      voiceRevision=info.voiceRevision||0;
      if(revision!==info.revision){
        for(const mode of ['hint','summary'])waitingSince[mode]??=elapsed;
        revision=info.revision;
        logEvent('transcript',{turns:info.text?info.text.trimEnd().split('\n').length:0});
        const last=info.text.trimEnd().split('\n').at(-1);
        if(info.text!==transcript && /[?？]$/.test(last) && !last.includes('] Ja · '))urgentHint=true;
      }
      transcript=info.text;
      renderTranscript($('captions'),transcript);
      if(selectedTopic)highlightEvidence();
    }
    trackHintPreview(info.preview||'');
    const preview=info.preview || (transcript?'':localize('Waiting for the first turn…'));
    const changed=$('preview').turn!==preview;
    if(changed){
      $('preview').turn=preview;
      renderTranscript($('preview'),preview,true);
    }
    if(follow && (changed || info.text!==null))scroll.scrollTop=scroll.scrollHeight;
    $('follow').hidden=nearEnd(scroll);
    if(isOn('analysis')){update('hint');prefetchMemory();update('summary');}
  } catch(e){
    if(!meterFailed)logEvent('meter_failed');
    meterFailed=true;
    warn(e);
  }
  finally{polling=false;}
}

async function startMeeting(resume=null){
  const old=resume?meetings.find(m=>m.id===resume):null;
  if(resume && (!old || !doc))return;
  if(resume && (needs() || !selected.length)){
    if(!selected.length)await openAudio();else openPanel('modelsPanel');
    return warn(needs()||localize('Choose an audio source.'));
  }
  $('picker').close();
  if($('costPanel').open)closePanel($('costPanel'));
  const config=settings();
  if(old)config.context=old.context||'';
  $('record').textContent=localize('Starting…');
  try {
    active=await invoke('start',{title:old?.title||$('title').value,settings:config,resume,
      pair:isOn('pair')?$('pairName').value.trim():null,teams:isOn('teams'),ids:selected});
  } finally {$('record').replaceChildren(document.createElement('i'),localize('Start recording'));}
  recording=true; paused=false; revision=voiceRevision=0;
  if(!old && (topics.length || meetingGoal()))await saveTopics();
  showDuringRecording=false;
  $('liveName').textContent=old?.title||$('title').value.trim()||localize('New meeting');
  $('liveName').title=$('liveName').textContent;
  resetQuestions();
  $('studio').hidden=false;
  $('result').hidden=true;
  $('liveCost').hidden=true;
  transcript=summary=lastError=lastQA=suggestedTitle='';
  resetHints();
  renderTopics();
  seen.memory=0;
  clearPhoto();
  $('preview').turn=null;
  $('follow').hidden=true;
  failed.clear();
  elapsed=old?.duration||0;
  logWarning=meterFailed=false;
  logEvent(old?'resume':'start',{provider:provider(config.model),analysis:isOn('analysis'),cadence_s:+$('hintTime').value,listening_enabled:isOn('listenHints')});
  for(const mode of ['hint','summary']){
    seen[mode]=0;
    lastStart[mode]=mode==='summary'?elapsed:null;
    waitingSince[mode]=lastTotal[mode]=null;
    $(mode+'Next').textContent='';
    $(mode+'Stats').textContent='—';
    $(mode+'Stats').disabled=true;
  }
  if(memory.pins.length)renderHints();
  else{
    $('hint').classList.add('placeholder');
    $('hint').textContent=+$('hintTime').value?localize('Listening for a useful moment to speak.'):localize('Select “Get hint” for a suggestion.');
  }
  $('summary').textContent=localize('Decisions, tasks and open questions will appear here.');
  for(const id of ['captions','preview','answer']) $(id).textContent='';
  $('question').value='';
  $('speaker').textContent='';
  $('clock').textContent=clock(old?.duration||0);
  if(old){
    $('context').value=config.context;
    $('title').value=old.title;
    $('manual').value=old.manual;
    transcript=doc.transcript;
    summary=doc.summary;
    renderTranscript($('captions'),transcript);
    if(summary){
      $('summary').replaceChildren();
      appendSummary($('summary'),summary);
    }
    renderQuestions(doc.questions||[],false);
    const last=doc.questions?.findLast(q=>q.answer);
    if(last)lastQA=localize('Question: ')+last.question.slice(0,350)+localize('\nAnswer: ')+last.answer.slice(0,1100);
    requestAnimationFrame(()=>$('scroll').scrollTop=$('scroll').scrollHeight);
  }
  resetDiscovery();
  document.querySelector('main').scrollTop=0;
  interval=setInterval(poll,150);
}
action('record',()=>serial(()=>startMeeting()));
action('resume',()=>serial(()=>startMeeting(active)));
action('pause',()=>serial(async()=>{
  await invoke('pause',{paused:!paused});
  paused=!paused;
  logEvent(paused?'pause':'continue');
}));
action('stop',()=>serial(async()=>{
  clearInterval(interval);
  stopHints();
  clearSources();
  clearPhoto();
  if($('qaPanel').open)closePanel($('qaPanel'));
  if($('manualPanel').open)closePanel($('manualPanel'));
  $('stop').textContent=localize('Saving…');
  let failure,check;
  try {
    const result=await invoke('stop',{manual:$('manual').value});
    failure=result?.error;
    check=result?.quality && isOn('autoRepair') && $('stt').value.startsWith('gpt-');
    recording=false;
    if(result?.suggestions)discover(result.suggestions);
  }
  catch(e){ failure=String(e); }
  recording=paused=false;
  logEvent('stop',{warnings:failure?1:0,partial_chars:hintPreview.length});
  trackHintPreview('');
  renderTopics();
  $('stop').replaceChildren(document.createElement('i'),localize('Stop'));
  await refresh();
  showResult();
  await Promise.allSettled([...pending.values()]);
  await savingTopics;
  let data=await invoke('open_meeting',{id:active});
  if(check){
    try{
      const result=await qualityCommand({kind:'repair',settings:settings(),latest:true},data.transcript,$('text'));
      if(result.warning)failure=[failure,result.warning].filter(Boolean).join(' ');
      data=await invoke('open_meeting',{id:active});
    }catch(error){failure=[failure,error].filter(Boolean).join(' ');}
  }
  if(isOn('analysis') && +$('hintTime').value && !failed.has('hint') && revision && data.transcript.trim()){
    transcript=data.transcript;
    await requestHints(null,true);
    await savingTopics;
  }
  $('pairName').value='';
  $('pair').ariaPressed='false';
  $('pairLabel').hidden=true;
  lastQA='';
  $('answer').replaceChildren();
  if(isOn('analysis') && isOn('finalSummary') && data.transcript.trim() &&
     (revision || data.transcript!==transcript)) {
    $('text').textContent=localize('Preparing full meeting notes…');
    await request('final');
  }
  data=await invoke('open_meeting',{id:active});
  display(data);
  if(!failure && !$('title').value.trim() && suggestedTitle){
    try {await saveTitle(suggestedTitle);}
    catch(e){failure=String(e);}
  }
  editTitle();
  if(failure) warn(failure);
}));
action('new',()=>serial(fresh));
action('pair',()=>{
  $('pair').ariaPressed=String(!isOn('pair'));
  $('pairLabel').hidden=!isOn('pair');
});
bindQuality();
action('brief',()=>display(doc));
action('full',()=>display(doc,true));
action('questionsTab',showQuestions);
action('all',()=>invoke('show_files',{id:null}));
action('files',()=>invoke('show_files',{id:active}));
action('hintNow',()=>update('hint',true));
action('summaryNow',()=>update('summary',true));
$('questionForm').onsubmit=e=>{
  e.preventDefault();
  sendQuestion($('question').value.trim(),attachment);
};
function sendQuestion(question,image,retry=null){
  const after=archivedQuestions();
  if(locked || (!recording && !after) || pending.has('ask'))return;
  if(!isOn('analysis')){
    openPanel('modelsPanel');
    return warn(localize('Enable analysis in Models and account to send questions to the API.'));
  }
  if(preparing)return warn(localize('Preparing the image.'));
  if(!question)return warn(localize('Enter a question.'));
  if(!after && !transcript && !image)return warn(localize('Wait for the first complete turn or add an image.'));
  if(after){
    if(doc.questions_error)return warn(doc.questions_error);
    if(!doc.transcript && !doc.summary && !doc.questions?.some(x=>x.answer) && !image)return warn(localize('No meeting content. Add an image to your question.'));
    if(!$('account').value || !$('questionModel').value){
      openPanel('modelsPanel');
      return warn(localize('Choose an account and a model for questions.'));
    }
  }
  warn('');
  if(!retry || retry.needsPhoto)clearPhoto();
  if(!retry)$('question').value='';
  if(!after)return request('ask',question,null,image,retry);
  serial(async()=>{
    if(await request('ask',question,null,image,retry)===false)return;
    const data=await invoke('open_meeting',{id:active});
    display(data);
    showQuestions();
  }).catch(warn);
}
const usdFormat=new Intl.NumberFormat(uiLocale,{minimumFractionDigits:4,maximumFractionDigits:6});
const amount=usd=>usd==null?localize('rate unavailable'):usdFormat.format(usd)+' USD';
function line(parent,tagName,text){
  const node=document.createElement(tagName);
  node.textContent=text;
  parent.append(node);
  return node;
}
function hourly(total,ms){
  return ms>0 && total!=null?(total*3600000/ms).toLocaleString(uiLocale,{minimumFractionDigits:2,maximumFractionDigits:3})+' USD/h':'—';
}
function followupCost(costs){
  return costs.tasks.reduce((sum,t)=>sum+(t.mode==='followup'?t.usd:0),0);
}
function billValues(box,costs,ms){
  const partial=costs.partial_audio || costs.missing || costs.audio_usd==null;
  const unpriced=costs.missing && !costs.llm_usd;
  const total=(costs.audio_usd||0)+costs.llm_usd;
  const liveTotal=Math.max(0,total-followupCost(costs));
  let index=0;
  for(const [name,value] of [
    [costs.partial_audio?localize('Transcript segment'):localize('Transcript'),amount(costs.audio_usd)],
    ['LLM',unpriced?localize('unpriced'):amount(costs.llm_usd)],
    [partial?localize('Partial total'):localize('Total ≈'),partial&&!total?localize('unpriced'):amount(total)],
    [partial?localize('Partial rate'):localize('Average'),partial&&!liveTotal?'—':hourly(liveTotal,ms)]
  ]){
    const item=box.children[index++]||line(box,'span',name+' ');
    if(item.firstChild.data!==name+' ')item.firstChild.data=name+' ';
    if(!item.firstElementChild)line(item,'b',value);
    else if(item.firstElementChild.textContent!==value)item.firstElementChild.textContent=value;
  }
}
let selectedBill, billDuration, billDetails=false, billKey='';
function renderBill(target,costs,ms){
  target.hidden=!costs;
  if(!costs){
    if(billDetails && $('costPanel').open)closePanel($('costPanel'));
    return;
  }
  if(target.id==='liveCost')$('hintStats').disabled=$('summaryStats').disabled=false;
  selectedBill=costs;
  billDuration=ms;
  const key=JSON.stringify([active,target.id,Math.floor(ms/1000),costs.tasks,costs.missing,costs.recognition,costs.repair_ms]);
  if(key===billKey)return;
  billKey=key;
  billValues(target,costs,ms);
  if($('costPanel').open && billDetails)showBill();
}
function showTiming(row,t){
  if(!t?.count)return;
  const table=line(row,'table','');
  function cells(values,heading=false){
    const tr=line(table,'tr','');
    values.forEach((value,i)=>line(tr,i===0||heading?'th':'td',value));
  }
  cells(['',localize('Wait'),localize('First text'),localize('Total')],true);
  const sample=(name,wait,first,total)=>cells([name,wait==null?'—':seconds(wait),seconds(first),seconds(total)]);
  sample(localize('Last'),t.last.wait_ms,t.last.first_ms,t.last.total_ms);
  sample(localize('Average time'),t.auto?t.wait_ms/t.auto:null,t.first_ms/t.count,t.total_ms/t.count);
  line(row,'small',localize('Samples: ')+t.count+localize(' · Longest time to first text: ')+seconds(t.max_first_ms));
}
function showBill(){
  const costs=selectedBill;
  const content=$('costContent');
  const scroll=$('costPanel').scrollTop;
  content.replaceChildren();
  line(content,'h3',localize('This meeting · ')+clock(billDuration||0)+localize(' excluding pauses'));
  billValues(line(content,'div',''),costs,billDuration);
  const later=followupCost(costs);
  const liveLLM=Math.max(0,costs.llm_usd-later);
  line(content,'p',localize('Transcription · ')+hourly(costs.audio_usd,billDuration)+localize('   |   Analysis · ')+hourly(costs.missing&&!liveLLM?null:liveLLM,billDuration));
  if(later)line(content,'p',localize('Post-meeting questions · ')+amount(later)+localize('. Included in the total, excluded from the hourly rate.'));
  line(content,'h3',localize('Meeting analysis'));
  line(content,'p',localize('Wait time runs from the first new turn to the automatic request. Time to first text and total response time start at the request.'));
  if(!costs.tasks.length)line(content,'p',localize('No model responses.'));
  const modes={memory:localize('Conversation analysis'),hint:localize('Hints'),summary:localize('Live notes'),final:localize('Final summary'),ask:localize('Live questions'),followup:localize('Post-meeting questions')};
  for(const task of costs.tasks){
    const row=line(content,'section','');
    row.dataset.mode=task.mode;
    const top=line(row,'div','');top.className='row';
    line(top,'strong',(modes[task.mode]||task.mode)+' × '+task.calls);
    line(top,'b',task.missing===task.calls?localize('unpriced'):amount(task.usd));
    line(row,'small',task.model+(task.missing===task.calls||task.mode==='followup'?'':' · '+hourly(task.usd,billDuration)));
    showTiming(row,task.timing);
    line(row,'p',localize('Input tokens ')+task.input+localize(' (including cached ')+task.cached+localize(') · output ')+task.output+(task.reasoning?localize(' (including reasoning ')+task.reasoning+')':''));
  }
  line(content,'h3',localize('Transcript'));
  const speechLabel=model=>['no_earlier_data','Brak wcześniejszych danych','No earlier data'].includes(model)?localize('No earlier data'):model;
  line(content,'strong',costs.speech.split(' + ').map(speechLabel).join(' + '));
  // Reports from before catalog refreshes stored only the time at a fixed price.
  if(costs.repair_ms)line(content,'p',localize('Including repair · gpt-transcribe · ')+seconds(costs.repair_ms)+' · '+amount(costs.repair_usd??costs.repair_ms/60000*0.0045));
  if(costs.recognition){
    const {commits,empty,recovered}=costs.recognition;
    line(content,'p',localize('Recognition')+(costs.audio_segments?.length?localize(' · latest segment'):''));
    [localize('Microphone'),localize('Computer')].forEach((source,i)=>{
      if(commits[i])line(content,'small',source+localize(' · phrases sent ')+commits[i]+localize(' · empty results ')+empty[i]+localize(' · recovered from preview ')+recovered[i]);
    });
  }
  if(costs.audio_segments?.length){
    costs.audio_segments.forEach((s,i)=>line(content,'p',localize('Segment ')+(i+1)+' · '+speechLabel(s.model)+' · '+amount(s.usd)+localize(' · Microphone ')+seconds(s.ms[0])+localize(' · Computer ')+seconds(s.ms[1])));
  } else if(costs.speech==='whisper')line(content,'p',localize('Local processing · USD 0'));
  else {
    const lanes=line(content,'div','');lanes.className='lanes';
    [localize('Microphone'),localize('Computer')].forEach((source,i)=>line(line(lanes,'span',source+localize(' · sent')),'b',seconds(costs.audio_ms[i])));
    line(content,'p',localize('Bars show current audio levels. Duration is based on the number of samples sent. ')+(costs.speech.startsWith('gemini-')?
      localize('Gemini also receives silence, so both times can be similar.'):localize('Minuta skips extended silence and keeps a short buffer before and after speech.')));
  }
  if(costs.missing)line(content,'p',localize('No usage or rate data for ')+costs.missing+localize(' requests. They are excluded from the total.'));
  $('costPanel').scrollTop=scroll;
}
for(const id of ['liveCost','savedCost','hintStats','summaryStats'])action(id,()=>{
  if(billDetails && !id.endsWith('Stats') && hideIfVisible('costPanel'))return;
  billDetails=true;
  $('costTitle').textContent=localize('Costs and response times');
  $('periodLabel').hidden=true;
  showBill();
  openPanel('costPanel');
  $('costPanel').scrollTop=0;
  if(id.endsWith('Stats')){
    const row=$('costContent').querySelector('[data-mode="'+id.slice(0,-5)+'"]');
    row?.scrollIntoView({block:'nearest'});
  }
});
action('spending',async()=>{
  if(!billDetails && hideIfVisible('costPanel'))return;
  const history=await invoke('spending');
  const period=$('period');
  billDetails=false;
  $('costTitle').textContent=localize('API costs');
  $('periodLabel').hidden=false;
  period.replaceChildren(new Option(localize('All meetings'),''));
  for(const month of new Set(history.map(m=>m.id.slice(0,6)))){
    period.add(new Option(month.slice(4)+'.'+month.slice(0,4),month));
  }
  period.onchange=()=>{
    const rows=history.filter(m=>m.id.startsWith(period.value));
    const reports=rows.map(m=>m.costs).filter(Boolean);
    const box=$('costContent');box.replaceChildren();
    const total={audio_usd:0,llm_usd:0,missing:0,tasks:reports.flatMap(b=>b.tasks)};
    for(const bill of reports){
      total.audio_usd+=bill.audio_usd||0;
      if(bill.partial_audio)total.partial_audio=true;
      total.llm_usd+=bill.llm_usd;
      total.missing+=bill.missing+Number(bill.audio_usd==null);
    }
    const duration=rows.reduce((sum,m)=>sum+(m.costs?m.duration:0),0);
    if(reports.length)billValues(line(box,'div',''),total,duration);
    line(box,'p',localize('Priced meetings: ')+reports.length+localize(' of ')+rows.length+localize('. Older meetings without data are excluded.'));
    if(total.missing)line(box,'p',localize('The total excludes unpriced items.'));
    for(const {title,id,costs,duration} of rows){
      const item=line(box,'section','');
      line(item,'strong',title);
      line(item,'small',stamp(id));
      if(costs)billValues(line(item,'div',''),costs,duration);
      else line(item,'small',localize('No cost data'));
    }
  };
  period.onchange();openPanel('costPanel');
});

const probeStates={
  starting:[localize('Checking Teams…'),''],
  no_window:[localize('No visible Teams window'),localize('Open Teams for desktop and restore the meeting window.')],
  no_call:[localize('Teams is visible, but no meeting was found'),localize('Check that the meeting window and Leave button are visible.')],
  no_panel:[localize('Transcript panel not found'),localize('Choose “Show transcript” in the meeting window.')],
  empty:[localize('Panel visible · no speech'),localize('Wait for the first words to appear in the panel.')],
  unrecognized:[localize('Panel visible · no match'),localize('Could not identify a name and a turn. Check that both are visible in Teams.')],
  active:[localize('Panel visible · latest speaker'),''],
  stale:[localize('Panel visible · no new speech'),localize('Latest entries below. Waiting for new data.')],
  ambiguous:[localize('Multiple panels open'),localize('Leave the transcript visible in just one meeting.')],
  error:[localize('UI Automation read error'),localize('Check whether Teams is responding.')]
};
function showTest(data){
  const {status,rows=[],windows=0,age_ms=0,read_ms=0}=data;
  const [title,note]=probeStates[status]||probeStates.error;
  $('testStatus').textContent=title;
  $('testWindows').textContent=localize('Visible windows · ')+windows;
  $('testCard').classList.toggle('accent',status==='active');
  $('testName').textContent=status==='active'?rows.at(-1)?.name||'':note;
  $('testAge').textContent=(rows.length?localize('Last change ')+Math.floor(age_ms/1000)+localize(' s ago · '):'')+localize('Read ')+Math.floor(read_ms/1000)+localize(' s ago');
  const box=$('testRows');
  box.replaceChildren(...rows.slice().reverse().map(row=>{
    const item=document.createElement('div');
    const name=document.createElement('strong');
    name.textContent=row.name+(row.time?' · '+row.time:'');
    const text=document.createElement('p');text.textContent=row.text;
    item.append(name,text);
    return item;
  }));
  if(!rows.length) box.textContent=localize('Waiting for Teams data.');
  $('testMatch').textContent=!$('testPhrase').value.trim()?'':data.matched?localize('Match · ')+data.matched:localize('No reliable match · Others');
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
bindLanguage();
serial(initialize)
  .then(()=>{void invoke('startup_ready').catch(console.warn);})
  .catch(warn).finally(bindUpdates);
