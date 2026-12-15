'use strict';

const topicLabels={open:localize('Open'),covered:localize('Covered'),deferred:localize('Later')};
let memory=restoreConversation(),selectedTopic='',undoEdit=null;
const expandedGroups=new Set();
let topics=[],topicsError='',savingTopics=Promise.resolve(),sources=[];
let prepared=null;
let goalRevision=0;
const meetingGoal=()=>$('meetingGoal').value.trim();

function openTopics(data){
  if(!active && data)prepared={topics,sources,memory,goal:meetingGoal(),draft:$('newTopic').value};
  if(!data){
    if(!active)return;
    data=prepared||{};
    prepared=null;
  }
  topics=(data.topics||[]).map(t=>t.id?t:{...t,id:crypto.randomUUID()});
  memory=restoreConversation(data.memory);
  expandedGroups.clear();
  selectedTopic='';
  undoEdit=null;
  resetHints();
  topicsError=data.topics_error||'';
  $('meetingGoal').value=data.goal||'';
  $('meetingGoal').disabled=!!topicsError;
  goalRevision++;
  $('newTopic').value=data.draft||'';
  $('topicMessage').textContent=topicsError?localize('Could not read topics.json. ')+topicsError:'';
  $('topicForm').hidden=true;
  $('editGoal').disabled=$('addToggle').disabled=!!topicsError;
  $('addToggle').ariaExpanded='false';
  $('refs').open=false;
  setGoalEditor(false);
  sources=data.sources||[];
  $('sourceMessage').textContent='';
  renderSources();
  renderTopics();
}

function clearSources(){
  if(prepared)prepared.sources=[];
  sources=[];
  $('sourceMessage').textContent='';
  renderSources();
}

function saveTopics(render=true){
  if(render)renderTopics();
  if(!active || topicsError)return;
  const id=active, snapshot={topics:topics.slice(),goal:meetingGoal(),memory:{...memory}};
  savingTopics=savingTopics.then(()=>invoke('save_topics',{id,memory:snapshot})).then(()=>{
    if(active===id)$('topicMessage').textContent='';
  }).catch(e=>{
    if(active===id)$('topicMessage').textContent=localize('Could not save topics. ')+e;
    warn(localize('Could not save topics. ')+e);
  });
  return savingTopics;
}

const hintIcons={
  reply:'M9 5 3 11l6 6M3 11h10q8 0 8 9',
  ask:'M5 4h14q2 0 2 2v10q0 2-2 2H9l-6 4V6q0-2 2-2ZM9.5 9a2.5 2.5 0 1 1 4 2L12 12.5M12 15v.1',
  revisit:'M3 4v6h6M3 10a9 9 0 1 1 1 7M12 7v5l3 2',
  check:'m4 12 5 5L20 6',
  clarify:'M9 3H4v5m11-5h5v5M4 16v5h5m6 0h5v-5M8 12h8M12 8v8',
  challenge:'M12 3 2 21h20ZM12 10v4m0 3v.1',
  suggest:'M9 17c0-4-4-4-4-9a7 7 0 0 1 14 0c0 5-4 5-4 9ZM10 21h4',
  remind:'M5 10a7 7 0 0 1 14 0v5l2 3H3l2-3ZM10 21h4',
  clock:'M12 3a9 9 0 1 0 .01 0M12 7v5l4 2',
  close:'m6 6 12 12M6 18 18 6',
  right:'m9 6 6 6-6 6',down:'m6 9 6 6 6-6',
  pin:'m14 3 7 7-3 1-4 4v4l-9-9h4l4-4zM3 21l6-6',
};
function hintIcon(name){
  const ns='http://www.w3.org/2000/svg',s=document.createElementNS(ns,'svg'),path=document.createElementNS(ns,'path');
  s.setAttribute('viewBox','0 0 24 24');s.setAttribute('aria-hidden','true');path.setAttribute('d',hintIcons[name]);s.append(path);return s;
}
function make(parent,tag,style,content){
  const n=document.createElement(tag);if(style)n.className=style;
  if(content!=null)n.textContent=content;parent.append(n);return n;
}
function control(parent,style,text,label,fn,symbol){
  const b=make(parent,'button',style,text);b.type='button';
  if(symbol)b.prepend(hintIcon(symbol));
  if(label){b.setAttribute('aria-label',label);b.title=label}
  b.onclick=fn;return b;
}
function setGoalEditor(editing){
  $('editGoal').ariaExpanded=String(editing);
  $('editGoal').textContent=editing?localize('Done'):localize('Change');
  $('meetingGoal').hidden=!editing;
  $('goalText').hidden=editing;
  if(editing)$('meetingGoal').focus();
}
function renderGoal(){
  $('goalTitle').textContent=meetingGoal()?localize('Meeting goal'):localize('Inferred goal');
  $('goalText').textContent=meetingGoal()||memory.purpose||localize('Follow the conversation');
  $('goalContext').textContent=[memory.role,memory.focus].filter(Boolean).join(' · ');
}

