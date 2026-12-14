import { chromium } from 'playwright';
import { strict as assert } from 'node:assert';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';

const server=createServer(async (req,res)=>{
  const name=req.url==='/'?'index.html':req.url.slice(1);
  if(!['index.html','app.js','style.css'].includes(name)){res.writeHead(404).end();return}
  res.setHeader('Content-Type',({'index.html':'text/html','app.js':'text/javascript','style.css':'text/css'})[name]+'; charset=utf-8');
  res.end(await readFile('ui/'+name));
});
const browser=await chromium.launch({executablePath:process.env.MINUTA_TEST_BROWSER});
try {
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
  const page=await browser.newPage({viewport:{width:1100,height:820}});
  const failures=[];
  page.on('pageerror',e=>failures.push(e.message));
  page.setDefaultTimeout(4500);
  await page.addInitScript(()=>{
    const id='20261214120000999';
    const transcript='[00:02] Rozmówcy · Can we ship on Friday?\n[00:06] Ja · Jasne, zrobimy deploy po testach.';
    let summary='',done=false;
    window.calls=[];
    window.__TAURI__={core:{invoke:async (command,args)=>{
      if(command!=='meter') window.calls.push({command,args});
      switch(command){
        case 'accounts':return [true,true];
        case 'history':return done?[{id,title:'Release plan',duration:15000,manual:'Notatka'}]:[];
        case 'outputs':return [['abc','Headset']];
        case 'start':return id;
        case 'meter':return {revision:2,text:args.revision===2?null:transcript,preview:'Rozmówcy · What about rollback…',levels:[0.1,0.2],ms:12500};
        case 'assist':
          if(args.request.mode==='summary')return summary='- Wdrożenie w piątek po testach.';
          if(args.request.mode==='ask')return 'W piątek.';
          return 'Dopytaj, kto podejmie decyzję o wycofaniu zmian.';
        case 'pause':return;
        case 'stop':done=true;return null;
        case 'open_meeting':return {summary,transcript};
        default:throw Error(command);
      }
    }}};
  });
  await page.goto('http://127.0.0.1:'+server.address().port);
  const el=id=>page.locator('#'+id);
  await page.waitForSelector('#device option[value=abc]',{state:'attached'});
  assert(await el('record').isDisabled());
  await el('account').selectOption('personal');
  await el('title').fill('Release plan');
  await el('device').selectOption('abc');
  await page.locator('#config summary').click();
  await el('stt').selectOption('gpt-transcribe');
  assert(await el('delay').isDisabled());
  await el('stt').selectOption('gpt-live-transcribe');
  await el('keywords').fill('GitLab, Argo CD');
  await page.locator('#config summary').click();
  await page.screenshot({path:'target/home.png'});
  await el('record').click();
  await page.waitForFunction(()=>document.querySelector('#hint').textContent.includes('Dopytaj'));
  assert.match(await el('captions').innerText(),/deploy/);
  assert.match(await el('preview').innerText(),/rollback/);
  await el('pause').click();
  await page.getByText('Wznów',{exact:true}).click();
  await el('editPrompts').click();
  await el('hintPrompt').fill('Zapytaj o testy');
  await page.locator('#prompts summary').click();
  await el('hintNow').click();
  await el('question').fill('Kiedy?');
  await el('ask').click();
  await page.getByText('W piątek.',{exact:false}).first().waitFor();
  await page.waitForFunction(()=>document.querySelector('#summary').innerText.includes('Wdrożenie'),null,{timeout:13000});
  await page.locator('main').evaluate(e=>e.scrollTop=0);
  await page.screenshot({path:'target/live.png'});
  const calls=await page.evaluate(()=>window.calls);
  const params=calls.find(c=>c.command==='start').args;
  assert.equal(params.output,'abc');
  assert.equal(params.settings.account,'personal');
  assert.deepEqual(params.settings.languages,['pl','en']);
  assert.deepEqual(params.settings.keywords,['GitLab','Argo CD']);
  assert(calls.some(c=>c.args?.request?.prompt==='Zapytaj o testy'));
  assert.equal(calls.filter(c=>c.args?.request?.mode==='summary').length,1);
  await el('stop').click();
  await el('full').click();
  assert.match(await el('text').innerText(),/Friday/);
  await el('brief').click();
  assert.match(await el('text').innerText(),/Wdrożenie/);
  await el('new').click();
  await page.setViewportSize({width:760,height:600});
  await el('record').waitFor();
  await page.locator('#config summary').click();
  assert(await page.locator('main').evaluate(e=>e.scrollWidth<=e.clientWidth));
  assert.deepEqual(failures,[]);
  console.log('OK: setup, mixed transcript, partial, prompt, auto hint and summary, manual Q&A, pause, stop, history, compact layout');
} finally { await browser.close();server.close(); }
