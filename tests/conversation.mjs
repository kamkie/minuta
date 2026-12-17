import assert from 'node:assert/strict';
import test from 'node:test';
import conversation from '../ui/conversation.js';
const {restoreConversation,meetingTurns,turnBatch,mergeAnalysis,reviewChanges,
  reconcileEvidence,readAnalysis,hintRecords,rankHints,hintKey,recentQuestions,
  hintLifetime,mergeHints,addressedHints}=conversation;

const question='Which databases do you use? Who designed the schema and the indexes?';
const transcript='[49:43] Ja · '+question+'\n[49:59] Adam · I use PostgreSQL.';
const turns=meetingTurns(transcript),batch=turnBatch(turns,null);
const topics=['Database products','Schema design','Index design'];
const open=title=>({title,intent:'Establish '+title,asked:0,turn:0,quote:question,state:'open',gaps:[title]});
const answer=title=>({...open(title),turn:1,quote:'I use PostgreSQL.',known:'Uses PostgreSQL',state:'answered',gaps:[]});
const apply=(changes,goal='',phase='discussion')=>mergeAnalysis(restoreConversation(),[],[],batch,{phase,changes},goal);
const verify=(c,complete=true)=>({id:c.id,relevant:true,proof:c.quote,reason:'Direct answer',complete});

test('one question creates every independent gap even with a shared quote',()=>{
  const result=apply(topics.map(open));
  assert.deepEqual(result.topics.map(t=>t.title),topics);
  assert.equal(new Set(result.topics.map(t=>t.id)).size,3);
  assert(result.topics.every(t=>t.question.time==='49:43'));
  assert.equal(apply([...topics.map(open),open('Index design!')]).topics.length,3);
});

test('a genuine quote alone cannot convert a database mention to design experience',()=>{
  const result=apply(topics.map(answer));
  assert.equal(result.memory.reviews.length,3);
  const checks=result.memory.reviews.map((c,i)=>verify(c,i===0));
  const checked=reviewChanges(result.memory,result.topics,result.topics,checks);
  assert.deepEqual(checked.map(t=>t.status),['covered','open','open']);
  assert.equal(checked[0].evidence.time,'49:59');
  assert.equal(checked[1].asked.quote,question);
  assert.equal(reviewChanges(result.memory,result.topics,result.topics,[])[0].status,'open');
  checks[0].proof='fabricated';
  assert.equal(reviewChanges(result.memory,result.topics,result.topics,checks)[0].status,'open');
});

test('partial response, tangent, return and explicit negative answer',()=>{
  const first=apply([open('Schema')]);
  const original=first.topics[0];
  const partial={...answer('Schema'),id:original.id,state:'partial',gaps:['Own design?']};
  const next=mergeAnalysis(first.memory,first.topics,first.topics,batch,{phase:'discussion',changes:[partial]},'');
  assert.deepEqual(next.topics[0].gaps,['Own design?']);
  const tangent=mergeAnalysis(next.memory,next.topics,next.topics,batch,{phase:'tangent',changes:[open('Gym')]},'');
  assert.deepEqual(tangent.topics,next.topics);
  const prompt={kind:'revisit',id:original.id,text:'Who made the tables?'};
  assert.deepEqual(rankHints([prompt],next.topics,tangent.memory,[],[],''),[]);
  const more=meetingTurns(transcript+'\n[50:18] Adam · The architect designed it. I did not.');
  const delta=turnBatch(more,next.memory.cursor);
  const negative={id:original.id,state:'negative',known:'Architect designed it',turn:2,quote:'I did not.'};
  const back=mergeAnalysis(next.memory,next.topics,next.topics,delta,{phase:'return',changes:[negative]},'');
  assert.equal(rankHints([prompt],next.topics,back.memory,[],[],'')[0].kind,'revisit');
  const settled=reviewChanges(back.memory,back.topics,back.topics,back.memory.reviews.map(c=>verify(c)));
  assert.equal(settled[0].progress,'negative');
  assert.equal(settled[0].question.quote,question);
  assert.equal(settled[0].status,'covered');
  assert.deepEqual(rankHints([prompt],settled,back.memory,[],[],''),[]);
});