function selectTopic(id,fromHint=false){
  selectedTopic=selectedTopic===id&&!fromHint?'':id;
  if(fromHint)openPanel('topicsPanel');
  renderTopics();
  renderHints();
  if(fromHint)$('topicList').querySelector('.selected')?.scrollIntoView({block:'nearest'});
}
function highlightEvidence(){
  const target=topics.find(t=>t.id===selectedTopic)?.evidence;
  for(const row of $('captions').children){
    row.classList.toggle('linked',!!target && row.turn?.startsWith('['+target.time+'] '+target.speaker+' · ') && row.turn.includes(target.quote));
  }
}
function editTopic(item,status){
  const index=topics.indexOf(item);
  if(index<0)return;
  const replacement=status==='removed'?null:{...item,status,manual:true};
  undoEdit={item,index,replacement,status,pinned:memory.pins.includes(item.id)};
  if(replacement)topics[index]=replacement;
  else{
    topics.splice(index,1);
    memory.removed=[...new Set([...memory.removed,hintKey(item.title)])];
  }
  selectedTopic='';
  memory.reviews=memory.reviews.filter(r=>r.id!==item.id);
  syncHintSubjects();
  saveTopics();
}
function undoTopicEdit(){
  if(!undoEdit)return;
  const {item,index,replacement,pinned}=undoEdit;
  undoEdit=null;
  if(replacement){
    const at=topics.indexOf(replacement);
    if(at<0){renderTopics();return;}
    topics[at]={...item};
  }else if(!topics.some(t=>hintKey(t.title)===hintKey(item.title))){
    topics.splice(index,0,{...item});
    memory.removed=memory.removed.filter(k=>k!==hintKey(item.title));
  }
  if(pinned)memory.pins=[...new Set([...memory.pins,item.id])];
  syncHintSubjects();
  saveTopics();
}
function topicRow(list,t){
  const open=selectedTopic===t.id,wrap=make(list,'div','titem'+(open?' selected':''));
  const row=make(wrap,'div','trow');
  const label=control(row,'labelbutton','',null,()=>selectTopic(t.id),open?'down':'right');
  label.ariaExpanded=String(open);
  const body=make(label,'span','',t.title);
  if(t.detail&&!t.manual)make(body,'small','',t.detail);
  if(t.status==='open'){
    control(row,'icon','',localize('Mark covered · ')+t.title,()=>editTopic(t,'covered'),'check');
    control(row,'icon','',localize('Defer · ')+t.title,()=>editTopic(t,'deferred'),'clock');
  }else control(row,'icon','',localize('Reopen · ')+t.title,()=>editTopic(t,'open'),'revisit');
  if(!open)return;
  const info=make(wrap,'div','tdetail');
  if(t.intent)make(info,'div','',t.intent);
  if(t.known && (t.known!==t.detail||t.manual))make(info,'div','',t.known);
  if(t.manual)make(info,'small','',localize('Status set manually'));
  const evidence=[t.question,t.asked,t.evidence].filter(Boolean);
  for(const [index,e] of evidence.entries()){
    if(evidence.slice(index+1).some(later=>later.index===e.index && later.time===e.time))continue;
    const q=make(info,'blockquote');
    make(q,'time','',e.time);q.append(' '+speakerLabel(e.speaker)+' · '+e.quote);
  }
  if(!evidence.length && t.quote)make(info,'blockquote','',t.quote);
  const bar=make(info,'div','buttonbar');
  if(t.status==='open' && recording && isOn('analysis')){
    control(bar,'',localize('Bring back'),null,()=>bringBack(t));
  }else if(t.status!=='open')control(bar,'',localize('Reopen'),null,()=>editTopic(t,'open'));
  control(bar,'quiet',localize('Remove'),localize('Remove topic · ')+t.title,()=>editTopic(t,'removed'));
}
function renderTopics(){
  renderGoal();
  const list=$('topicList'),scroll=$('topicsPanel').scrollTop;
  list.replaceChildren();
  const open=topics.filter(t=>t.status==='open');
  $('toolTopics').setAttribute('aria-label',localize('Topics')+' · '+open.length+localize(' open'));
  make(make(list,'h3','heading',topicLabels.open),'span','',String(open.length));
  if(!open.length&&!topicsError)make(list,'div','empty',localize('No open topics.'));
  open.forEach(t=>topicRow(list,t));
  for(const status of ['deferred','covered']){
    const group=topics.filter(t=>t.status===status);
    if(!group.length)continue;
    const visible=expandedGroups.has(status);
    const hd=control(list,'foldgroup',topicLabels[status],null,()=>{
      if(visible)expandedGroups.delete(status);else expandedGroups.add(status);
      if(group.some(t=>t.id===selectedTopic))selectedTopic='';
      renderTopics();
    },visible?'down':'right');
    hd.ariaExpanded=String(visible);
    make(hd,'span','',String(group.length));
    if(visible)group.forEach(t=>topicRow(list,t));
  }
  $('feedback').hidden=!undoEdit;
  if(undoEdit)$('feedback').querySelector('span').textContent=undoEdit.status==='removed'?localize('Topic removed'):topicLabels[undoEdit.status];
  $('topicsPanel').scrollTop=scroll;
  highlightEvidence();
}

