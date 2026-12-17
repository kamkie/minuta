'use strict';

const kindLabels={
  reply:localize('Reply'),ask:localize('Ask'),clarify:localize('Clarify'),revisit:localize('Revisit'),
  challenge:localize('Challenge'),suggest:localize('Suggest'),remind:localize('Remind')
};
let analysisMisses=0,retryAnalysisAt=0;
let urgentHint=false,suggestions=[],showReason=false,undoDismiss=null,priority='',lastAnalysis=0;
let hintPreview='',previewSince=null,usedPreview='',longPreview=false,emptyHint='';
let requestedPhase=null;
let streamed=[],reading=null,heldMs=0,stoppingHints=false;
const hintTimeNow=()=> (reading?.at??elapsed)-heldMs;
function pauseHints(){
  if(reading||!recording||locked||stoppingHints||!$('hint').querySelector('.hintTimer'))return;
  reading={at:elapsed,addressed:new Set(),publish:null};
  $('advice').classList.add('reading');
  $('hintNext').textContent=localize('Paused');
}
function resumeHints(){
  if(!reading)return;
  heldMs+=Math.max(0,elapsed-reading.at);
  const {addressed,publish}=reading;
  reading=null;
  $('advice').classList.remove('reading');
  $('hintNext').textContent='';
  if(addressed.size)suggestions=suggestions.filter(h=>!addressed.has(h));
  if(publish)publish();
  else if(addressed.size)renderHints();
}
function stopHints(){
  stoppingHints=true;
  resumeHints();
}
function tickHints(){
  if(reading)return;
  const now=hintTimeNow();
  const alive=h=>now-h.started<h.ttl_s*1000;
  const active=suggestions.filter(alive),drafts=streamed.filter(alive);
  if(active.length!==suggestions.length||drafts.length!==streamed.length){
    suggestions=active;
    streamed=drafts;
    renderHints();
  }
  for(const timer of $('hint').querySelectorAll('.hintTimer')){
    const remaining=Math.max(0,Math.ceil((timer.expires-now)/1000));
    if(timer.seconds===remaining)continue;
    timer.seconds=remaining;
    timer.lastElementChild.textContent=remaining+' s';
    timer.firstElementChild.value=remaining;
  }
}
function addHistory(items){
  memory.history=[...memory.history,...items.map(({started,...h})=>({...h,at:elapsed}))];
}
function showHintHistory(){
  const panel=$('hintArchive'),search=$('hintSearch'),list=$('pastHints');
  function draw(){
    const query=search.value.toLocaleLowerCase().trim();
    list.replaceChildren();
    for(const h of memory.history.slice().reverse()){
      if(!(h.text+' '+(h.why||'')).toLocaleLowerCase().includes(query))continue;
      const row=make(list,'article');
      make(row,'small','',[Number.isFinite(h.at)?clock(h.at):'',kindLabels[h.kind]].filter(Boolean).join(' · '));
      make(row,'div','',h.text);
      if(h.why)make(row,'p','',h.why);
    }
    if(!list.childElementCount)make(list,'p','empty',localize(query?'No matching hints.':'No hints yet.'));
    list.scrollTop=0;
  }
  search.value='';
  search.oninput=draw;
  draw();
  panel.showModal();
  search.focus();
}
function trackHintPreview(text){
  hintPreview=text.trim();
  if(!hintPreview){
    if(longPreview && !suggestions.length && !memory.pins.length)renderHints();
    previewSince=null;usedPreview='';longPreview=false;
    return;
  }
  previewSince??=elapsed;
  if(!longPreview && elapsed-previewSince>=15000){
    longPreview=true;
    logEvent('long_preview',{partial_ms:elapsed-previewSince,partial_chars:hintPreview.length});
    if(isOn('analysis')&&!suggestions.length&&!memory.pins.length)renderHints();
  }
}
function hintPreviewReady(manual){
  return !!hintPreview && (manual || (isOn('listenHints') && !quietMoment() && longPreview && hintPreview!==usedPreview));
}
function quietMoment(){
  return memory.phase==='waiting'||memory.phase==='tangent'||(memory.phase==='listening'&&!isOn('listenHints'));
}
function hintPlaceholder(){
  if(longPreview&&hintPreview&&!isOn('listenHints'))return localize('The speaker is still talking. Select “Get hint” to use the live caption.');
  if(emptyHint)return emptyHint;
  if(memory.phase==='waiting')return localize('Waiting for the answer. Select “Get hint” to ask now.');
  if(memory.phase==='tangent')return localize('The subject changed. Select “Get hint” for a suggestion.');
  if(memory.phase==='listening'&&!isOn('listenHints'))return localize('Listening. Select “Get hint” for a follow-up.');
  return localize('Nothing to add right now.');
}
function resetHints(){
  if(reading)reading.publish=null;
  resumeHints();
  stoppingHints=false;
  streamed=[];heldMs=0;
  $('hintArchive').close();
  requestedPhase=null;
  analysisMisses=retryAnalysisAt=0;
  hintPreview=usedPreview=emptyHint='';previewSince=null;longPreview=false;
  suggestions=[];undoDismiss=null;priority='';showReason=false;lastAnalysis=0;urgentHint=false;
  $('undoHint').hidden=$('reason').hidden=true;
  $('hintsTitle').textContent=localize('Hints');
  $('hintNow').textContent=localize('Get hint');
}
function clearHintDisplay(){
  if(reading)reading.publish=null;
  streamed=[];
  requestedPhase=null;
  if(suggestions.length)logEvent('hint_cleared',{phase:memory.phase,shown:suggestions.length});
  emptyHint='';
  suggestions=[];priority='';undoDismiss=null;
  renderHints();
}
function syncHintSubjects(){
  const open=new Set(topics.filter(t=>t.status==='open').map(t=>t.id));
  if(!open.has(priority))priority='';
  suggestions=distinctHints(suggestions.filter(h=>!h.id||open.has(h.id)),memory.pins);
  streamed=distinctHints(streamed.filter(h=>!h.id||open.has(h.id)),[...memory.pins,...suggestions]);
  renderHints();
}
function renderHints(){
  if(!suggestions.length)requestedPhase=null;
  const list=$('hint'),scroll=list.scrollTop;
  const visible=[...memory.pins,...suggestions,...streamed];
  $('hintsTitle').textContent=localize('Hints')+(visible.length?' · '+visible.length:'');
  $('hintNow').textContent=suggestions.length?localize('New wording'):localize('Get hint');
  $('reason').hidden=!visible.length;
  $('reason').ariaPressed=String(showReason);
  $('reason').textContent=showReason?localize('Hide context'):localize('Why?');
  $('undoHint').hidden=!undoDismiss;
  $('undoHint').textContent=undoDismiss?.unpin?localize('Undo'):localize('Undo dismiss');
  list.classList.toggle('placeholder',!visible.length);
  if(!visible.length){
    list.textContent=hintPlaceholder();
    resumeHints();
    return;
  }
  // Reuse unchanged rows so new suggestions preserve focus and reading position.
  const keep=new Set();
  for(const [index,h] of visible.entries()){
    const topic=topics.find(t=>t.id===h.id),pinned=index<memory.pins.length;
    const signature=JSON.stringify([h,showReason,pinned,selectedTopic===h.id,topic?.title]);
    let row=Array.from(list.children).find(n=>n.signature===signature);
    if(!row){
      row=make(list,'div','idea'+(topic&&selectedTopic===h.id?' chosen':''));
      row.signature=signature;
      const say=control(row,'say','','',()=>{
        if(topic)selectTopic(h.id,true);
        else{showReason=!showReason;renderHints();}
      });
      if(topic)say.title=localize('Show topic · ')+topic.title;
      const tag=make(say,'span','kind '+h.kind,kindLabels[h.kind]);
      tag.prepend(hintIcon(h.kind));
      const words=make(say,'span','',h.text);
      if(showReason)make(words,'span','why',h.why||topic?.detail||localize('Current exchange'));
      if(!pinned){
        const timer=make(words,'span','hintTimer '+h.importance);
        timer.setAttribute('aria-hidden','true');
        timer.expires=h.started+h.ttl_s*1000;
        const progress=make(timer,'progress');
        progress.max=h.ttl_s;
        const left=Math.max(0,Math.ceil((timer.expires-hintTimeNow())/1000));
        progress.value=left;
        make(timer,'span','',left+' s');
        if(h.importance==='high')make(tag,'span','importance',localize('High priority'));
      }
      const pin=control(row,'icon','',(pinned?localize('Unpin · '):localize('Pin · '))+h.text,()=>{
        if(pinned){
          if(topics.some(t=>t.id===h.id&&t.status==='open'))suggestions=[{...h,...hintLifetime(h),started:hintTimeNow()},...suggestions];
          else undoDismiss={hint:h,pinned,index:memory.pins.findIndex(p=>p.text===h.text),unpin:true};
          memory.pins=memory.pins.filter(p=>p.text!==h.text);
          syncHintSubjects();saveTopics(false);
          return;
        }
        let id=h.id;
        if(!id){
          // Pinning a standalone reply is an explicit follow-up, not a spoken question.
          const item=topics.find(t=>t.status==='open'&&hintKey(t.title)===hintKey(h.text))||
            {...topicFromTitle(textField(h.text,180)),intent:h.why};
          if(!topics.includes(item))topics.push(item);
          id=item.id;
        }
        const pin=readHint(h,id);
        memory.pins=[...memory.pins,pin];
        // A streamed row may be pinned before final suggestions enter history.
        if(streamed.includes(h)){
          addHistory([pin]);
        }
        if(undoDismiss?.pinned&&!distinctHints([undoDismiss.hint],[pin]).length)undoDismiss=null;
        suggestions=suggestions.filter(s=>s.text!==h.text);
        streamed=streamed.filter(s=>s.text!==h.text);
        renderHints();saveTopics(!topic);
      },'pin');
      pin.ariaPressed=String(!!pinned);
      control(row,'icon','',localize('Dismiss · ')+h.text,()=>{
        const group=pinned?memory.pins:[...suggestions,...streamed];
        undoDismiss={hint:h,pinned,index:group.findIndex(item=>item.text===h.text)};
        memory.dismissed=[...memory.dismissed,hintKey(h.text)];
        if(pinned)memory.pins=memory.pins.filter(p=>p.text!==h.text);
        else{
          if(streamed.includes(h))addHistory([h]);
          suggestions=suggestions.filter(s=>s.text!==h.text);
          streamed=streamed.filter(s=>s.text!==h.text);
        }
        renderHints();saveTopics(false);
      },'close');
    }
    if(list.children[index]!==row)list.insertBefore(row,list.children[index]||null);
    keep.add(row);
  }
  for(const n of Array.from(list.childNodes))if(!keep.has(n))n.remove();
  list.scrollTop=scroll;
  if(!suggestions.length&&!streamed.length)resumeHints();
}
function bindHints(){
  const list=$('hint');
  // Layout changes can move a row under a stationary cursor after a click.
  list.onpointermove=e=>{if(e.pointerType==='mouse')pauseHints();};
  list.onpointerleave=list.onpointercancel=resumeHints;
  window.addEventListener('blur',resumeHints);
  $('hintHistory').onclick=$('savedHintHistory').onclick=showHintHistory;
  $('closeHintArchive').onclick=()=>$('hintArchive').close();
  $('hintArchive').onkeydown=e=>{
    if(e.key==='Escape'){e.preventDefault();$('hintArchive').close();}
  };
  $('listenHints').addEventListener('click',()=>{
    if(!recording)return;
    if(memory.phase==='listening'&&!isOn('listenHints')&&!requestedPhase)clearHintDisplay();
    if(memory.phase==='listening'&&isOn('listenHints'))seen.hint=-1;
    if(!suggestions.length && !memory.pins.length)renderHints();
  });
  $('reason').onclick=()=>{showReason=!showReason;renderHints();};
  $('undoHint').onclick=()=>{
    if(!undoDismiss)return;
    const {hint,index,pinned,unpin}=undoDismiss;
    if(!unpin)memory.dismissed=memory.dismissed.filter(d=>d!==hintKey(hint.text));
    if(pinned)memory.pins=memory.pins.toSpliced(index,0,hint);
    else suggestions.splice(index,0,{...hint,started:hintTimeNow()});
    undoDismiss=null;syncHintSubjects();saveTopics(false);
  };
  $('collapseNotes').onclick=()=>{
    const folded=$('summary').hidden=!$('summary').hidden;
    $('summary').closest('.right').classList.toggle('folded',folded);
    $('collapseNotes').textContent=folded?localize('Expand'):localize('Collapse');
    $('collapseNotes').ariaExpanded=String(!folded);
  };
}

