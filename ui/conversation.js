'use strict';

// Meeting state is local. Models propose changes against a numbered transcript snapshot.
// These functions have no DOM or provider dependencies, so recordings can be replayed.
const hintKinds=['reply','ask','clarify','revisit','challenge','suggest','remind'];
const textField=(v,n=600)=>typeof v==='string'?Array.from(v.trim()).slice(0,n).join(''):'';
const hintKey=text=>text.toLowerCase().replace(/[^\p{L}\p{N}]+/gu,' ').trim();
const listOf=v=>Array.isArray(v)?v:[];
// Compare the action or question, not the broader topic. Older responses and
// transcript echoes have only text, so always check the wording as well.
function distinctHints(proposals,blocked){
  const words=new Set(),intents=new Set();
  function add(h){
    const text=hintKey(typeof h==='string'?h:h.text).replace(/^(?:(?:can|could|would) you (?:please )?|please |proszę )/,'');
    const intent=hintKey(textField(h.intent,120));
    const fresh=text && !words.has(text) && !(intent && intents.has(intent));
    words.add(text);
    if(intent)intents.add(intent);
    return fresh;
  }
  blocked.forEach(add);
  return proposals.filter(add);
}
function recentQuestions(text){
  return text.slice(-6000).split('\n').flatMap(line=>{
    const speech=line.slice(line.indexOf('·')+1);
    return speech.match(/[^.!?]+\?/g)||[];
  }).map(hintKey).filter(Boolean);
}
function restoreConversation(value,topics=[]){
  const m=value||{};
  const history=listOf(m.history).filter(x=>typeof x?.text==='string');
  const dismissed=listOf(m.dismissed).filter(x=>typeof x==='string');
  // Old archives saved only topic IDs. Standalone hints got their topic
  // after entering history, with the first 180 characters as its title.
  function legacyPin(id){
    const linked=history.findLast(h=>h.id===id);
    if(linked)return linked;
    const title=topics.find(t=>t.id===id)?.title;
    if(!title)return null;
    const original=history.findLast(h=>!h.id&&hintKey(textField(h.text,180))===hintKey(title));
    return original?{...original,id}:{id,kind:'remind',text:title};
  }
  const pins=listOf(m.pins).map(p=>typeof p==='string'?legacyPin(p):p)
    .filter(h=>hintKinds.includes(h?.kind)&&textField(h.text))
    .map(h=>readHint(h,h.id));
  return {
    purpose:textField(m.purpose),role:textField(m.role),focus:textField(m.focus),
    phase:m.phase||'discussion',cursor:m.cursor||null,
    dismissed,pins:distinctHints(pins,dismissed),
    removed:listOf(m.removed).filter(x=>typeof x==='string'),
    history,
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
  const userSpoke=turns.some((t,i)=>i<end && t.speaker==='Ja');
  return {start,end,firstNew:turns[start].index,turns:turns.slice(Math.max(0,start-3),end),cursor:next,userSpoke};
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
  // With only computer audio, a previous presentation is weak evidence of the
  // listener's goal. Follow the current subject until the listener participates.
  if(state.phase==='listening'&&!goal&&!batch.userSpoke)state.purpose=state.focus;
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

function readHint(h,id){
  const hint={kind:h.kind,id:textField(id,100),text:textField(h.text),why:textField(h.why),intent:textField(h.intent,120)};
  if(h.importance!=null||h.ttl_s!=null)Object.assign(hint,hintLifetime(h));
  return hint;
}
// Priority bands keep a higher priority useful for longer, even for
// inconsistent model output. Legacy replies get two minutes.
function hintLifetime(h){
  const raw=typeof h.ttl_s==='string'&&h.ttl_s.trim()?Number(h.ttl_s):h.ttl_s;
  const seconds=Number.isFinite(raw)?Math.round(raw):null;
  const importance=['low','normal','high'].includes(h.importance)?h.importance:
    seconds===null?'normal':seconds<120?'low':seconds<180?'normal':'high';
  const [min,max]={low:[60,119],normal:[120,179],high:[180,600]}[importance];
  return {importance,ttl_s:Math.max(min,Math.min(max,seconds??min))};
}

function hintTarget(h,current){
  if(Number.isInteger(h.update))return current[h.update];
  const intent=hintKey(h.intent||'');
  return current.find(old=>hintKey(old.text)===hintKey(h.text)||
    (intent && hintKey(old.intent||'')===intent)) ||
    current.find(old=>h.id && old.id===h.id && (!intent||!old.intent));
}

// Keep the request's snapshot separate from the live list. A pin, dismissal
// or expiry during the request wins over a late replacement.
function mergeHints(current,snapshot,fresh,now){
  const next=current.slice(),added=[];
  let shown=0;
  for(const proposal of fresh){
    const target=hintTarget(proposal,snapshot);
    if((target&&!current.includes(target)) || (proposal.update!=null&&!target))continue;
    const hint={...proposal,...hintLifetime(proposal),started:now};
    delete hint.update;
    if(target){
      hint.id ||= target.id;
      hint.intent ||= target.intent;
      if(!proposal.importance && proposal.ttl_s==null)Object.assign(hint,hintLifetime(target));
    }
    const index=next.indexOf(target);
    if(target && index<0)continue;
    if(!distinctHints([hint],next.filter(h=>h!==target)).length)continue;
    if(index>=0)next[index]=hint;
    else next.push(hint);
    shown++;
    if(!target||target.text!==hint.text)added.push(hint);
  }
  return {next,added,shown};
}

function addressedHints(snapshot,batch,updates){
  const addressed=new Set();
  for(const update of listOf(updates)){
    const hint=Number.isInteger(update?.index)&&snapshot[update.index];
    if(hint && update.turn>=batch.firstNew && evidenceAt(batch,update.turn,textField(update.quote)))addressed.add(hint);
  }
  return addressed;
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
      const hint=readHint(r,r.topic);
      if(Number.isInteger(r.update))hint.update=r.update;
      hints.push(hint);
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
function rankHints(proposals,items,memory,previous,echoes,priority,reword=false,options={}){
  const open=new Set(items.filter(t=>t.status==='open').map(t=>t.id));
  const order=new Map(previous.map((h,i)=>[h.id||h.kind,i]));
  const silent=!options.invited&&['listening','tangent','waiting'].includes(memory.phase);
  const counts=options.counts;
  const reject=reason=>{if(counts)counts[reason]=(counts[reason]||0)+1;return false;};
  // Keep the full searchable archive. Only the recent window participates
  // in duplicate checks on every streamed line.
  const history=reword||priority?[]:memory.history.slice(-60);
  const recent=new Set(history.slice(-12).map(h=>hintKey(textField(h.intent,120))).filter(Boolean));
  const hints=proposals.filter(h=>{
    if(silent && !(priority && h.id===priority))return reject('quiet');
    const target=options.refresh&&hintTarget(h,previous);
    if(!target&&memory.phase!=='return'&&h.kind!=='revisit'&&recent.has(hintKey(textField(h.intent,120))))return reject('repeated');
    const topic=h.id||target?.id;
    const supported=topic?open.has(topic):target||['reply','suggest','challenge','remind'].includes(h.kind)||
      (options.invited&&['ask','clarify'].includes(h.kind));
    return supported||reject('inactive');
  });
  const score=h=>h.id&&h.id===priority?-2:h.kind==='reply'?-1:order.get(h.id||h.kind)??Infinity;
  const blocked=[...memory.pins,...memory.dismissed,...echoes,...history.filter(h=>
    !options.refresh||!previous.some(old=>old.text===h.text)).map(h=>h.text)];
  const shown=distinctHints(hints.sort((a,b)=>score(a)-score(b)),blocked);
  if(counts)counts.duplicates=hints.length-shown.length;
  return shown;
}

// Run the same reducer in Node replay tests and in the webview.
if(typeof module!=='undefined')module.exports={
  restoreConversation,meetingTurns,turnBatch,mergeAnalysis,reviewChanges,
  reconcileEvidence,readAnalysis,hintRecords,rankHints,hintKey,recentQuestions,
  hintLifetime,hintTarget,mergeHints,addressedHints
};
