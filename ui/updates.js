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
    $('updateLabel').textContent=version?'Pobierz '+version:'Aktualizacje';
    $('newVersion').hidden=install.hidden=!version;
    $('newVersion').textContent=version?'Dostępna '+version:'';
  }
  async function check(){
    if(checking || installing || recording || locked)return;
    checking=true;
    $('checkUpdate').disabled=install.disabled=true;
    message.textContent='Sprawdzam wydania na GitHubie…';
    try {
      const {current,available,error}=await invoke('check_update');
      $('currentVersion').textContent='Minuta '+current;
      if(error)throw error;
      showVersion(available);
      message.textContent=version
        ?'Minuta pobierze i sprawdzi nowy program, a następnie uruchomi się ponownie. Zapisane spotkania i ustawienia pozostaną na miejscu. Niezapisane szkice zostaną utracone.'
        :'Masz aktualną wersję. Minuta sprawdza GitHuba przy uruchomieniu i co 6 godzin.';
    }catch(error){
      message.textContent=String(error)+(version?' Przed instalacją ponownie sprawdzę dostępność tej wersji.':'');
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
      message.textContent='Poczekaj na zakończenie odpowiedzi lub notatki.';
      return;
    }
    setInstalling(true);
    message.textContent='Pobieram wersję '+version+' i sprawdzam sumę SHA-256…';
    try{
      await savingTopics;
      await invoke('install_update',{version});
      message.textContent='Uruchamiam ponownie Minutę…';
    }catch(error){
      message.textContent=String(error);
      setInstalling(false);
    }
  };
  check();
  setInterval(()=>{if(!dialog.open)check();},6*60*60*1000);
}