function sharedContext(){
  const {role,purpose,focus,phase}=memory;
  return {goal:meetingGoal(),topics:topics.slice(),context:{role,purpose,focus,phase}};
}
class InvalidAnalysis extends Error {}
function hintFailure(error,manual=false){
  if(error instanceof InvalidAnalysis && analysisMisses<3 && recording && +$('hintTime').value){
    // One rejected promise can have both a prefetch and a foreground caller.
    // Count at the decoder, and leave the cursor on the first unprocessed turn.
    seen.hint=seen.memory=-1;
    retryAnalysisAt=performance.now()+5000*analysisMisses;
    if(manual)warn(error.message);
    return;
  }
  failed.add('hint');
  warn(String(error)+localize(' Check your settings, then retry manually.'));
}
async function recordSample(id,mode,model,wait,first,total){
  try{
    await invoke('record_timing',{id,mode,model,sample:{wait_ms:wait,first_ms:first,total_ms:total}});
  }catch(e){warn(localize('Could not save response time. ')+e);}
}

// Analysis advances its own cursor. It can run between hint requests or finish
// the last pending turns before final notes. No provider work on an empty delta.
async function analyzeTurns(id,version,turns,wait){
  if(!turns.length)return;
  const initial=turnBatch(turns,memory.cursor);
  const refreshed=reconcileEvidence(topics,turns);
  const reviews=reconcileEvidence(memory.reviews,turns).filter(t=>t.evidence);
  const edited=(initial?.start??turns.length)<listOf(memory.cursor).length;
  if(edited||refreshed.some((t,i)=>t!==topics[i])||reviews.length!==memory.reviews.length||
     reviews.some((t,i)=>t!==memory.reviews[i])){
    topics=refreshed;
    memory.reviews=reviews;
    if(edited){
      memory.cursor=memory.cursor.slice(0,initial?.start??turns.length);
      clearHintDisplay();
    }
    saveTopics();
  }
  for(let batch=initial;batch;batch=turnBatch(turns,memory.cursor)){
    if(active!==id||goalRevision!==version)return;
    const extra=sharedContext();
    extra.first_new=batch.firstNew;
    extra.turns=batch.turns;
    const standalone=suggestions.filter(h=>!h.id&&!reading?.addressed.has(h));
    extra.active_hints=standalone.map(({text,intent},index)=>({index,text,intent}));
    extra.requirements=requirementsFor('',batch.turns.map(t=>t.text).join(' '));
    const model=$('memoryModel').value,start=performance.now();
    const request={mode:'memory',account:$('account').value,model,previous:summary,question:'',prompt:'',extra};
    logEvent('analysis_started',{provider:provider(model),turns:batch.end-batch.start},id);
    const reply=await invoke('assist',{id,request,onDelta:new window.__TAURI__.core.Channel()}).catch(error=>{
      logEvent('analysis_failed',{duration_ms:Math.round(performance.now()-start)},id);
      throw error;
    });
    const ms=Math.round(performance.now()-start);
    await recordSample(id,'memory',model,wait,ms,ms);
    if(active!==id||goalRevision!==version)return;
    const result=readAnalysis(reply.text);
    if(!result){
      analysisMisses++;
      logEvent('analysis_invalid',{attempt:analysisMisses,duration_ms:ms},id);
      throw new InvalidAnalysis(localize('Could not read conversation analysis.'));
    }
    analysisMisses=retryAnalysisAt=0;
    const addressed=addressedHints(standalone,batch,result.addressed);
    const merged=mergeAnalysis(memory,topics,extra.topics,batch,result,extra.goal);
    topics=merged.topics;
    memory=merged.memory;
    logEvent('analysis_finished',{phase:memory.phase,duration_ms:ms,changes:result.changes.length,topics:topics.length,reviews:memory.reviews.length},id);
    if(memory.phase!==requestedPhase)requestedPhase=null;
    if(reading){
      for(const h of addressed)reading.addressed.add(h);
    }else if(addressed.size){
      suggestions=suggestions.filter(h=>!addressed.has(h));
      renderHints();
    }
    if(memory.phase==='return'&&!pending.has('hint'))urgentHint=true;
    saveTopics();
  }
}
function analyzeNewTurns(wait){
  if(pending.has('memory'))return pending.get('memory');
  const id=active,version=goalRevision;
  lastAnalysis=performance.now();
  const work=analyzeTurns(id,version,meetingTurns(transcript),wait).finally(()=>pending.delete('memory'));
  pending.set('memory',work);
  return work;
}
function prefetchMemory(){
  if(!+$('hintTime').value || paused || failed.has('hint') || pending.has('hint') || pending.has('memory'))return;
  if(seen.memory===revision || performance.now()<retryAnalysisAt || performance.now()-lastAnalysis<5000)return;
  seen.memory=revision;
  analyzeNewTurns(Math.max(0,elapsed-(waitingSince.hint??elapsed))).catch(hintFailure);
}

