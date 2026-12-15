'use strict';

function bindUpdates(){
  const dialog=$('updatePanel'), message=$('updateMessage'), install=$('installUpdate');
  let version=null, checking=false, installing=false;

  function setInstalling(value){
    installing=value;
    dialog.setAttribute('closedby',value?'none':'closerequest');
    for(const button of dialog.querySelectorAll('button'))button.disabled=value;
  }
  function showVersion(next){
    version=next;
    $('updates').classList.toggle('available',!!version);
    $('updateLabel').textContent=version?localize('Download ')+version:localize('Updates');
    $('newVersion').hidden=install.hidden=!version;
    $('newVersion').textContent=version?localize('Available ')+version:'';
  }
  async function check(){
    if(checking || installing || recording || locked)return;
    checking=true;
    $('checkUpdate').disabled=install.disabled=true;
    message.textContent=localize('Checking GitHub releases…');
    try {
      const {current,available,error}=await invoke('check_update');
      $('currentVersion').textContent='Minuta '+current;
      if(error)throw error;
      showVersion(available);
      message.textContent=version
        ?localize('Minuta will download and verify the update, then restart. Your saved meetings and settings will stay in place. Unsaved drafts will be lost.')
        :localize('You’re up to date. Minuta checks GitHub at startup and every 6 hours.');
    }catch(error){
      message.textContent=String(error)+(version?localize(' Minuta will check this version again before installing.'):'');
    }finally{
      checking=false;
      $('checkUpdate').disabled=install.disabled=false;
    }
  }
  $('updates').onclick=()=>dialog.showModal();
  $('closeUpdate').onclick=()=>dialog.close();
  // Older WebView2 builds may ignore closedby and force-close after a second Escape.
  document.addEventListener('keydown',e=>{
    if(installing && e.key==='Escape')e.preventDefault();
  });
  dialog.oncancel=e=>{if(installing)e.preventDefault();};
  $('checkUpdate').onclick=check;
  $('openReleases').onclick=()=>invoke('open_releases').catch(e=>{message.textContent=String(e);});
  install.onclick=async()=>{
    if(installing || checking || !version || recording || locked)return;
    if(pending.size){
      message.textContent=localize('Wait for the answer or notes to finish.');
      return;
    }
    setInstalling(true);
    message.textContent=localize('Downloading version ')+version+localize(' and checking SHA-256…');
    try{
      await savingTopics;
      await invoke('install_update',{version});
      message.textContent=localize('Restarting Minuta…');
    }catch(error){
      message.textContent=String(error);
      setInstalling(false);
    }
  };
  check();
  setInterval(()=>{if(!dialog.open)check();},6*60*60*1000);
}
