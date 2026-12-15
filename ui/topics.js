'use strict';

const topicLabels={open:localize('Open'),covered:localize('Covered'),deferred:localize('Deferred')};
let topics=[],topicsError='',savingTopics=Promise.resolve(),sources=[];
let prepared=null;

function openTopics(data){
  if(!active && data)prepared={topics,sources,draft:$('newTopic').value};
  if(!data){
    if(!active)return;
    data=prepared||{};
    prepared=null;
  }
  topics=data.topics||[];
  topicsError=data.topics_error||'';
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

function saveTopics(){
  renderTopics();
  if(!active || topicsError)return;
  const id=active, snapshot=topics.slice();
  savingTopics=savingTopics.then(()=>invoke('save_topics',{id,topics:snapshot})).then(()=>{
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
  $('toolTopics').setAttribute('aria-label',localize('Topics and requirements')+(count?' · '+count+localize(' open'):''));
  $('topicList').replaceChildren();
  for(const item of topics){
    const section=line($('topicList'),'section',item.title);
    const row=line(section,'div','');
    row.className='row';
    const select=line(row,'select','');
    select.setAttribute('aria-label',localize('Status · ')+item.title);
    for(const [key,label] of Object.entries(topicLabels))select.add(new Option(label,key));
    select.className=select.value=item.status;
    select.onchange=()=>{
      topics=topics.map(t=>t===item?{...t,status:select.value}:t);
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
  const focus=terms(question || topics.filter(t=>t.status==='open').map(t=>t.title).join(' '));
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

function applyTopicChanges(raw,before,context){
  if(!raw || topicsError)return;
  let changed=false;
  for(const change of topicArray(raw)){
    const title=typeof change?.title==='string'?change.title.trim():'';
    const key=hintKey(title);
    if(!key || title.length>180 || typeof change.status!=='string' || !Object.hasOwn(topicLabels,change.status))continue;
    const match=t=>hintKey(t.title)===key;
    const prior=before.find(match);
    // A user may have changed or removed this item during generation.
    if(topics.find(match)!==prior || (prior && prior.status!=='open'))continue;
    if(change.status==='open'){
      if(prior)continue;
      topics.push({title,status:'open'});
    }else{
      const quote=change.quote;
      if(typeof quote!=='string' || !quote.trim() || !context.includes(quote))continue;
      if(prior)topics=topics.map(t=>t===prior?{...t,status:change.status}:t);
      else topics.push({title,status:change.status});
    }
    changed=true;
  }
  if(changed)return saveTopics();
}