test('explicit follow-ups bypass silence but respect pins, closed topics and echoes',()=>{
  const ask={kind:'ask',text:'How will we measure the result?'};
  const pin={kind:'reply',text:'I can help.'};
  const old={kind:'clarify',id:'closed',text:'Is it Monday?'};
  const echo={kind:'ask',text:'Was it approved?'};
  for(const phase of ['waiting','listening','tangent']){
    const state=restoreConversation({phase,pins:[pin]});
    const counts={};
    const rank=invited=>rankHints([ask,pin,old,echo],[],state,[],[hintKey(echo.text)],'',false,{invited,counts});
    assert.deepEqual(rank(false),[]);
    assert.equal(counts.quiet,4);
    assert.deepEqual(rank(true),[ask]);
    assert.equal(counts.inactive,1);
    assert.equal(counts.duplicates,2);
  }
});

test('a passive listener follows a new presentation without inheriting the last inferred goal',()=>{
  const story=turnBatch(meetingTurns('[00:01] Rozmówcy · We are planning the workshop.'),null);
  const state=restoreConversation({purpose:'Fix a printer',focus:'Printer'});
  const change={phase:'listening',changes:[],focus:'Workshop'};
  const run=(b,goal)=>mergeAnalysis(state,[],[],b,change,goal).memory.purpose;
  assert.equal(run(story,''),'Workshop');
  assert.equal(run(story,'Keep the equipment running'),'Fix a printer');
  assert.equal(run(batch,''),'Fix a printer');
});

test('a meeting goal does not turn overheard dialogue into an agenda',()=>{
  const story=turnBatch(meetingTurns('[00:01] Rozmówcy · Nate is waiting.'),null);
  const change={...open('Nate'),asked:null,quote:'Nate is waiting.'};
  for(const phase of ['discussion','listening','tangent']){
    const result=mergeAnalysis(restoreConversation(),[],[],story,{phase,changes:[change]},'Plan the release');
    assert.deepEqual(result.topics,[]);
    const checks=result.memory.reviews.map(r=>({...verify(r),relevant:false}));
    assert.deepEqual(reviewChanges(result.memory,[],[],checks),[]);
    if(phase!=='discussion')assert.equal(result.memory.reviews.length,0);
  }
  assert.equal(mergeAnalysis(restoreConversation(),[],[],story,{phase:'discussion',changes:[change]},'').memory.reviews.length,0);
});

test('manual changes win during both passes, ungrounded changes are dropped',()=>{
  const base=apply([open('Schema')]),before=base.topics,manual=[{...before[0],status:'deferred'}];
  const action={phase:'discussion',changes:[answer('Schema')]};
  assert.deepEqual(mergeAnalysis(base.memory,manual,before,batch,action,'').topics,manual);
  const result=mergeAnalysis(base.memory,before,before,batch,action,'');
  const checks=result.memory.reviews.map(c=>verify(c));
  assert.deepEqual(reviewChanges(result.memory,manual,before,checks),manual);
  assert.deepEqual(reviewChanges(result.memory,[],before,checks),[]);
  assert.deepEqual(apply([{...open('Design'),quote:'Invented words'}]).topics,[]);
  assert.deepEqual(apply([{...open('Design'),turn:20}]).topics,[]);
});

test('resume skips old turns and a correction reopens stale automatic evidence only',()=>{
  const snapshot=JSON.parse(JSON.stringify(batch.cursor));
  assert.equal(turnBatch(turns,snapshot),null);
  const corrected=meetingTurns(transcript.replace('PostgreSQL','MySQL'));
  assert.equal(turnBatch(corrected,snapshot).start,1);
  const initial=apply([answer('Schema')]).memory.reviews[0];
  assert.equal(reconcileEvidence([initial],corrected)[0].status,'open');
  assert.equal(reconcileEvidence([{...initial,manual:true}],corrected)[0].status,'covered');
  const long=meetingTurns(Array.from({length:400},(_,i)=>'['+i+':02] Ja · '+question).join('\n'));
  let count=0,cursor=null;
  for(let b=turnBatch(long,cursor);b;b=turnBatch(long,cursor)){
    assert.equal(b.firstNew,count);
    count+=b.end-b.start;
    cursor=b.cursor;
  }
  assert.equal(count,long.length);
});