function bindTopics(){
  bindHints();
  $('undoTopic').onclick=undoTopicEdit;
  $('editGoal').onclick=()=>setGoalEditor($('meetingGoal').hidden);
  $('meetingGoal').oninput=()=>{
    goalRevision++;
    memory.purpose='';
    memory.reviews=[];
    memory.phase='discussion';
    renderGoal();
    clearHintDisplay();
    saveTopics(false);
  };
  $('addToggle').onclick=()=>{
    $('topicForm').hidden=!$('topicForm').hidden;
    $('addToggle').ariaExpanded=String(!$('topicForm').hidden);
    if(!$('topicForm').hidden)$('newTopic').focus();
  };
  $('topicForm').onsubmit=e=>{
    e.preventDefault();
    const title=$('newTopic').value.trim(),key=hintKey(title);
    if(!key||topicsError)return;
    const found=topics.find(t=>hintKey(t.title)===key);
    if(!found){
      undoEdit=null;
      memory.removed=memory.removed.filter(k=>k!==key);
      topics.push(topicFromTitle(title));
      saveTopics();
    }else if(found.status!=='open')editTopic(found,'open');
    $('newTopic').value='';
    $('addToggle').click();
  };
  $('addCareerFiles').onclick=()=>$('careerFiles').click();
  $('careerFiles').onchange=async e=>{
    const target=sources;
    const files=[...e.target.files];
    e.target.value='';
    const errors=[];
    for(const file of files){
      try{
        if(!/\.(txt|md|csv)$/i.test(file.name))throw Error(localize('Choose TXT, MD or CSV.'));
        const text=new TextDecoder('utf-8',{fatal:true}).decode(await file.arrayBuffer());
        if(!text.trim() || text.includes('\0'))throw Error(localize('No readable text.'));
        if(target!==sources)return;
        const rows=text.split(/\r\n?|\n/).flatMap((line,i)=>
          (line.trim().match(/.{1,600}/gu)||[]).map(part=>({
            excerpt:file.name+':'+(i+1)+' · '+part, words:terms(part)
          })));
        if(rows.length)target.push({name:file.name,rows});
      }catch(error){errors.push(file.name+' · '+error.message);}
    }
    if(target===sources){
      $('sourceMessage').textContent=errors.join(' ');
      renderSources();
    }
  };
}

function renderSources(){
  $('sourceCountLabel').textContent=sources.map(s=>s.name).join(', ');
  $('careerSources').replaceChildren();
  for(const source of sources){
    const row=line($('careerSources'),'div','');
    row.className='row';
    line(row,'span',source.name);
    row.append(button(localize('Detach'),()=>{
      sources.splice(sources.indexOf(source),1);
      renderSources();
    },'quiet'));
  }
}

function terms(text){
  // Match common inflections while retaining short technical names.
  return new Set((normalize(text).match(/[\p{L}\d+#]{2,}/gu)||[])
    .filter(w=>!/^(\d+|jak|czy|the|and|dla|jest|oraz|sie|tak|nie|ja|to|na|do|po|co|od|rozmowcy)$/.test(w))
    .map(w=>w.slice(0,5)));
}

function requirementsFor(question,context){
  if(!sources.length)return [];
  const focus=terms(question || [meetingGoal()||memory.purpose,memory.focus,
    ...topics.filter(t=>t.status==='open').map(t=>[t.title,t.intent,...(t.gaps||[])].join(' '))].join(' '));
  const recent=terms(context.slice(-1400));
  const ranked=sources.flatMap(s=>s.rows).map(row=>{
    let score=0;
    for(const word of row.words)score+=(focus.has(word)?4:0)+(recent.has(word)?2:0);
    return {score,excerpt:row.excerpt};
  }).sort((a,b)=>b.score-a.score);
  return ranked.filter(r=>r.score)
    .slice(0,4).map(r=>r.excerpt);
}
