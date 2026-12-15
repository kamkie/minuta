'use strict';

// Text nodes keep model-generated markup inert.
function inlineText(node,text){
  let offset=0;
  for(const match of text.matchAll(/\x60([^\x60]+)\x60|\*\*([^*]+)\*\*|__([^_]+)__|\*([^*]+)\*/g)){
    node.append(text.slice(offset,match.index));
    line(node,match[1]?'code':match[4]?'em':'strong',match[1]||match[2]||match[3]||match[4]);
    offset=match.index+match[0].length;
  }
  node.append(text.slice(offset));
}
function appendSummary(parent,source){
  const block=document.createDocumentFragment();
  let list,code,table;
  const rows=source.split(/\r?\n/);
  for(const [index,raw] of rows.entries()){
    const s=raw.trim();
    if(s.startsWith('\x60\x60\x60')){
      code=code?null:line(block,'pre','');
      list=table=null;
      continue;
    }
    if(code){code.append(raw+'\n');continue;}
    if(s.includes('|') && (table || /^\|?\s*:?-{3,}:?\s*\|/.test(rows[index+1]?.trim()||''))){
      if(/^\|?\s*:?-{3,}:?\s*\|/.test(s))continue;
      const tag=table?'td':'th';
      table??=line(block,'table','');
      const row=line(table,'tr','');
      for(const field of s.replace(/^\||\|$/g,'').split('|'))inlineText(line(row,tag,''),field.trim());
      list=null;
      continue;
    }
    table=null;
    const item=/^([-*+•]|\d+[.)])\s+(.+)$/.exec(s);
    if(item){
      const tag=/^\d/.test(item[1])?'ol':'ul';
      if(list?.localName!==tag)list=line(block,tag,'');
      inlineText(line(list,'li',''),item[2].replace(/^\[ \] /,'☐ ').replace(/^\[x\] /i,'☑ '));
      continue;
    }
    list=null;
    if(!s || /^-{3,}$/.test(s))continue;
    const heading=/^#{1,6}\s+/.test(s);
    inlineText(line(block,heading?'h2':'div',''),s.replace(/^#{1,6}\s+/,''));
  }
  parent.append(block);
}

// Keep the original transcript lines for edits, including legacy speaker tokens.
function speakerLabel(name){
  if(name==='Ja')return localize('Me');
  if(name==='Rozmówcy')return localize('Others');
  if(uiLanguageCode==='en' && (name==='Me'||name==='Others'))return name+' (remote)';
  return name;
}
function turnText(text){
  return text.replace(/^\[niepotwierdzone\]/,'['+localize('unconfirmed')+']');
}
function renderTranscript(box,source,preview=false){
  const rows=source?source.split('\n'):[];
  // Keep unchanged turns in place when Teams relabels a speaker or a new turn arrives.
  for(const [i,raw] of rows.entries()){
    let row=box.children[i];
    if(row?.turn===raw)continue;
    if(!row)row=line(box,'div','');
    row.turn=raw;
    row.replaceChildren();
    const parts=/^(?:\[(\d+:\d\d)\] )?(.+?) · (.*)$/.exec(raw.replace(/\r$/,''));
    if(!parts){row.textContent=raw;continue;}
    const [,time,speaker,text]=parts;
    if(time){line(row,'time',time);row.append(' ');}
    if(preview){line(row,'small',localize('Now'));row.append(' ');}
    const label=line(row,'b',speakerLabel(speaker));
    label.className=speaker==='Ja'?'self':'remote';
    if(time && !preview && speaker!=='Ja'){
      const tentative=speaker.endsWith(' (?)');
      const edit=button(speakerLabel(speaker),()=>editSpeaker(i,raw,speaker),'quiet speakerEdit');
      edit.title=(tentative?localize('Likely speaker. '):'')+localize('Change speaker');
      edit.setAttribute('aria-label',speakerLabel(speaker)+' · '+edit.title);
      label.replaceChildren(edit);
    }
    row.append(' '+turnText(text));
  }
  while(box.childElementCount>rows.length)box.lastElementChild.remove();
}
function editSpeaker(index,expected,speaker){
  if(locked)return;
  const dialog=$('speakerEditor'),input=$('speakerName');
  $('speakerTurn').textContent=expected.replace('] '+speaker+' · ','] '+speakerLabel(speaker)+' · ');
  $('speakerError').textContent='';
  $('speakerChannel').checked=false;
  const original=speaker.replace(/ \(\?\)$/,'');
  input.value=original==='Rozmówcy'?localize('Others'):original;
  let generic=original==='Rozmówcy';
  input.oninput=()=>{generic=false;};
  $('cancelSpeaker').onclick=()=>dialog.close();
  $('unknownSpeaker').onclick=()=>{generic=true;input.value=localize('Others');input.select();};
  $('speakerForm').onsubmit=e=>{
    e.preventDefault();
    serial(async()=>{
      const channel=$('speakerChannel').checked;
      const name=generic?'Rozmówcy':input.value;
      if(channel && !recording){
        await qualityCommand({kind:'channel',name},doc.transcript,$('speakerError'));
        display(await invoke('open_meeting',{id:active}),true);
        dialog.close();
        return;
      }
      const text=await invoke('correct_speaker',{id:active,index,expected,name,live:recording,channel});
      if(!recording){
        doc.transcript=text;
        renderTranscript($('text'),text);
      }
      dialog.close();
    }).catch(error=>$('speakerError').textContent=error);
  };
  dialog.showModal();
  input.select();
}
function nearEnd(box){
  return box.scrollHeight-box.scrollTop-box.clientHeight<3;
}
function bindScroll(){
  const scroll=$('scroll');
  scroll.onscroll=()=>$('follow').hidden=nearEnd(scroll);
  $('follow').onclick=()=>scroll.scrollTop=scroll.scrollHeight;
  new ResizeObserver(()=>{
    if($('follow').hidden)scroll.scrollTop=scroll.scrollHeight;
  }).observe(scroll);
  for(const view of [$('liveAnswers'),$('savedAnswers')]){
    view.follow=true;
    view.onscroll=()=>{if(view.clientHeight)view.follow=nearEnd(view);};
    new ResizeObserver(()=>{
      if(view.follow && view.clientHeight)view.scrollTop=view.scrollHeight;
    }).observe(view);
  }
  new ResizeObserver(scrollQuestions).observe($('answer'));
}
function scrollQuestions(){
  const view=$('answer').parentElement;
  if(view.follow)view.scrollTop=view.scrollHeight;
}

let attachment=null, photoRevision=0, preparing=false, replyTo=null;
let liveQuestions=[];
function displaySelected(parent,items){
  const questions=items.filter(item=>item?.question_in_note && item.question);
  const selected=items.filter(item=>item?.in_note && item.answer);
  parent.hidden=!selected.length&&!questions.length;
  parent.replaceChildren();
  if(questions.length){
    line(parent,'h2',localize('Selected questions'));
    for(const item of questions)line(parent,'div',item.question);
  }
  if(!selected.length)return;
  line(parent,'h2',localize('Selected answers'));
  for(const item of selected)appendSummary(line(parent,'div',''),item.answer);
}
function noteAction(card,item,index){
  const id=active;
  const footer=line(card,'footer','');
  function option(part,key,add,remove){
    if(!item[part]?.trim())return;
    const toggle=button('',async()=>{
      if(locked || id!==active)return;
      toggle.disabled=true;
      const selected=!item[key];
      try {
        await serial(async()=>{
          await invoke('set_note_selection',{id,index,part,selected});
          item[key]=selected;
          paint();
          if(recording)displaySelected($('pickedLive'),liveQuestions);
        });
      }catch(error){warn(error);}
      finally{toggle.disabled=false;}
    },'quiet noteAction');
    footer.append(toggle);
    function paint(){
      toggle.textContent=item[key]?remove:add;
      toggle.title=part==='question'?localize('Question included in notes and Minuta.md'):localize('Answer included in notes and Minuta.md');
      toggle.setAttribute('aria-pressed',String(!!item[key]));
    }
    paint();
  }
  option('answer','in_note',localize('Add to notes'),localize('Remove from notes'));
  option('question','question_in_note',localize('Add question to notes'),localize('Remove question from notes'));
}
function finishLiveQuestion(box,index,question,answer){
  if(!Number.isInteger(index) || !recording || !box.isConnected)return;
  const item={...liveQuestions[index],question,answer};
  liveQuestions[index]=item;
  box.parentElement.querySelector('footer')?.remove();
  noteAction(box.parentElement,item,index);
  displaySelected($('pickedLive'),liveQuestions);
}
function archivedQuestions(){
  return !!active && !$('result').hidden && !$('savedQA').hidden;
}
function selectReply(index){
  replyTo=index;
  const ref=$('replyTo');
  ref.hidden=index==null;
  ref.textContent=index==null?'':localize('×  Following up on: ')+doc.questions[index].question;
}
function resetQuestions(){
  liveQuestions=[];
  displaySelected($('pickedLive'),liveQuestions);
  selectReply(null);
  clearPhoto();
  $('question').value='';
  $('qaCount').textContent='';
  showAskPrompt(false);
  $('question').placeholder=localize('Ask about the meeting or paste an image…');
  $('liveComposer').append($('questionForm'));
  $('liveAnswers').append($('answer'));
  $('liveAnswers').follow=true;
  $('answer').replaceChildren();
  $('savedQA').hidden=true;
  $('text').hidden=false;
}
function showQuestions(){
  $('savedQA').hidden=false;
  $('text').hidden=true;
  $('brief').classList.remove('active');
  $('full').classList.remove('active');
  $('questionsTab').classList.add('active');
  $('savedComposer').append($('questionForm'));
  $('savedAnswers').append($('answer'));
  $('question').placeholder=localize('Ask about this meeting…');
  const items=doc.questions||[];
  $('noQuestions').hidden=!!items.length;
  $('noQuestions').textContent=doc.questions_error||localize('No saved questions yet. Ask about this meeting.');
  renderQuestions(items,true);
  labels();
}
function failedQuestion(box,item,image,message){
  box.replaceChildren();
  line(box,'small',message?localize('Could not get an answer. ')+message.replace(/^Error: /,''):localize('No saved answer.'));
  const needsPhoto=item.image&&!image;
  const again=button(needsPhoto?localize('Retry with image'):localize('Retry'),()=>{
    if(locked || pending.has('ask'))return;
    if(needsPhoto && !attachment){
      warn(localize('Attach an image to your question, then select “Retry with image”.'));
      $('attach').click();
      return;
    }
    sendQuestion(item.question,needsPhoto?attachment:image,{box,request_id:item.request_id,reply_to:item.reply_to,needsPhoto});
  },'quiet retry');
  again.title=localize('Resend with the current model and instructions');
  box.append(again);
  if(box.isConnected)scrollQuestions();
}
function renderQuestions(items,archived){
  const history=$('answer');
  history.replaceChildren();
  for(const [index,item] of items.entries()){
    const card=document.createElement('section');
    const top=line(card,'div','');top.className='row';
    const when=new Date(item.at).toLocaleString(uiLocale,{dateStyle:'short',timeStyle:'short'});
    line(top,'small',[when,item.after?localize('After the meeting'):localize('Live'),item.model,item.image?localize('With image'):''].filter(Boolean).join(' · '));
    if(archived && item.answer)top.append(button(localize('Follow up'),()=>{
      if(locked)return;
      selectReply(index);
      $('savedComposer').scrollIntoView({block:'nearest'});
      $('question').focus({preventScroll:true});
    },'quiet'));
    if(item.reply_to!=null && items[item.reply_to]){
      line(card,'p',localize('Replying to: ')+items[item.reply_to].question).className='parentQuestion';
    }
    line(card,'strong',item.question);
    const response=line(card,'div','');response.className='reply';
    if(item.answer){
      appendSummary(response,item.answer);
    }
    else failedQuestion(response,item,null);
    noteAction(card,item,index);
    history.append(card);
  }
  history.parentElement.follow=true;
  scrollQuestions();
  if(!archived){
    liveQuestions=items.slice();
    displaySelected($('pickedLive'),liveQuestions);
    $('qaCount').textContent=items.length||'';
  }
}
function clearPhoto(){
  photoRevision++;
  attachment=null;
  preparing=false;
  $('photo').hidden=true;
  $('attach').hidden=false;
  $('photoFile').value='';
  $('thumb').getContext('2d').clearRect(0,0,72,56);
}
async function preparePhoto(file){
  if(!file || (!recording && !archivedQuestions()) || locked)return;
  clearPhoto();
  const revision=photoRevision;
  preparing=true;
  let bitmap;
  try {
    if(!['image/jpeg','image/png','image/webp'].includes(file.type))throw Error(localize('Choose a JPEG, PNG or WebP image.'));
    bitmap=await createImageBitmap(file);
    if(photoRevision!==revision || (!recording && !archivedQuestions()))return;
    const scale=Math.min(1,2048/Math.max(bitmap.width,bitmap.height));
    const canvas=document.createElement('canvas');
    canvas.width=Math.max(1,Math.round(bitmap.width*scale));
    canvas.height=Math.max(1,Math.round(bitmap.height*scale));
    const ctx=canvas.getContext('2d');
    ctx.fillStyle='white';
    ctx.fillRect(0,0,canvas.width,canvas.height);
    ctx.drawImage(bitmap,0,0,canvas.width,canvas.height);
    const data=canvas.toDataURL('image/jpeg',.88).split(',')[1];
    if(!data || data.length>4*1024*1024*4/3)throw Error(localize('Image too large. Choose a smaller file.'));
    const ratio=Math.min(72/canvas.width,56/canvas.height);
    const w=canvas.width*ratio,h=canvas.height*ratio;
    $('thumb').getContext('2d').drawImage(canvas,(72-w)/2,(56-h)/2,w,h);
    attachment=data;
    $('attach').hidden=true;
    $('photo').hidden=false;
    $('question').focus();
    warn('');
  } catch(e){
    if(photoRevision===revision)warn(e.name==='InvalidStateError'?localize('Could not read the image.'):e.message);
  } finally{
    bitmap?.close();
    if(photoRevision===revision)preparing=false;
  }
}
function showAskPrompt(open){
  $('askInstructions').hidden=!open;
  $('editAskPrompt').setAttribute('aria-expanded',String(open));
}
function bindQuestions(){
  const promptState=()=>$('editAskPrompt').classList.toggle('hasPrompt',$('askPrompt').value!==$('askPrompt').defaultValue);
  $('askPrompt').addEventListener('input',promptState);
  promptState();
  $('editAskPrompt').onclick=()=>{
    showAskPrompt($('askInstructions').hidden);
    if(archivedQuestions())$('savedComposer').scrollIntoView({block:'nearest'});
    ($('askInstructions').hidden?$('question'):$('askPrompt')).focus();
  };
  $('question').onkeydown=e=>{
    if(e.key==='Enter' && !e.shiftKey && !e.isComposing){
      e.preventDefault();
      $('questionForm').requestSubmit();
    }
  };
  $('replyTo').onclick=()=>selectReply(null);
  $('qaModel').onclick=()=>openPanel('modelsPanel');
  $('attach').onclick=()=>$('photoFile').click();
  $('photoFile').onchange=e=>preparePhoto(e.target.files[0]);
  $('photo').onclick=clearPhoto;
  $('question').onpaste=e=>{
    const file=e.clipboardData.files[0];
    if(file){e.preventDefault();preparePhoto(file);}
  };
  const form=$('questionForm');
  form.ondragover=e=>{e.preventDefault();form.classList.add('dragging');};
  form.ondragleave=e=>{if(!form.contains(e.relatedTarget))form.classList.remove('dragging');};
  form.ondrop=e=>{
    e.preventDefault();
    form.classList.remove('dragging');
    preparePhoto(e.dataTransfer.files[0]);
  };
  $('expandQA').onclick=()=>zoomQA(!$('panels').classList.contains('zoomQA'));
}
function zoomQA(enable){
  $('panels').classList.toggle('zoomQA',enable);
  $('expandQA').ariaPressed=String(enable);
  $('expandQA').textContent=enable?localize('Both panels'):localize('Questions only');
  $('expandQA').title=enable?localize('Show second panel'):localize('Hide second panel');
}
function beginQuestion(question,image){
  const entry=document.createElement('section');
  line(entry,'h3',image?localize('Question with image'):localize('Question'));
  line(entry,'strong',question);
  const response=line(entry,'div',localize('Preparing an answer…'));
  response.className='reply';
  $('answer').append(entry);
  $('answer').parentElement.follow=true;
  if(archivedQuestions()){
    $('noQuestions').hidden=true;
    scrollQuestions();
    return response;
  }
  $('qaCount').textContent=$('answer').childElementCount;
  const focus=document.activeElement;
  openPanel('qaPanel');
  scrollQuestions();
  if(focus===$('question')||focus===$('ask'))$('question').focus({preventScroll:true});
  return response;
}