test('Teams bulk relabels preserve the cursor and refresh existing evidence',()=>{
  const text=transcript+'\n[50:00] Adam · I also use MySQL.';
  const base=turnBatch(meetingTurns(text),null);
  const candidate=apply([answer('Database products')]).memory.reviews[0];
  const saved=[candidate,{...candidate,id:'mysql',evidence:{index:2,time:'50:00',speaker:'Adam',quote:'MySQL'}}];
  for(const name of ['Rozmówcy','Ewa (?)','Ewa']){
    const relabelled=meetingTurns(text.replaceAll('Adam',name));
    assert.equal(turnBatch(relabelled,base.cursor),null);
    const items=reconcileEvidence(saved,relabelled);
    assert(items.every(t=>t.status==='covered' && t.evidence.speaker===name));
    assert.equal(items[0].asked.speaker,'Ja');
    assert.equal(items[0].known,candidate.known);
    const appended=meetingTurns(text.replaceAll('Adam',name)+'\n[50:02] Ja · OK.');
    assert.equal(turnBatch(appended,base.cursor).start,3);
  }
});

test('streamed hints are complete, distinct, linked and ranked',()=>{
  const result=apply(topics.map(open)),[a,b,c]=result.topics;
  const hints=[{kind:'ask',topic:a.id,text:'Which databases do you use?'},{kind:'reply',text:'Let me check.'},
    {kind:'clarify',topic:b.id,text:'Can you give an example?'},{kind:'revisit',topic:c.id,text:'And indexes?'}];
  const raw=hints.map(h=>JSON.stringify(h)).join('\n');
  const parsed=hintRecords(raw+'\n{"ch',true);
  assert.equal(parsed.hints.length,4);
  const state=result.memory;
  const rank=(list,prior=[])=>rankHints(list,result.topics,state,prior,recentQuestions(transcript),'');
  const shown=rank(parsed.hints);
  assert.deepEqual(shown.map(h=>h.kind),['reply','clarify','revisit']);
  state.dismissed=[hintKey('And indexes?')];
  assert.equal(rank(parsed.hints,shown).length,2);
  assert.equal(hintRecords('{"checks":[]}').valid,true);
  assert.equal(hintRecords('{"text":').valid,false);
  assert.equal(readAnalysis('{"phase":"waiting","changes":[]}').phase,'waiting');
  assert.equal(readAnalysis('Analysis: {"phase":"Discussion","changes":[]} Done.').phase,'discussion');
  assert.equal(readAnalysis('{"phase":"waiting"'),null);
  assert.equal(readAnalysis('[]'),null);
});

test('filter repeated actions across pins, history, dismissals and a stream without silencing a topic',()=>{
  const {topics,memory}=apply([open('Release')]),id=topics[0].id;
  const pin={id,kind:'ask',text:'Who signs off?',intent:'release-approver'};
  const when={id,kind:'ask',text:'When do we ship?',intent:'release-date'};
  const rollback={id,kind:'ask',text:'Who handles rollback?',intent:'rollback-owner'};
  memory.pins=[pin];
  const proposals=[{...pin,text:'Whose approval do we need?',intent:'Release approver'},
    {kind:'reply',text:'WHO signs off!'},when,{...when,text:'What is the release date?'},rollback,
    {kind:'suggest',text:'Could you please confirm the budget?'}];
  const rank=(echoes=[])=>rankHints(proposals,topics,memory,[],echoes,id);
  assert.deepEqual(rank([{text:'Confirm the budget.'}]),[when,rollback]);
  memory.dismissed=[hintKey('Confirm the budget.')];
  assert.deepEqual(rank([{text:'Who can revert?',intent:'rollback-owner'}]),[when]);
  assert.deepEqual(rankHints([],topics,memory,[when],[],''),[]);
  assert.deepEqual(memory.pins,[pin]);
});

test('a natural return can revisit a past intent while a visible pin still wins',()=>{
  const {topics,memory}=apply([open('Release')]),id=topics[0].id;
  const prior={id,kind:'ask',text:'Who signs off?',intent:'release-approver'};
  const next={...prior,text:'Whose approval do we need?'};
  memory.history=[prior];
  const rank=h=>rankHints([h],topics,memory,[],[],'');
  assert.deepEqual(rank(next),[]);
  assert.equal(rank({...next,kind:'revisit'}).length,1);
  memory.phase='return';
  memory.dismissed=[hintKey(prior.text)];
  assert.deepEqual(rank(next),[next]);
  assert.deepEqual(rank(prior),[]);
  memory.pins=[prior];
  assert.deepEqual(rank(next),[]);
});

