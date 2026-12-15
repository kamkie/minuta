'use strict';

// Meeting state is local. Models propose changes against a numbered transcript snapshot.
// These functions have no DOM or provider dependencies, so recordings can be replayed.
const hintKinds=['reply','ask','clarify','revisit','challenge','suggest','remind'];
const textField=(v,n=600)=>typeof v==='string'?Array.from(v.trim()).slice(0,n).join(''):'';
const hintKey=text=>text.toLowerCase().replace(/[^\p{L}\p{N}]+/gu,' ').trim();
const listOf=v=>Array.isArray(v)?v:[];
function recentQuestions(text){
  return text.slice(-6000).split('\n').flatMap(line=>{
    const speech=line.slice(line.indexOf('·')+1);
    return speech.match(/[^.!?]+\?/g)||[];
  }).map(hintKey).filter(Boolean);
}
function restoreConversation(value){
  const m=value||{};
  return {
    purpose:textField(m.purpose),role:textField(m.role),focus:textField(m.focus),
    phase:m.phase||'discussion',cursor:m.cursor||null,
    dismissed:listOf(m.dismissed).filter(x=>typeof x==='string'),
    pins:listOf(m.pins).filter(x=>typeof x==='string'),
    removed:listOf(m.removed).filter(x=>typeof x==='string'),
    history:listOf(m.history).filter(x=>typeof x?.text==='string'),
    reviews:listOf(m.reviews).filter(x=>x?.id&&x?.evidence)
  };
}

function meetingTurns(text){
  const turns=[];
  for(const [index,raw] of text.split('\n').entries()){
    const match=/^\[(\d+:\d\d)\] (.+?) · (.+)$/.exec(raw.trimEnd());
    if(match)turns.push({index,time:match[1],speaker:match[2],text:match[3]});
  }
  return turns;
}

// Teams can rename every remote turn when participants change. Only the
// microphone channel, timestamp and words determine the analysis cursor.
function turnHash(t){
  let hash=2166136261;
  const s=t.time+(t.speaker==='Ja'?' mic ':' remote ')+t.text;
  for(let j=0;j<s.length;j++)hash=Math.imul(hash^s.charCodeAt(j),16777619);
  return hash;
}
function turnBatch(turns,cursor){
  const prefix=listOf(cursor);
  let start=0;
  while(start<turns.length && start<prefix.length && turnHash(turns[start])===prefix[start])start++;
  if(start>=turns.length)return null;
  let end=start,size=0;
  const next=prefix.slice(0,start);
  while(end<turns.length && size<8000){
    next.push(turnHash(turns[end]));
    size+=turns[end++].text.length+32;
  }
  return {start,end,firstNew:turns[start].index,turns:turns.slice(Math.max(0,start-3),end),cursor:next};
}
function readAnalysis(raw){
  const start=raw.indexOf('{'),end=raw.lastIndexOf('}');
  if(start<0||end<=start)return null;
  let result;
  try{result=JSON.parse(raw.slice(start,end+1));}catch{return null;}
  result.phase=textField(result.phase).toLowerCase();
  if(!['discussion','tangent','listening','waiting','return'].includes(result?.phase) || !Array.isArray(result.changes))return null;
  return result;
}
function evidenceAt(batch,index,quote){
  const turn=batch.turns.find(t=>t.index===index);
  if(!turn || !hintKey(quote) || !turn.text.includes(quote))return null;
  return {index:turn.index,time:turn.time,speaker:turn.speaker,quote};
}
// Refresh display attribution without changing what was answered. If words
// were corrected, drop invalid automatic evidence and preserve a manual status.
function reconcileEvidence(items,turns){
  function refresh(e){
    if(!e)return e;
    const matches=t=>t && t.time===e.time && (t.speaker==='Ja')===(e.speaker==='Ja') && t.text.includes(e.quote);
    const turn=matches(turns[e.index])?turns[e.index]:turns.find(matches);
    if(!turn)return null;
    return e.index===turn.index&&e.speaker===turn.speaker?e:{...e,index:turn.index,speaker:turn.speaker};
  }
  return items.map(t=>{
    const evidence=refresh(t.evidence),asked=refresh(t.asked),question=refresh(t.question);
    if(evidence===t.evidence && asked===t.asked && question===t.question)return t;
    if(evidence===null||asked===null||question===null){
      return {id:t.id,title:t.title,intent:t.intent,question:question||undefined,
        status:t.manual?t.status:'open',manual:t.manual};
    }
    return {...t,evidence,asked,question};
  });
}
function topicFromTitle(title){
  return {id:crypto.randomUUID(),title,status:'open'};
}
function mergeAnalysis(memory,items,before,batch,analysis,goal){
  const state={...memory,phase:analysis.phase,cursor:batch.cursor,
    purpose:textField(analysis.purpose)||memory.purpose,role:textField(analysis.role)||memory.role,
    focus:textField(analysis.focus)||memory.focus};
  const topics=items.slice();
  const reviews=new Map(memory.reviews.map(r=>[r.id,r]));
  const quiet=['listening','tangent'].includes(state.phase);
  if(quiet)return {memory:state,topics};
  const firstNew=batch.firstNew;
  for(const c of analysis.changes){
    if(!['open','partial','answered','negative','deferred'].includes(c?.state))continue;
    const title=textField(c.title,180),key=hintKey(title);
    const old=before.find(t=>t.id===c.id)||before.find(t=>key && hintKey(t.title)===key);
    // Compare identity, so a manual edit made during analysis wins.
    if(old && (!topics.includes(old)||old.status!=='open'))continue;
    const quote=textField(c.quote);
    const evidence=evidenceAt(batch,c.turn,quote);
    if(!evidence || evidence.index<firstNew)continue;
    const q=batch.turns.find(t=>t.index===c.asked);
    const asked=q && q.index<=evidence.index?{index:q.index,time:q.time,speaker:q.speaker,quote:q.text}:old?.asked;
    const question=old?.question||old?.asked||asked;
    const intent=old?.intent||textField(c.intent);
    const gaps=listOf(c.gaps).map(g=>textField(g,240)).filter(Boolean);
    const known=textField(c.known);
    const resolved=['answered','negative','deferred'].includes(c.state);
    if(!old){
      if(!key||!intent||memory.removed.includes(key)||topics.some(t=>hintKey(t.title)===key))continue;
      if(!goal && asked?.speaker!=='Ja' && evidence.speaker!=='Ja')continue;
    }
    if(!resolved && !gaps.length)continue;
    const prior=old||topicFromTitle(title);
    const updated={...prior,manual:false,intent,question,asked,evidence,quote,known:known||prior.known,
      gaps,detail:gaps.join(' · ')||known,progress:c.state};
    // An answer and its original question are different events. A proposal is
    // neither. The independent hint pass must verify relevance and completeness.
    const remote=!old && asked?.speaker!=='Ja' && evidence.speaker!=='Ja';
    if(resolved || remote){
      if(resolved && (!known || gaps.length || evidence.speaker.endsWith(' (?)')))continue;
      if(c.state!=='deferred' && resolved && asked && asked.index===evidence.index && asked.time===evidence.time && asked.quote.includes('?'))continue;
      const status=!resolved?'open':c.state==='deferred'?'deferred':'covered';
      const candidate={...updated,status};
      const duplicate=[...reviews.values()].find(r=>hintKey(r.title)===key);
      if(duplicate)reviews.delete(duplicate.id);
      reviews.set(candidate.id,candidate);
      // Preserve a newly asked question even if the answer fails verification.
      if(!old && !remote && asked && resolved)topics.push({...prior,intent,question,asked,detail:intent});
    }else{
      reviews.delete(prior.id);
      if(old)topics[topics.indexOf(old)]=updated;
      else topics.push(updated);
    }
  }
  state.reviews=[...reviews.values()];
  return {memory:state,topics};
}

