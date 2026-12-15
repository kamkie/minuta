'use strict';

async function qualityCommand(action,expected,status){
  const onProgress=new window.__TAURI__.core.Channel();
  onProgress.onmessage=([n,count])=>status.textContent=localize('Repairing transcript · ')+n+localize(' of ')+count;
  return invoke('quality_check',{id:active,expected,action,onProgress});
}

// DOCX is a ZIP. Read just the Word document, using the central directory
// because streams with data descriptors omit lengths from their local header.
async function teamsDocument(file){
  const bytes=new Uint8Array(await file.arrayBuffer());
  const view=new DataView(bytes.buffer);
  const u32=i=>view.getUint32(i,true),u16=i=>view.getUint16(i,true);
  const decoder=new TextDecoder();
  const invalid=Error(localize('Could not read the Teams document.'));
  let end=bytes.length-22;
  while(end>=0 && end>=bytes.length-65557 && u32(end)!==0x06054b50)end--;
  if(end<0 || u32(end)!==0x06054b50)throw invalid;
  let pos=u32(end+16);
  while(pos<end && u32(pos)===0x02014b50){
    const len=u16(pos+28);
    if(decoder.decode(bytes.subarray(pos+46,pos+46+len))==='word/document.xml'){
      const offset=u32(pos+42),method=u16(pos+10);
      if(u32(offset)!==0x04034b50 || ![0,8].includes(method))throw invalid;
      const start=offset+30+u16(offset+26)+u16(offset+28);
      let stream=new Blob([bytes.subarray(start,start+u32(pos+20))]).stream();
      if(method===8)stream=stream.pipeThrough(new DecompressionStream('deflate-raw'));
      const reader=stream.getReader();
      let size=0,xml='';
      while(true){
        const {done,value}=await reader.read();
        if(done)break;
        size+=value.length;
        if(size>32*1024*1024){await reader.cancel();throw invalid;}
        xml+=decoder.decode(value,{stream:true});
      }
      const root=new DOMParser().parseFromString(xml+decoder.decode(),'application/xml');
      if(root.querySelector('parsererror'))throw invalid;
      const rows=[];
      for(const p of root.getElementsByTagNameNS('*','p')){
        const parts=[''];
        for(const node of p.getElementsByTagName('*')){
          if(node.localName==='t')parts[parts.length-1]+=node.textContent;
          if(node.localName==='tab')parts[parts.length-1]+=' ';
          if(['br','cr'].includes(node.localName))parts.push('');
        }
        while(parts.length && !parts[0].trim())parts.shift();
        if(!parts.length)continue;
        const title=parts.shift().trim();
        const match=/^(.*?)(\d+(?::\d\d){1,2})$/.exec(title);
        if(match && (parts.length || /\s\d+:\d\d$/.test(title))){
          rows.push({speaker:match[1].trim(),start:teamTime(match[2]),text:parts.join(' ').trim()});
        }else if(rows.length && !/transkrypcj|stopped transcription/i.test(title)){
          rows.at(-1).text+=(' '+[title,...parts].join(' ')).trimEnd();
        }
      }
      return rows;
    }
    pos+=46+len+u16(pos+30)+u16(pos+32);
  }
  throw invalid;
}
function teamTime(value){
  return value.split(':').reduce((n,s)=>60*n+Number(s),0)*1000;
}
async function teamsRows(file){
  let rows=[];
  if(/\.docx$/i.test(file.name))rows=await teamsDocument(file);
  else {
    const source=(await file.text()).replaceAll('\r','');
    for(const block of source.split(/\n\n+/)){
      const vtt=/^([\d:]+)[.,]\d+ --> .+\n<v\s+([^>]+)>([\s\S]+?)<\/v>/m.exec(block);
      if(vtt)rows.push({start:teamTime(vtt[1]),speaker:vtt[2],text:vtt[3].replaceAll('\n',' ')});
      else for(const row of block.split('\n')){
        const m=/^\[([\d:]+)\]\s+(.+?):\s+(.+)$/.exec(row);
        if(m)rows.push({start:teamTime(m[1]),speaker:m[2],text:m[3]});
      }
    }
  }
  rows=rows.filter(r=>Number.isFinite(r.start) && r.text.trim());
  if(!rows.length)throw Error(localize('No Teams turns found. Choose a timestamped DOCX, VTT or TXT export.'));
  return rows;
}

