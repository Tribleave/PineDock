// SPDX-License-Identifier: MIT
// A saved, indexed profile can be opened explicitly at sign-in. Other UI
// invocations should reconnect to the running session, not start a new one.
const login = testViewport[0] === 510;
const original = window.__TAURI_INTERNALS__.invoke;
let quit = 0;
chosen = { folders: [
  { name:'Personal', path:'/', mode:'lazy', space:'1', local:'/home/example/PineDock/Personal' },
  { name:'Project', path:'/', mode:'mount', space:'2', local:'/home/example/长目录名 · Project' },
  { name:'Not mounted', path:'/', mode:'browse', space:'3' },
] };
mounted = !login;
window.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
  if (args.action === 'state') return {
    ...(await original(cmd, args)), importDrive:false, online:!login, background:true,
    last:record, hasSaved:true, openView:login ? 'login' : undefined,
  };
  if (args.action === 'quit_background') {
    ++quit;
    throw Error('fixture edit in progress');
  }
  return original(cmd, args);
};
async function checkResident() {
  for (let i=0; i<80 && !$('.setup-input input') && !$('.shell'); i++) await frame();
  await frame();
  if (login) {
    expect($('.setup-input input')?.value === record.host && !auths, 'explicit sign-in ignored');
    $('.about summary').click();
    await frame();
    expect($('.about-panel').textContent.includes('退出 PineDock'), 'no quit while signed out');
  } else {
    expect($('.profile').textContent.includes('后台运行'), 'session state missing');
    expect(!$('.sync-task, .quota, .recovery-link'), 'empty indicators visible');
    const buttons = [...document.querySelectorAll('.local-folders button')];
    expect(buttons.length===2 && buttons[1].title.includes('按需只读'), 'wrong mounted folders');
    buttons[1].click();
    await frame();
    expect(opened.length===1 && opened[0].folder===1 && !opened[0].path, 'wrong folder opened');
    window.dispatchEvent(new CustomEvent('pinedock-view',{detail:'mount'}));
    await frame();
    expect($('.mapping-dialog'), 'tray request did not open the folder manager');
    window.dispatchEvent(new CustomEvent('pinedock-view',{detail:'login'}));
    await frame();
    expect($('.mapping-dialog') && !$('.onboarding'), 'lost dialog to tray activation');
    $('.dialog .close').click();
    await frame();
    $('.profile').click();
    await frame();
    const exit = [...document.querySelectorAll('.popup button')].find(b => b.textContent.includes('退出 PineDock'));
    expect(exit, 'no quit action');
    exit.click();
    await frame();
    expect(quit===1 && $('.shell') && document.body.innerText.includes('fixture edit in progress'), 'blocked quit');
  }
  document.title = 'OK background actions ' + innerWidth;
}
checkResident().catch(e => { document.title='ERROR ' + e.message; });
