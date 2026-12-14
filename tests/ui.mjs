import { chromium } from 'playwright';
import { strict as assert } from 'node:assert';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';

const server=createServer(async (req,res)=>{
  const name=req.url==='/'?'index.html':req.url.slice(1);
  if(!['index.html','app.js','preferences.js','theme.js','style.css'].includes(name)){res.writeHead(404).end();return}
  res.setHeader('Content-Type',(name.endsWith('.js')?'text/javascript':name.endsWith('.css')?'text/css':'text/html')+'; charset=utf-8');
  res.end(await readFile('ui/'+name));
});
const browser=await chromium.launch({executablePath:process.env.MINUTA_TEST_BROWSER});
try {
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
  const page=await browser.newPage({viewport:{width:1100,height:820},colorScheme:'dark'});
  const failures=[];
  page.on('pageerror',e=>failures.push(e.message));
  page.setDefaultTimeout(4500);
  await page.addInitScript(()=>{
    const id='20261214120000999';
    const transcript='[00:02] Ewa · Can we ship on Friday?\n[00:06] Ja · Jasne, zrobimy deploy po testach.';
    let summary='',done=false;
    const costs={speech:'gpt-live-transcribe',audio_ms:[3500,8500],audio_usd:0.0034,llm_usd:0.005,missing:0,
      tasks:[{mode:'hint',model:'claude-haiku-5-5',usd:0.001,missing:0,calls:2,input:5000,cached:0,output:1000},
             {mode:'summary',model:'gemini-4-neon',usd:0.004,missing:0,calls:1,input:1000,cached:0,output:67}]};
    window.calls=[];
    window.__TAURI__={core:{Channel:class {},invoke:async (command,args)=>{
      const {onDelta,...plain}=args||{};
      if(command!=='meter') window.calls.push(structuredClone({command,args:plain}));
      switch(command){
        case 'teams_test':
          if(args.action==='stop')return null;
          if(!window.panel)return {status:'no_panel',windows:1,rows:[]};
          return {status:window.stale?'stale':'active',windows:1,read_ms:300,age_ms:window.stale?16000:300,
            rows:[{name:'Jan',time:'09:01',text:'When do we ship?'},{name:'Ewa',time:'09:02',text:'Wdrożenie planujemy na piątek.'}],
            matched:!window.stale && args.phrase==='Wdrożenie planujemy'?'Ewa':null};
        case 'accounts':return {personal:['Windows','ENV','Windows'],work:['ENV','',''],whisper:true};
        case 'list_models':{
          if(args.account==='work')return ['gpt-work-only'];
          if(args.service==='gemini' && window.breakGoogle)throw Error('HTTP 503');
          return {
            openai:['gpt-6.3-astra','gpt-6-luna','gpt-5.4-mini','gpt-6.2-sol','gpt-6.1-terra'],
            claude:['claude-opus-5-5','claude-haiku-5-5','claude-sonnet-5-5'],
            gemini:['gemini-4-carbon','gemini-4-neon','gemini-4-hydrogen']
          }[args.service];
        }
        case 'history':return done?[{id,title:'Release plan',duration:15000,manual:'Notatka'}]:[];
        case 'devices':return [['default-mic','Domyślny mikrofon',true],['mic2','Mikrofon USB',true],['default-output','Domyślne wyjście',false],['abc','Headset',false]];
        case 'save_key':
        case 'forget_key':
        case 'switch_audio':
        case 'vocabulary':return;
        case 'start':return id;
        case 'meter':return {costs,speaker:'Ewa',revision:2,text:args.revision===2?null:transcript,preview:'Rozmówcy · What about rollback…',levels:[0.1,0.2],ms:12500,
          suggestions:args.revision===2?null:[{kind:'language',value:'de',confident:true},{kind:'term',value:'Kubernetes',confident:true},{kind:'term',value:'GUI',confident:false},{kind:'term',value:'GitOps',confident:false}]};
        case 'record_timing':{
          const task=costs.tasks.find(t=>t.mode===args.mode);
          if(!task)return;
          const last=args.sample;
          const t=task.timing??={count:0,auto:0,wait_ms:0,first_ms:0,total_ms:0,max_first_ms:0};
          t.last=last;t.count++;t.auto+=Number(last.wait_ms!==null);
          t.wait_ms+=last.wait_ms||0;t.first_ms+=last.first_ms;t.total_ms+=last.total_ms;
          t.max_first_ms=Math.max(last.first_ms,t.max_first_ms);
          return;
        }
        case 'assist':
          if(args.request.mode==='summary'){
            await new Promise(resolve=>setTimeout(resolve,240));
            return summary='### Ustalenia\n- Wdrożenie w **piątek** po testach. <img src=x>';
          }
          if(args.request.mode==='ask')return 'W piątek.';
          await new Promise(resolve=>setTimeout(resolve,120));
          onDelta.onmessage('Dopytaj');
          if(!window.finishHint)await new Promise(resolve=>window.finishHint=resolve);
          await new Promise(resolve=>setTimeout(resolve,140));
          return 'Dopytaj, kto podejmie decyzję o wycofaniu zmian.';
        case 'pause':return;
        case 'stop':done=true;return {error:null,suggestions:[{kind:'term',value:'Terraform',confident:true}]};
        case 'open_meeting':return {summary,transcript,costs};
        case 'spending':return [{id,title:'Release plan',duration:15000,costs},{id:'20261101120000000',title:'Budżet',duration:45000,costs:{...costs,missing:1}},{id:'20261101100000000',title:'Starsze spotkanie',costs:null}];
        default:throw Error(command);
      }
    }}};
  });
  await page.goto('http://127.0.0.1:'+server.address().port);
  const el=id=>page.locator('#'+id);
  const tool=name=>el(name+'Title');
  const close=()=>page.keyboard.press('Escape');
  await page.waitForSelector('#outputs input[value=abc]',{state:'attached'});
  assert.equal(await el('account').inputValue(),'personal');
  assert.equal(await page.evaluate(()=>window.calls.filter(c=>c.command==='list_models').length),3);
  assert(await el('record').isEnabled());
  const before=await page.evaluate(()=>window.calls.length);
  await el('testTeams').click();
  await page.getByText('Nie widzę panelu transkrypcji').waitFor();
  await page.evaluate(()=>window.panel=true);
  await el('testPhrase').fill('Wdrożenie planujemy');
  await page.getByText('Dopasowanie · Ewa').waitFor();
  assert.equal(await el('testName').textContent(),'Ewa');
  await page.screenshot({path:'target/teams-test.png'});
  await page.evaluate(()=>window.stale=true);
  await page.getByText(/Panel widoczny · brak nowych/).waitFor();
  assert.match(await el('testMatch').textContent(),/Brak pewnego/);
  await el('testStop').click();
  await page.waitForFunction(()=>window.calls.at(-1)?.args?.action==='stop');
  assert(await page.evaluate(n=>window.calls.slice(n).every(c=>c.command==='teams_test'),before));
  assert.equal(await el('testRows').getByText(/Ewa/).count(),0);
  assert(!await page.evaluate(()=>JSON.stringify(localStorage).includes('Wdrożenie planujemy')));
  await el('settings').click();
  await el('account').selectOption('');
  assert(await el('record').isDisabled());
  await el('account').selectOption('personal');
  await el('stt').selectOption('gpt-transcribe');
  assert(await el('delay').isDisabled());
  await el('stt').selectOption('gemini-transcribe-live-1');
  const model=id=>page.locator('[data-model="'+id+'"]');
  assert.equal(await el('brain').getAttribute('value'),'gpt-6-luna');
  await el('brain').click();
  await model('gpt-5.4-mini').click();
  await el('brain').click();
  assert.equal(await el('modelSearch').inputValue(),'');
  assert.equal(await page.locator('[data-model]').count(),11);
  assert.equal(await page.evaluate(()=>window.calls.filter(c=>c.command==='list_models').length),3);
  assert.equal(await model('gpt-5.4-mini').getAttribute('aria-pressed'),'true');
  await page.screenshot({path:'target/catalog.png'});
  await el('catalogFilters').getByText('Gemini').click();
  assert.equal(await page.locator('[data-model]').count(),3);
  await el('catalogFilters').getByText('Wszystkie').click();
  await page.evaluate(()=>window.breakGoogle=true);
  await el('refreshModels').click();
  await page.getByText(/HTTP 503/).waitFor();
  assert(await model('gemini-4-neon').isVisible());
  await page.evaluate(()=>window.breakGoogle=false);
  await el('modelSearch').fill('haiku');
  await el('modelSearch').press('Enter');
  await el('writer').click();
  assert.equal(await el('modelSearch').inputValue(),'');
  await el('modelSearch').fill('gemini-custom-id');
  await el('modelSearch').press('Enter');
  assert.equal(await el('writer').getAttribute('value'),'gemini-custom-id');
  await el('writer').click();
  await model('gemini-4-neon').click();
  assert.equal(await el('brain').getAttribute('value'),'claude-haiku-5-5');
  await page.screenshot({path:'target/models.png'});
  await el('stt').selectOption('gpt-live-transcribe');
  await tool('keys').click();
  assert(await el('modelsPanel').isVisible());
  assert.equal(await tool('keys').getAttribute('aria-expanded'),'true');
  await page.screenshot({path:'target/keys.png'});
  const field=page.getByLabel('Klucz Gemini');
  await field.fill('sample-test-value');
  await field.press('Enter');
  await page.getByText('Zapisano w Windows.').waitFor();
  assert.equal(await field.inputValue(),'');
  assert(!await page.evaluate(()=>JSON.stringify(localStorage).includes('sample-test-value')));
  await field.fill('sample-unsaved');
  await tool('keys').click();
  assert.equal(await field.inputValue(),'');
  assert(await el('modelsPanel').isVisible());
  await tool('terms').click();
  await el('languageSearch').fill('franc');
  await page.getByRole('option',{name:/francuski/}).click();
  await el('termInput').fill('GitLab, Argo CD');
  await el('termInput').press('Enter');
  await page.screenshot({path:'target/settings.png'});
  await close();
  assert(!await el('terms').isVisible());
  assert(await el('modelsPanel').isVisible());
  await tool('models').click();
  await el('settings').click();
  assert(!await el('dock').isVisible());
  await el('title').fill('Release plan');
  await el('sound').click();
  await page.locator('#outputs input[value=abc]').check();
  await page.screenshot({path:'target/audio.png'});
  await el('applyAudio').click();
  await page.screenshot({path:'target/home.png'});
  await el('record').click();
  await page.waitForFunction(()=>document.querySelector('#hint').textContent.includes('Dopytaj'));
  assert.equal(await el('hint').textContent(),'Dopytaj');
  await page.evaluate(()=>window.finishHint());
  await page.waitForFunction(()=>document.querySelector('#hint').textContent.includes('decyzję'));
  assert.match(await el('captions').innerText(),/deploy/);
  assert.match(await el('preview').innerText(),/rollback/);
  assert.match(await el('speaker').innerText(),/Ewa/);
  await el('sound').click();
  await page.locator('#microphones input[value=mic2]').check();
  await el('applyAudio').click();
  assert.match(await el('suggestions').innerText(),/Dodać do słownika/);
  await page.screenshot({path:'target/suggestion.png'});
  await el('suggestions').getByRole('button',{name:'Pomiń GUI'}).click();
  await el('suggestions').getByRole('button',{name:'Dodaj GitOps'}).click();
  assert.doesNotMatch(await el('keywords').textContent(),/GUI/);
  await el('pause').click();
  await page.getByText('Wznów',{exact:true}).click();
  await el('editPrompts').click();
  await el('hintTime').selectOption('5');
  await el('summaryTime').selectOption('40');
  await el('hintPrompt').fill('Zapytaj o testy');
  await el('question').fill('Kiedy?');
  assert(await el('promptsPanel').isVisible());
  assert(!await page.locator(':modal').count());
  const width=await el('dock').evaluate(e=>e.offsetWidth);
  await el('splitter').press('ArrowLeft');
  assert.equal(await el('dock').evaluate(e=>e.offsetWidth),width+20);
  const bounds=await el('splitter').boundingBox();
  await page.mouse.move(bounds.x+3,bounds.y+50);
  await page.mouse.down();
  await page.mouse.move(bounds.x+33,bounds.y+50);
  await page.mouse.up();
  assert(await el('dock').evaluate(e=>e.offsetWidth)<width);
  await page.screenshot({path:'target/docked.png'});
  await tool('terms').click();
  await page.setViewportSize({width:1440,height:1000});
  await el('question').focus();
  await page.screenshot({path:'target/independent-panels.png'});
  const split=page.locator('#panels .divider');
  const topHeight=()=>el('termsPanel').evaluate(e=>e.offsetHeight);
  const equalHeight=await topHeight();
  const pos=await split.boundingBox();
  await page.mouse.move(pos.x+80,pos.y+4);
  await page.mouse.down();
  await page.mouse.move(pos.x+80,pos.y+74);
  await page.mouse.up();
  assert(Math.abs(await topHeight()-equalHeight-70)<2);
  await split.press('ArrowUp');
  assert(await topHeight()<equalHeight+70);
  await split.dblclick();
  assert.equal(await topHeight(),equalHeight);
  assert(await el('hintPrompt').isVisible());
  assert(await el('languageSearch').isVisible());
  assert(await page.evaluate(()=>{
    const buttons=[...document.querySelectorAll('.setting [data-fold]')].map(e=>e.getBoundingClientRect());
    return buttons.length===4 && buttons.every((b,i)=>!i || b.top>=buttons[i-1].bottom);
  }));
  await el('promptsTitle').click();
  assert(!await el('hintPrompt').isVisible());
  assert.equal(await split.count(),0);
  assert(await el('languageSearch').isVisible());
  await el('settings').click();
  assert(!await el('dock').isVisible());
  await el('settings').click();
  assert.equal(await el('promptsTitle').getAttribute('aria-expanded'),'false');
  await el('promptsTitle').click();
  assert.equal(await el('hintPrompt').inputValue(),'Zapytaj o testy');
  await el('sound').click();
  assert.equal(await page.locator('#panels dialog[open]:not(.folded)').count(),3);
  await close();
  assert(!await el('audioPanel').isVisible());
  await tool('terms').click();
  await page.setViewportSize({width:1100,height:820});
  await close();
  assert(!await el('dock').isVisible());
  await el('hintNow').click();
  await el('ask').click();
  await page.getByText('W piątek.',{exact:false}).first().waitFor();
  await page.waitForFunction(()=>document.querySelector('#summary').innerText.includes('Wdrożenie'),null,{timeout:13000});
  await page.locator('main').evaluate(e=>e.scrollTop=0);
  await page.screenshot({path:'target/live.png'});
  assert.equal(await page.locator('#summary strong').innerText(),'piątek');
  assert.equal(await page.locator('#summary img').count(),0);
  await page.evaluate(()=>{
    document.querySelector('#captions').textContent=('[00:02] Ewa · Kiedy planujemy wdrożenie?\n[00:06] Ja · W piątek, po zakończeniu testów.\n').repeat(150);
    const box=document.querySelector('#summary');
    box.replaceChildren();
    appendSummary(box,'### Ustalenia\n- Testy zakończymy do czwartku.\n- **Wdrożenie** w piątek po testach.\n### Zadania\n- Przygotować plan wycofania zmian.\n'.repeat(20));
  });
  for(const [width,height] of [[1440,1000],[760,600],[1100,820]]){
    await page.setViewportSize({width,height});
    if(width===1440)await page.screenshot({path:'target/long.png'});
    const layout=await page.evaluate(()=>{
      const box=selector=>document.querySelector(selector).getBoundingClientRect();
      const scrolls=selector=>{
        const node=document.querySelector(selector);
        return node.scrollHeight>node.clientHeight && node.clientHeight>0;
      };
      return {clear:['.right','.panes>.pane'].every(sel=>box(sel).bottom<box('#questionForm').top),
        transcript:scrolls('#scroll'),summary:scrolls('#summary'),visible:box('#questionForm').bottom<=innerHeight};
    });
    assert.deepEqual(layout,{clear:true,transcript:true,summary:true,visible:true});
  }
  assert.match(await el('liveCost').innerText(),/0,0084 USD/);
  assert.match(await el('liveCost').innerText(),/2,419 USD\/h/);
  await el('hintStats').click();
  assert.match(await el('costContent').innerText(),/Pierwszy tekst/);
  assert.match(await el('costContent').innerText(),/Mikrofon · wysłano/);
  assert.match(await el('costContent').innerText(),/Pomiary: 2/);
  await el('pause').click();
  await el('pause').click();
  assert(await el('costPanel').isVisible());
  await close();
  await el('liveCost').click();
  await page.getByText('Podpowiedzi × 2').waitFor();
  assert.match(await el('costContent').innerText(),/Tokeny wejścia 5000/);
  await page.screenshot({path:'target/costs.png'});
  await page.setViewportSize({width:760,height:600});
  await page.screenshot({path:'target/docked-compact.png'});
  assert(await el('questionForm').evaluate(e=>e.getBoundingClientRect().bottom<=innerHeight));
  for(const selector of ['main','#costPanel']){
    assert(await page.locator(selector).evaluate(e=>e.scrollWidth<=e.clientWidth),selector);
  }
  await page.setViewportSize({width:1440,height:1000});
  await page.screenshot({path:'target/metrics.png'});
  await page.setViewportSize({width:1100,height:820});
  await close();
  const calls=await page.evaluate(()=>window.calls);
  const params=calls.find(c=>c.command==='start').args;
  const samples=calls.filter(c=>c.command==='record_timing'&&c.args.mode==='hint').map(c=>c.args.sample);
  assert.equal(samples[0].wait_ms,0);
  assert(samples[0].first_ms<samples[0].total_ms);
  assert.equal(samples[1].wait_ms,null);
  const summarySample=calls.find(c=>c.command==='record_timing'&&c.args.mode==='summary').args.sample;
  assert.equal(summarySample.first_ms,summarySample.total_ms);
  assert.deepEqual(params.ids,['default-mic','default-output','abc']);
  assert(calls.some(c=>c.command==='switch_audio'&&c.args.ids.includes('mic2')));
  assert(calls.some(c=>c.command==='vocabulary' && c.args.languages.includes('de') && c.args.keywords.includes('Kubernetes') && c.args.keywords.includes('GitOps')));
  assert(calls.some(c=>c.args?.request?.model==='claude-haiku-5-5'));
  assert(calls.some(c=>c.args?.request?.model==='gemini-4-neon'));
  assert.equal(calls.filter(c=>c.command==='list_models').length,7);
  assert.equal(params.settings.account,'personal');
  assert.deepEqual(params.settings.languages,['pl','en','fr']);
  assert.deepEqual(params.settings.keywords,['GitLab','Argo CD']);
  assert(calls.some(c=>c.args?.request?.prompt==='Zapytaj o testy'));
  assert.equal(calls.filter(c=>c.args?.request?.mode==='summary').length,1);
  await el('stop').click();
  await el('full').click();
  assert.match(await el('text').innerText(),/Friday/);
  await el('brief').click();
  assert.match(await el('text').innerText(),/Wdrożenie/);
  assert.match(await el('savedCost').innerText(),/0,0084 USD/);
  assert.match(await el('savedCost').innerText(),/2,016 USD\/h/);
  await el('spending').click();
  assert.match(await el('costContent').innerText(),/0,0168 USD/);
  assert.match(await el('costContent').innerText(),/1,008 USD\/h/);
  assert.match(await el('costContent').innerText(),/Suma częściowa/);
  await el('period').selectOption('202612');
  assert.match(await el('costContent').innerText(),/0,0084 USD/);
  assert.doesNotMatch(await el('costContent').innerText(),/Budżet/);
  await close();
  await el('new').click();
  await page.setViewportSize({width:760,height:600});
  await el('record').waitFor();
  await el('theme').click();
  await page.addInitScript(()=>window.breakGoogle=true);
  await page.reload();
  await el('languageQuick').click();
  assert.equal(await el('hintTime').inputValue(),'5');
  assert.equal(await el('summaryTime').inputValue(),'40');
  assert.match(await el('keywords').innerText(),/Kubernetes/);
  assert.match(await el('keywords').innerText(),/Terraform/);
  assert.match(await el('languages').innerText(),/niemiecki/);
  assert.equal(await page.locator('html').getAttribute('class')||'','');
  await tool('models').click();
  await tool('keys').click();
  await tool('prompts').click();
  assert.equal(await page.locator('#panels dialog[open]:not(.folded)').count(),4);
  for(const name of ['models','terms','prompts','keys']){
    const pane=el(name+'Panel');
    await pane.scrollIntoViewIfNeeded();
    assert(await pane.evaluate(e=>e.scrollWidth<=e.clientWidth),name);
  }
  await tool('keys').click();
  await tool('prompts').click();
  assert.equal(await el('writer').getAttribute('value'),'gemini-4-neon');
  await el('writer').click();
  assert(await el('termsPanel').isVisible());
  assert.equal(await model('gemini-4-neon').getAttribute('aria-pressed'),'true');
  assert(await model('gpt-6.3-astra').isVisible());
  assert.match(await el('catalogStatus').innerText(),/HTTP 503/);
  await close();
  await el('account').selectOption('work');
  await el('writer').click();
  assert(await model('gpt-work-only').isVisible());
  assert.equal(await model('gemini-4-neon').count(),0);
  assert.equal(await page.locator('[data-model]').count(),1);
  await close();
  await el('account').selectOption('personal');
  assert.equal(await el('writer').getAttribute('value'),'gemini-4-neon');
  await el('writer').click();
  assert.equal(await model('gpt-work-only').count(),0);
  await close();
  await el('stt').selectOption('whisper');
  await el('analysis').uncheck();
  await el('account').selectOption('');
  await close();
  await tool('terms').click();
  await el('settings').click();
  assert(await el('record').isEnabled());
  await page.screenshot({path:'target/compact.png'});
  assert(await page.locator('main').evaluate(e=>e.scrollWidth<=e.clientWidth));
  assert.deepEqual(failures,[]);
  console.log('OK: background catalogs, profile isolation, key refresh, cached fallback, settings, captions, AI, audio switching, pause, stop, history and compact layout');
} finally { await browser.close();server.close(); }