// Each complete JSON line is independently streamable, including the first reply.
function hintRecords(raw,streaming=false){
  const rows=raw.split(/\r?\n/);
  if(streaming && !raw.endsWith('\n') && !raw.trimEnd().endsWith('}'))rows.pop();
  const hints=[],checks=[];
  let valid=false;
  for(const line of rows){
    let r;
    try{r=JSON.parse(line);}catch{continue;}
    if(Array.isArray(r?.checks)){
      checks.push(...r.checks);
      valid=true;
    }
    if(hintKinds.includes(r?.kind)&&textField(r.text)){
      hints.push({kind:r.kind,id:textField(r.topic,100),text:textField(r.text),why:textField(r.why)});
      valid=true;
    }
  }
  return {hints,checks,valid};
}

function reviewChanges(memory,items,before,checks){
  const topics=items.slice();
  for(const candidate of memory.reviews){
    const check=checks.find(c=>c?.id===candidate.id);
    if(!check || check.relevant!==true)continue;
    const prior=before.find(t=>t.id===candidate.id);
    if(prior && (!topics.includes(prior)||prior.status!=='open'))continue;
    if(!prior && (memory.removed.includes(hintKey(candidate.title))||
      topics.some(t=>hintKey(t.title)===hintKey(candidate.title))))continue;
    const quote=textField(check.proof);
    if(!hintKey(quote)||!candidate.quote.includes(quote))continue;
    if(candidate.status!=='open' && (check.complete!==true || !textField(check.reason)))continue;
    if(prior)topics[topics.indexOf(prior)]=candidate;
    else topics.push(candidate);
  }
  return topics;
}
function rankHints(proposals,items,memory,previous,echoes,priority){
  const open=new Set(items.filter(t=>t.status==='open').map(t=>t.id));
  const blocked=new Set([...memory.dismissed,...echoes]);
  const order=new Map(previous.map((h,i)=>[h.id||h.kind,i]));
  const seen=new Set(),hints=[];
  const silent=['listening','tangent','waiting'].includes(memory.phase);
  for(const h of proposals){
    const key=hintKey(h.text),subject=h.id||h.kind;
    if(!key || blocked.has(key)||seen.has(subject))continue;
    if(h.id && !open.has(h.id))continue;
    if(silent && !(priority && h.id===priority))continue;
    if(!h.id && !['reply','suggest','challenge','remind'].includes(h.kind))continue;
    seen.add(subject);blocked.add(key);hints.push(h);
  }
  // A pin follows its subject across rewordings. Retain the last wording only
  // while its evidence is unchanged and the current conversation still allows it.
  for(const h of previous){
    if(!h.id||!memory.pins.includes(h.id)||seen.has(h.id)||blocked.has(hintKey(h.text)))continue;
    if(silent||!open.has(h.id)||h.evidence!==items.find(t=>t.id===h.id)?.evidence)continue;
    hints.push(h);
  }
  const score=h=>h.id&&h.id===priority?-3:h.id&&memory.pins.includes(h.id)?-2:h.kind==='reply'?-1:order.get(h.id||h.kind)??Infinity;
  return hints.sort((a,b)=>score(a)-score(b)).map(h=>({...h,evidence:items.find(t=>t.id===h.id)?.evidence}));
}

// Run the same reducer in Node replay tests and in the webview.
if(typeof module!=='undefined')module.exports={
  restoreConversation,meetingTurns,turnBatch,mergeAnalysis,reviewChanges,
  reconcileEvidence,readAnalysis,hintRecords,rankHints,hintKey,recentQuestions
};
