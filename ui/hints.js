'use strict';

const kindLabels={
  reply:localize('Reply'),ask:localize('Ask'),clarify:localize('Clarify'),revisit:localize('Revisit'),
  challenge:localize('Challenge'),suggest:localize('Suggest'),remind:localize('Remind')
};
let analysisMisses=0,retryAnalysisAt=0;
let urgentHint=false,suggestions=[],showReason=false,undoDismiss=null,priority='',lastAnalysis=0;
let hintPreview='',previewSince=null,usedPreview='',longPreview=false,emptyHint='';
let requestedPhase=null;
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
  requestedPhase=null;
  analysisMisses=retryAnalysisAt=0;
  hintPreview=usedPreview=emptyHint='';previewSince=null;longPreview=false;
  suggestions=[];undoDismiss=null;priority='';showReason=false;lastAnalysis=0;urgentHint=false;
  $('undoHint').hidden=$('reason').hidden=true;
  $('hintsTitle').textContent=localize('Hints');
  $('hintNow').textContent=localize('Get hint');
}
function clearHintDisplay(){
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
  renderHints();
}
function renderHints(){
  if(!suggestions.length)requestedPhase=null;
  const list=$('hint'),scroll=list.scrollTop;
  const visible=[...memory.pins,...suggestions];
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
      const pin=control(row,'icon','',(pinned?localize('Unpin · '):localize('Pin · '))+h.text,()=>{
        if(pinned){
          if(topics.some(t=>t.id===h.id&&t.status==='open'))suggestions=[h,...suggestions];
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
        const pin={...h,id};
        memory.pins=[...memory.pins,pin];
        // A streamed row may be pinned before final suggestions enter history.
        if(!memory.history.some(item=>item.text===h.text)){
          memory.history=[...memory.history,{...pin,at:elapsed}].slice(-60);
        }
        if(undoDismiss?.pinned&&!distinctHints([undoDismiss.hint],[pin]).length)undoDismiss=null;
        suggestions=suggestions.filter(s=>s.text!==h.text);
        renderHints();saveTopics(!topic);
      },'pin');
      pin.ariaPressed=String(!!pinned);
      control(row,'icon','',localize('Dismiss · ')+h.text,()=>{
        const group=pinned?memory.pins:suggestions;
        undoDismiss={hint:h,pinned,index:group.findIndex(item=>item.text===h.text)};
        memory.dismissed=[...memory.dismissed,hintKey(h.text)];
        if(pinned)memory.pins=memory.pins.filter(p=>p.text!==h.text);
        else suggestions=suggestions.filter(s=>s.text!==h.text);
        renderHints();saveTopics(false);
      },'close');
    }
    if(list.children[index]!==row)list.insertBefore(row,list.children[index]||null);
    keep.add(row);
  }
  for(const n of Array.from(list.childNodes))if(!keep.has(n))n.remove();
  list.scrollTop=scroll;
}
function bindHints(){
  $('listenHints').addEventListener('click',()=>{
    if(!recording)return;
    if(memory.phase==='listening'&&isOn('listenHints'))seen.hint=-1;
    if(!suggestions.length && !memory.pins.length)renderHints();
  });
  $('reason').onclick=()=>{showReason=!showReason;renderHints();};
  $('undoHint').onclick=()=>{
    if(!undoDismiss)return;
    const {hint,index,pinned,unpin}=undoDismiss;
    if(!unpin)memory.dismissed=memory.dismissed.filter(d=>d!==hintKey(hint.text));
    if(pinned)memory.pins=memory.pins.toSpliced(index,0,hint);
    else suggestions.splice(index,0,hint);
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
    const merged=mergeAnalysis(memory,topics,extra.topics,batch,result,extra.goal);
    topics=merged.topics;
    memory=merged.memory;
    logEvent('analysis_finished',{phase:memory.phase,duration_ms:ms,changes:result.changes.length,topics:topics.length,reviews:memory.reviews.length},id);
    if(memory.phase!==requestedPhase)requestedPhase=null;
    if(quietMoment()&&!priority&&!requestedPhase)clearHintDisplay();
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
    reviews:memory.reviews,reword,current:suggestions.slice()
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
  const requested=manual&&!priority;
  const listening=!finishing&&!priority&&isOn('listenHints')&&
    (memory.phase==='listening'||hintPreviewReady(false));
  const invited=requested||listening;
  const quiet=quietMoment()&&!requested;
  const state={manual,finishing,priority:!!priority,phase:memory.phase,listening_enabled:isOn('listenHints')};
  if((finishing || (quiet&&!priority))&&!memory.reviews.length){
    logEvent('hint_skipped',{...state,reason:finishing?'finishing':'quiet'},id);
    if(quiet&&!requestedPhase)clearHintDisplay();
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
    if(finished||stale()||finishing)return;
    stream+=part;
    const preview=rankHints(hintRecords(stream,true).hints,topics,memory,prior,echoes,forced,reword,{invited});
    if(!preview.length)return;
    if(first===null){
      first=duration();$('hintNow').classList.remove('busy');
      logEvent('hint_preview',{duration_ms:first,shown:preview.length},id);
    }
    if(!undoDismiss?.pinned)undoDismiss=null;
    suggestions=preview;renderHints();
  };
  try{
    const reply=await invoke('assist',{id,request,onDelta:channel});
    finished=true;
    const total=duration(),records=hintRecords(reply.text);
    const sample=recordSample(id,'hint',model,wait,first??total,total);
    if(!stale()&&records.valid){
      topics=reviewChanges(memory,topics,extra.topics,records.checks);
      memory.reviews=[];
      if(!undoDismiss?.pinned)undoDismiss=null;
      const counts={};
      const fresh=finishing?[]:rankHints(records.hints,topics,memory,prior,echoes,forced,reword,{invited,counts});
      // Quiet automatic passes may still check evidence. Leave explicitly requested
      // wording visible in the same phase without adding it to history twice.
      if(!(quiet&&requestedPhase&&!manual&&!finishing)){
        suggestions=fresh;
        requestedPhase=requested&&fresh.length?memory.phase:null;
      }
      const kind=finishing||fresh.length?'hint_finished':records.hints.length?'hint_filtered':'hint_empty';
      logEvent(kind,{...state,...counts,proposed:records.hints.length,checks:records.checks.length,shown:fresh.length,pinned:memory.pins.length,duration_ms:total},id);
      emptyHint=kind==='hint_filtered'&&!quiet?localize('No new suggestions after checking earlier hints and topics.'):'';
      if(!finishing){
        memory.history=[...memory.history,...fresh.map(h=>({...h,at:elapsed}))].slice(-60);
      }
      lastTotal.hint=total;
      syncHintSubjects();
      saveTopics();
    }else logEvent(stale()?'hint_stale':'hint_invalid',{duration_ms:total},id);
    await sample;
    if(!records.valid)throw Error(localize('Could not read hints.'));
    failed.delete('hint');
  }catch(e){
    if(!finished)logEvent('hint_failed',{duration_ms:duration()},id);
    if(!stale()&&first!==null){
      suggestions=distinctHints(prior,[...memory.pins,...memory.dismissed]);
      syncHintSubjects();
    }
    throw e;
  }finally{finished=true;}
}
function requestHints(wait,finishing=false){
  if(pending.has('hint'))return pending.get('hint');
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
