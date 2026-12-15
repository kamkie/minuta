'use strict';

const topicLabels={open:localize('Open'),covered:localize('Covered'),deferred:localize('Deferred')};
let topics=[],topicsError='',savingTopics=Promise.resolve(),sources=[];
let prepared=null;
let goalRevision=0;
const meetingGoal=()=>$('meetingGoal').value.trim();

function openTopics(data){
  if(!active && data)prepared={topics,sources,goal:meetingGoal(),draft:$('newTopic').value};
  if(!data){
    if(!active)return;
    data=prepared||{};
    prepared=null;
  }
  topics=data.topics||[];
  topicsError=data.topics_error||'';
  $('meetingGoal').value=data.goal||'';
  $('meetingGoal').disabled=!!topicsError;
  goalRevision++;
  $('newTopic').value=data.draft||'';
  $('topicMessage').textContent=topicsError?localize('Could not read topics.json. ')+topicsError:'';
  $('topicForm').hidden=!!topicsError;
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
  const id=active, memory={topics:topics.slice(),goal:meetingGoal()};
  savingTopics=savingTopics.then(()=>invoke('save_topics',{id,memory})).then(()=>{
    if(active===id)$('topicMessage').textContent='';
  }).catch(e=>{
    if(active===id)$('topicMessage').textContent=localize('Could not save topics. ')+e;
    warn(localize('Could not save topics. ')+e);
  });
  return savingTopics;
}

function renderTopics(){
  const count=topics.filter(t=>t.status==='open').length;
  $('topicCount').textContent=topics.length?localize('Open · ')+count+localize(' of ')+topics.length:localize('Meeting topics');
  $('toolTopics').setAttribute('aria-label',localize('Meeting goal and topics')+(count?' · '+count+localize(' open'):''));
  $('topicList').replaceChildren();
  for(const item of topics.slice().sort((a,b)=>(b.status==='open')-(a.status==='open'))){
    const section=line($('topicList'),'section','');
    line(section,'strong',item.title);
    if(item.detail)line(section,'small',item.detail);
    if(item.quote){
      const evidence=line(section,'details','');
      line(evidence,'summary',localize('Transcript excerpt'));
      line(evidence,'blockquote',item.quote);
    }
    const row=line(section,'div','');
    row.className='row';
    const select=line(row,'select','');
    select.setAttribute('aria-label',localize('Status · ')+item.title);
    for(const [key,label] of Object.entries(topicLabels))select.add(new Option(label,key));
    select.className=select.value=item.status;
    select.onchange=()=>{
      topics=topics.map(t=>t===item?{title:t.title,status:select.value}:t);
      saveTopics();
    };
    const remove=button(localize('Remove'),()=>{
      topics=topics.filter(t=>t!==item);
      saveTopics();
    },'quiet');
    remove.setAttribute('aria-label',localize('Remove topic · ')+item.title);
    row.append(remove);
  }
}

function bindTopics(){
  $('meetingGoal').oninput=()=>{
    goalRevision++;
    saveTopics(false);
    if(recording && pending.has('hint')){
      $('hint').classList.add('placeholder');
      $('hint').textContent=localize('Listening for a useful moment to speak.');
    }
  };
  $('topicForm').onsubmit=e=>{
    e.preventDefault();
    const title=$('newTopic').value.trim();
    if(!title || topicsError)return;
    if(!topics.some(t=>hintKey(t.title)===hintKey(title))){
      topics.push({title,status:'open'});
      saveTopics();
    }
    $('newTopic').value='';
    $('newTopic').focus();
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
  const focus=terms(question || [meetingGoal(),...topics.filter(t=>t.status==='open').map(t=>t.title)].join(' '));
  const recent=terms(context.slice(-1400));
  const ranked=sources.flatMap(s=>s.rows).map(row=>{
    let score=0;
    for(const word of row.words)score+=focus.has(word)?4:recent.has(word)?1:0;
    return {score,excerpt:row.excerpt};
  }).sort((a,b)=>b.score-a.score);
  // With no matching words, give the model an introduction from each file.
  return (ranked[0]?.score?ranked.filter(r=>r.score):sources.map(s=>s.rows[0]))
    .slice(0,4).map(r=>r.excerpt);
}

// Keep even a split metadata marker out of the streamed suggestion.
function splitHint(text,streaming=false){
  for(const marker of text.matchAll(/(?:^|\s)[*_#~-]*\bTOPICS[*_]*\s*:/gi)){
    const rest=text.slice(marker.index+marker[0].length);
    const pending=streaming && /^[\s*_\x60]*(?:j|js|jso|json)?\s*$/i.test(rest);
    if(pending || /^[\s*_\x60]*(?:json\s*)?\[/i.test(rest)){
      return [text.slice(0,marker.index).trim(),rest];
    }
  }
  if(streaming){
    const tail=/(?:^|\s)[*_#~-]*(\w{0,6})$/.exec(text);
    if(tail && 'TOPICS'.startsWith(tail[1].toUpperCase()))return [text.slice(0,tail.index)];
  }
  return [text];
}

function topicArray(raw){
  const start=raw.indexOf('[');
  if(start<0)return [];
  let quoted=false,depth=0;
  for(let i=start;i<raw.length;i++){
    const ch=raw[i];
    if(quoted && ch==='\\'){i++;continue;}
    if(ch==='"')quoted=!quoted;
    if(quoted)continue;
    if(ch==='[')depth++;
    if(ch===']' && --depth===0){
      try{return JSON.parse(raw.slice(start,i+1));}catch{return [];}
    }
  }
  return [];
}

function applyTopicChanges(raw,before,context,allowNew=true){
  if(!raw || topicsError)return;
  let changed=false,added=false;
  // The byte window can start halfway through a speaker's turn.
  const turns=context.split('\n').map(line=>/^\[\d{2,}:\d{2}\] (.+?) · (.+)$/.exec(line)).filter(Boolean);
  for(const change of topicArray(raw)){
    const title=typeof change?.title==='string'?change.title.trim():'';
    const key=hintKey(title);
    if(!key || title.length>180 || typeof change.status!=='string' || !Object.hasOwn(topicLabels,change.status))continue;
    const match=t=>hintKey(t.title)===key;
    const prior=before.find(match);
    // A user may have changed or removed this item during generation.
    if(topics.find(match)!==prior || (prior && prior.status!=='open'))continue;
    const quote=typeof change.quote==='string'?change.quote.trim():'';
    const detail=typeof change.detail==='string'?Array.from(change.detail.trim()).slice(0,360).join(''):'';
    if(!hintKey(quote) || quote.length>600 || (!detail && change.status==='open'))continue;
    const needMine=!prior && !meetingGoal();
    if(!turns.some(([,speaker,words])=>(!needMine || speaker==='Ja') && words.includes(quote)))continue;
    if(prior){
      if(prior.status===change.status && prior.detail===detail && prior.quote===quote)continue;
      topics=topics.map(t=>t===prior?{...t,status:change.status,detail,quote}:t);
    }else{
      if(!allowNew || added || change.status!=='open' || topics.some(t=>t.quote===quote))continue;
      topics.push({title,status:'open',detail,quote});
      added=true;
    }
    changed=true;
  }
  if(changed)return saveTopics();
}