function compareTeams(rows,teams){
  // Estimate the clock shift from distinctive word sequences. A Teams paragraph
  // can span several shorter captions, so prefer matches at its beginning.
  const tokens=text=>normalize(text).match(/[\p{L}\d]+/gu)||[];
  const grams=words=>words.slice(2).map((_,i)=>words.slice(i,i+3).join(' '));
  const index=new Map(),anchors=[];
  for(const [id,t] of teams.entries()){
    t.words=tokens(t.text);
    t.bag=new Set(t.words);
    for(const [pos,g] of grams(t.words).entries()){
      index.set(g,index.has(g)?null:{id,pos});
    }
  }
  const aligned=rows.map(row=>{
    const words=tokens(row.text);
    const hits=grams(words).map(g=>index.get(g)).filter(Boolean);
    const first=hits.find(x=>x.pos<7);
    if(first)anchors.push(teams[first.id].start-row.start);
    return {row,words,hits};
  });
  anchors.sort((a,b)=>a-b);
  const offset=anchors[Math.floor(anchors.length/2)]||0;
  const local=new Map(),byId=new Map(),used=new Set();
  for(const {row,words,hits} of aligned){
    const key=new Set(words.filter(w=>w.length>1));
    if(key.size<3)continue;
    const scores=[];
    for(const [id,t] of teams.entries()){
      const delta=row.start+offset-t.start;
      if(anchors.length && (delta < -12000 || delta>Math.max(30000,t.words.length*1100)))continue;
      const count=[...key].filter(w=>t.bag.has(w)).length;
      const exact=hits.filter(h=>h.id===id).length;
      if(count>=3 && count/key.size>=0.6 && (exact||count>=5))scores.push({id,score:count+exact*2});
    }
    scores.sort((a,b)=>b.score-a.score);
    if(!scores.length || scores[0].score<=1+(scores[1]?.score||0))continue;
    const id=scores[0].id,t=teams[id];
    used.add(id);
    byId.set(row.id,t);
    if(row.source===0)local.set(t.speaker,(local.get(t.speaker)||0)+1);
  }
  const matches=[];
  for(const row of rows){
    const speaker=byId.get(row.id)?.speaker;
    if(row.unknown && !row.manual && row.source===1 && row.text && speaker && !local.has(speaker)
      && !/^\[|^Ja$|^Rozmówcy$|·/.test(speaker))matches.push([row.id,speaker]);
  }
  const gaps=teams.flatMap((t,i)=>{
    const start=t.start-offset;
    if(used.has(i)||start<0||start>(rows.at(-1)?.end||0)||t.words.length<5)return [];
    return [{...t,start,name:local.has(t.speaker)?'Ja':t.speaker||'Rozmówcy'}];
  });
  // A single Teams paragraph may cover a question and its missing middle.
  // Show the words between two anchored captions for manual comparison.
  const previous=new Map();
  for(const {row,hits} of aligned){
    const t=byId.get(row.id);
    if(!t)continue;
    const positions=hits.filter(h=>teams[h.id]===t).map(h=>h.pos);
    if(!positions.length)continue;
    const prev=previous.get(t);
    const start=Math.min(...positions);
    if(prev && row.start-prev.row.start>=12000 && start-prev.end>=8){
      const tokens=[...t.text.matchAll(/[\p{L}\d]+/gu)];
      if(tokens[start] && tokens[prev.end]){
        const text=t.text.slice(tokens[prev.end].index,tokens[start].index).trim();
        const at=Math.min(prev.row.end,row.start-1000);
        const exists=rows.some(r=>r.start>=prev.row.start && r.start<row.start && normalize(r.text).includes(normalize(text)));
        if(!exists)gaps.push({start:at,name:local.has(t.speaker)?'Ja':t.speaker||'Rozmówcy',text});
      }
    }
    previous.set(t,{row,end:Math.max(...positions)+3});
  }
  gaps.sort((a,b)=>a.start-b.start);
  return {matches,byId,gaps,offset};
}

function bindQuality(){
  const dialog=$('qualityPanel'),status=$('qualityStatus'),filter=$('qualityFilter');
  let audit,teams,comparison;
  const run=fn=>serial(async()=>{
    status.textContent='';
    dialog.setAttribute('aria-busy','true');
    try{await fn();}finally{dialog.removeAttribute('aria-busy');}
  }).catch(e=>status.textContent=String(e));
  function render(){
    const box=$('qualityRows');
    box.replaceChildren();
    const counts=$('qualityCounts');
    counts.replaceChildren();
    const repaired=audit.rows.filter(r=>r.repaired).length;
    for(const [number,label,key] of [[audit.issues,localize('Needs review'),'issues'],[audit.unknown,localize('Uncertain speakers'),'unknown'],[repaired,localize('Corrected'),'repaired']]){
      const b=button('',()=>{filter.value=key;render();},'quiet');
      line(b,'b',number);line(b,'span',label);
      b.ariaPressed=String(key===filter.value);
      counts.append(b);
    }
    $('applyTeams').disabled=$('importTeams').disabled=false;
    $('repair').disabled=!audit.issues;
    $('undoQuality').disabled=!audit.undo;
    $('rebuildNote').disabled=!isOn('analysis')||!doc.transcript.trim();
    $('applyTeams').hidden=!comparison?.matches.length;
    $('applyTeams').textContent=localize('Fill in speakers · ')+(comparison?.matches.length||0);
    const compare=filter.value==='teams';
    if(compare && comparison){
      line(box,'p',localize('Matched ')+comparison.byId.size+localize(' turns · Teams offset ')+(comparison.offset/1000)+localize(' s. Check possible gaps before adding turns.'));
      for(const gap of comparison.gaps){
        const card=line(box,'section','');
        line(card,'b',clock(gap.start)+' · '+speakerLabel(gap.name)+localize(' · only in Teams?'));
        const field=line(card,'textarea','');
        field.value=gap.text;
        field.setAttribute('aria-label',localize('Suggested by Teams'));
        card.append(button(localize('Add turn'),()=>change({kind:'insert',name:gap.name,start:gap.start,text:field.value}),'quiet'));
      }
    }
    for(const t of audit.rows){
      const team=comparison?.byId.get(t.id);
      if(!({issues:t.issue,unknown:t.unknown,all:true,teams:team,repaired:t.repaired})[filter.value])continue;
      const card=line(box,'section','');
      const issue={alfabet:'unexpected script',niepotwierdzone:'unconfirmed','brak tekstu':'missing text','krótki wynik':'short result'}[t.issue];
      line(card,'b',clock(t.start)+' · '+speakerLabel(t.speaker)+(t.issue?' · '+localize(issue||t.issue):'')+(t.estimated?localize(' · approximate time'):''));
      line(card,'p',turnText(t.text||localize('No text')));
      if(compare)line(card,'small','Teams · '+team.speaker+' · '+team.text);
      const actions=line(card,'div','');
      actions.className='qualityActions';
      if(t.end>t.start)actions.append(button(localize('Transcribe again'),()=>change({kind:'repair',settings:settings(),id:t.id,latest:false}),'quiet'));
      actions.append(button(localize('Edit text'),()=>{
        const field=line(card,'textarea','');
        field.value=t.text;
        field.setAttribute('aria-label',localize('Turn text'));
        actions.hidden=true;
        card.append(button(localize('Save'),()=>change({kind:'edit',id:t.id,text:field.value})),button(localize('Cancel'),render,'quiet'));
        field.focus();
      },'quiet'));
    }
    if(!box.children.length)line(box,'p',compare?localize('Choose a Teams file.'):localize('No turns in this view.'));
  }
  const change=action=>run(async()=>{
    audit=await qualityCommand(action,doc.transcript,status);
    if(action.kind!=='inspect')display(await invoke('open_meeting',{id:active}),true);
    comparison=teams?compareTeams(audit.rows,teams):null;
    if(action.kind==='inspect')filter.value=audit.issues?'issues':audit.unknown?'unknown':'all';
    status.textContent=audit.warning||(action.kind==='inspect'?'':localize('Done. Review the updated results.'));
    render();
  });
  action('quality',()=>{
    audit=teams=comparison=null;
    for(const id of ['repair','applyTeams','rebuildNote','undoQuality','importTeams'])$(id).disabled=true;
    $('qualityRows').replaceChildren();$('qualityCounts').replaceChildren();
    dialog.showModal();
    change({kind:'inspect'});
  });
  $('qualityClose').onclick=()=>dialog.close();
  dialog.oncancel=e=>{if(locked)e.preventDefault();};
  filter.onchange=()=>{if(audit)render();};
  $('repair').onclick=()=>change({kind:'repair',settings:settings(),latest:false});
  $('undoQuality').onclick=()=>change({kind:'undo'});
  $('rebuildNote').onclick=()=>run(async()=>{
    status.textContent=localize('Preparing notes…');
    await request('final');
    display(await invoke('open_meeting',{id:active}));
    dialog.close();
  });
  $('importTeams').onclick=()=>$('teamsFile').click();
  $('teamsFile').onchange=()=>{
    const file=$('teamsFile').files[0];
    $('teamsFile').value='';
    if(file)run(async()=>{
      teams=await teamsRows(file);
      comparison=compareTeams(audit.rows,teams);
      filter.value='teams';render();
    });
  };
  $('applyTeams').onclick=()=>change({kind:'speakers',matches:comparison.matches});
}