function hintInput(reword){
  const extra=sharedContext();
  extra.recent_hints=memory.history.slice(-12).map(h=>
    textField(h.text,480)+(h.intent?' ['+textField(h.intent,120)+']':''));
  extra.requirements=requirementsFor('',transcript);
  extra.guidance={
    priority,pinned:memory.pins,dismissed:memory.dismissed.slice(-20),
    reviews:memory.reviews,reword,current:suggestions.map(({started,...h},index)=>({
      ...h,index,remaining_s:Math.ceil(h.ttl_s-(hintTimeNow()-started)/1000)
    }))
  };
  if(isOn('useQA')&&lastQA)extra.last_qa=lastQA;
  return extra;
}

async function generateHints(id,version,wait,reword,finishing){
  const stale=()=>id!==active||version!==goalRevision;
  if(pending.has('memory'))await pending.get('memory');
  if(stale())return;
  seen.memory=revision;
  await analyzeNewTurns(wait);
  if(stale())return;
  const manual=wait===null&&!finishing;
  if(!finishing&&(stoppingHints||!recording))return;
  if(!manual&&!finishing&&reading){
    seen.hint=-1;
    return;
  }
  const requested=manual&&!priority;
  const listening=!finishing&&!priority&&isOn('listenHints')&&
    (memory.phase==='listening'||hintPreviewReady(false));
  const invited=requested||listening;
  const quiet=quietMoment()&&!requested;
  // Evidence checks can run while the user is reading an explicit suggestion.
  const keepManual=quiet&&requestedPhase&&!manual&&!finishing;
  const state={manual,finishing,priority:!!priority,phase:memory.phase,listening_enabled:isOn('listenHints')};
  if((finishing || (quiet&&!priority))&&!memory.reviews.length){
    logEvent('hint_skipped',{...state,reason:finishing?'finishing':'quiet'},id);
    usedPreview=hintPreview;
    failed.delete('hint');
    return;
  }
  const extra=hintInput(reword),prior=suggestions.slice();
  const forced=priority;
  extra.guidance.requested=requested;
  extra.guidance.while_listening=listening;
  if(!finishing && hintPreviewReady(manual)){
    extra.guidance.interim=Array.from(hintPreview).slice(-2000).join('');
    usedPreview=hintPreview;
  }
  const echoes=recentQuestions(transcript+'\n'+(extra.guidance.interim||''));
  if(extra.last_qa)echoes.push(lastQA.split('\n')[0].slice(localize('Question: ').length));
  const model=$('brain').value,channel=new window.__TAURI__.core.Channel();
  const request={mode:'hint',account:$('account').value,model,prompt:$('hintPrompt').value,
    previous:summary,question:'',extra};
  const start=performance.now(),duration=()=>Math.round(performance.now()-start);
  logEvent('hint_started',{...state,provider:provider(model),partial_chars:extra.guidance.interim?.length||0,reviews:memory.reviews.length},id);
  let stream='',first=null,finished=false;
  channel.onmessage=part=>{
    if(finished||stale()||finishing||keepManual||!recording)return;
    stream+=part;
    if(reading)return;
    const preview=rankHints(hintRecords(stream,true).hints,topics,memory,prior,echoes,forced,reword,{invited})
      .filter(h=>h.update==null&&!hintTarget(h,prior));
    if(!preview.length)return;
    if(first===null){
      first=duration();$('hintNow').classList.remove('busy');
      logEvent('hint_preview',{duration_ms:first,shown:preview.length},id);
    }
    if(!undoDismiss?.pinned)undoDismiss=null;
    streamed=preview.map(h=>streamed.find(s=>s.text===h.text)||{...h,...hintLifetime(h),started:hintTimeNow()});
    renderHints();
  };
  try{
    const reply=await invoke('assist',{id,request,onDelta:channel});
    finished=true;
    const total=duration(),records=hintRecords(reply.text);
    const sample=recordSample(id,'hint',model,wait,first??total,total);
    if(!stale()&&records.valid){
      topics=reviewChanges(memory,topics,extra.topics,records.checks);
      memory.reviews=[];
      lastTotal.hint=total;
      // Only presentation waits for the reader. Complete the request and
      // save topic evidence immediately so later turns can still be analyzed.
      const publish=()=>{
        if(stale())return;
        if(!undoDismiss?.pinned)undoDismiss=null;
        const counts={};
        let shown=0;
        if(!keepManual&&!finishing&&recording&&!stoppingHints){
          const fresh=rankHints(records.hints,topics,memory,prior,echoes,forced,reword,{invited,counts,refresh:true});
          const merged=mergeHints(suggestions,prior,fresh,hintTimeNow());
          suggestions=merged.next;
          shown=merged.shown;
          if(merged.added.length)addHistory(merged.added);
          requestedPhase=requested&&suggestions.length?memory.phase:null;
        }
        streamed=[];
        const kind=finishing||shown?'hint_finished':records.hints.length?'hint_filtered':'hint_empty';
        logEvent(kind,{...state,...counts,proposed:records.hints.length,checks:records.checks.length,shown,pinned:memory.pins.length,duration_ms:total},id);
        emptyHint=kind==='hint_filtered'&&!quiet?localize('No new suggestions after checking earlier hints and topics.'):'';
        syncHintSubjects();
        saveTopics();
      };
      if(reading&&!finishing){
        reading.publish=publish;
        saveTopics();
      }else publish();
    }else logEvent(stale()?'hint_stale':'hint_invalid',{duration_ms:total},id);
    await sample;
    if(!records.valid)throw Error(localize('Could not read hints.'));
    failed.delete('hint');
  }catch(e){
    if(!finished)logEvent('hint_failed',{duration_ms:duration()},id);
    throw e;
  }finally{
    finished=true;
    if(streamed.length && !reading?.publish){
      const discard=()=>{streamed=[];syncHintSubjects();};
      if(reading)reading.publish=discard;
      else discard();
    }
  }
}
function requestHints(wait,finishing=false){
  if(pending.has('hint'))return pending.get('hint');
  if(wait===null)resumeHints();
  const id=active,version=goalRevision;
  started.hint=performance.now();
  $('hintNow').classList.add('busy');
  $('hintNow').disabled=true;
  const reword=wait===null && suggestions.length>0 && !priority && !finishing;
  urgentHint=false;
  const manual=wait===null&&!finishing;
  const work=generateHints(id,version,wait,reword,finishing).catch(error=>hintFailure(error,manual)).finally(()=>{
    $('hintNow').classList.remove('busy');
    $('hintNow').disabled=false;
    delete started.hint;
    pending.delete('hint');
    if(version===goalRevision)priority='';
  });
  pending.set('hint',work);
  return work;
}
async function bringBack(item){
  if(!recording||locked)return;
  const id=active;
  if(pending.has('hint'))await pending.get('hint');
  if(!recording||locked||active!==id||!topics.some(t=>t.id===item.id&&t.status==='open'))return;
  priority=item.id;
  if(document.body.classList.contains('hideHint'))$('toolHint').click();
  return update('hint',true);
}