test('model lifetime bands, legacy defaults and invalid values',()=>{
  assert.deepEqual(hintLifetime({}),{importance:'normal',ttl_s:120});
  assert.equal(hintLifetime({ttl_s:3}).ttl_s,60);
  assert.equal(hintLifetime({importance:'high',ttl_s:'400'}).ttl_s,400);
  assert.equal(hintLifetime({ttl_s:' '}).ttl_s,120);
  assert.equal(hintLifetime({importance:'high',ttl_s:12}).ttl_s,180);
  assert.equal(hintLifetime({importance:'low',ttl_s:130}).ttl_s,119);
  assert.equal(hintLifetime({importance:'normal',ttl_s:165.4}).ttl_s,165);
  assert.equal(hintLifetime({ttl_s:1e10}).ttl_s,600);
  assert.equal(hintLifetime({importance:'unlikely',ttl_s:'x'}).ttl_s,120);
});

test('a refresh keeps its slot, leaves other timers alone and respects a concurrent dismissal',()=>{
  const first={kind:'suggest',intent:'owner',text:'Choose a lead.',importance:'high',ttl_s:240,started:0};
  const second={kind:'suggest',intent:'scope',text:'Define the scope.',started:1};
  const snapshot=[first,second];
  const memory=restoreConversation({history:snapshot});
  const raw='{"kind":"suggest","update":0,"intent":"owner","text":"Pick an owner."}\n'+
    '{"kind":"remind","text":"Schedule a review.","importance":"low","ttl_s":70}';
  const fresh=rankHints(hintRecords(raw).hints,[],memory,snapshot,[],'',false,{refresh:true});
  const {next,added}=mergeHints(snapshot,snapshot,fresh,1000);
  assert.deepEqual(next.map(h=>h.text),['Pick an owner.',second.text,'Schedule a review.']);
  assert.equal(next[0].ttl_s,240);
  assert.equal(next[0].started,1000);
  assert.equal(next[1],second);
  assert.equal(next[2].ttl_s,70);
  assert.equal(added.length,2);
  assert.deepEqual(mergeHints([second],snapshot,fresh,2000).next.map(h=>h.text),[second.text,'Schedule a review.']);
  const renewed=mergeHints(next,next,[{...first,text:next[0].text}],3000);
  assert.equal(renewed.next.length,3);
  assert.equal(renewed.added.length,0);
  assert.equal(renewed.next[0].started,3000);
  assert.deepEqual(mergeHints(next,next,[],5000).next,next);
});

test('standalone hints need a valid index and evidence from a new turn to retire',()=>{
  const h={kind:'reply',text:'Ask about the owner.'};
  const data={firstNew:1,turns:[{index:0,text:'Who owns this?'},{index:1,text:'Anna owns the tests.'}]};
  const update={index:0,turn:1,quote:'Anna owns the tests'};
  assert.deepEqual([...addressedHints([h],data,[update])],[h]);
  assert.equal(addressedHints([h],data,[null,{...update,index:5},{...update,quote:'fake'},
    {...update,turn:0,quote:'Who owns'}]).size,0);
});

test('pin snapshots round-trip and legacy topic pins recover the last known wording',()=>{
  const h={id:'a',kind:'ask',text:'Who owns the test?',why:'Owner needed',intent:'test-owner'};
  const second={...h,text:'When is the test?',intent:'test-date'};
  const state=restoreConversation({pins:[h,second],dismissed:['something else']});
  assert.deepEqual(restoreConversation(JSON.parse(JSON.stringify(state))).pins,[h,second]);
  assert.deepEqual(restoreConversation({pins:['a','missing'],history:[h,second]}).pins,[second]);
  assert.deepEqual(restoreConversation({pins:['a'],history:[h],dismissed:[hintKey(h.text)]}).pins,[]);
  const standalone={...h,id:'',kind:'reply',text:'Here is the plan. '.repeat(12).trim()};
  const items=[{id:'a',title:standalone.text.slice(0,180).trim()}];
  assert.deepEqual(restoreConversation({pins:['a'],history:[standalone]},items).pins,[{...standalone,id:'a'}]);
  assert.equal(restoreConversation({pins:['a']},items).pins[0].text,items[0].title);
});
