//! Native Windows UIA installer. Fail closed on ambiguous controls, windows or
//! package identities. No keyboard injection, preference edits, or removal.
use super::{err,Result,local_artifacts::{prepare,NAME}};
use std::{env,path::{Path,PathBuf},process::Command,thread,time::{Duration,Instant}};
use windows::{core::BSTR,Win32::{Foundation::HWND,System::Com::*,UI::{Accessibility::*,WindowsAndMessaging::*}}};
#[link(name="kernel32")]
extern "system"{
    fn OpenProcess(access:u32,inherit:i32,pid:u32)->*mut core::ffi::c_void;
    fn QueryFullProcessImageNameW(process:*mut core::ffi::c_void,flags:u32,buffer:*mut u16,size:*mut u32)->i32;
    fn CloseHandle(handle:*mut core::ffi::c_void)->i32;
}
fn process_path(pid:u32)->Option<PathBuf>{
    unsafe{
        let handle=OpenProcess(0x1000,0,pid);if handle.is_null(){return None;}
        let mut buf=vec![0u16;32768];let mut len=buf.len() as u32;
        let result=QueryFullProcessImageNameW(handle,0,buf.as_mut_ptr(),&mut len);CloseHandle(handle);
        if result==0{return None;}Some(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }
}
fn same(a:&Path,b:&Path)->bool{
    match (a.canonicalize(),b.canonicalize()){
        (Ok(a),Ok(b))=>a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()),_=>false
    }
}
struct Com;
impl Com{fn new()->Result<Self>{unsafe{CoInitializeEx(None,COINIT_MULTITHREADED).ok()?;}Ok(Self)}}
impl Drop for Com{fn drop(&mut self){unsafe{CoUninitialize();}}}
fn automation()->Result<IUIAutomation>{Ok(unsafe{CoCreateInstance(&CUIAutomation,None,CLSCTX_INPROC_SERVER)?})}
fn nodes(u:&IUIAutomation,root:&IUIAutomationElement,scope:TreeScope)->Result<Vec<IUIAutomationElement>>{
    let list=unsafe{root.FindAll(scope,&u.CreateTrueCondition()?)?};
    let count=unsafe{list.Length()?};
    if count>30000{return Err(err("UIA tree exceeds safe inspection bound"));}
    Ok((0..count).filter_map(|i|unsafe{list.GetElement(i).ok()}).collect())
}
fn name(e:&IUIAutomationElement)->String{unsafe{e.CurrentName().map(|v|v.to_string()).unwrap_or_default()}}
fn pid(e:&IUIAutomationElement)->u32{unsafe{e.CurrentProcessId().unwrap_or(0).max(0) as u32}}
fn hwnd(e:&IUIAutomationElement)->Option<HWND>{unsafe{e.CurrentNativeWindowHandle().ok().filter(|v|!v.0.is_null())}}
fn enabled(e:&IUIAutomationElement)->bool{unsafe{e.CurrentIsEnabled().map(|v|v.as_bool()).unwrap_or(false)}}
fn visible(e:&IUIAutomationElement)->bool{unsafe{e.CurrentIsOffscreen().map(|v|!v.as_bool()).unwrap_or(false)}}
fn control(e:&IUIAutomationElement,kind:UIA_CONTROLTYPE_ID)->bool{unsafe{e.CurrentControlType().ok()==Some(kind)}}
fn value_pattern(e:&IUIAutomationElement)->Option<IUIAutomationValuePattern>{unsafe{e.GetCurrentPatternAs(UIA_ValuePatternId).ok()}}
fn value(e:&IUIAutomationElement)->String{value_pattern(e).and_then(|v|unsafe{v.CurrentValue().ok()}).map(|v|v.to_string()).unwrap_or_default()}
fn invoke(e:&IUIAutomationElement)->Result<()>{
    if !enabled(e)||!visible(e){return Err(err("UIA control is unavailable"));}
    let action:IUIAutomationInvokePattern=unsafe{e.GetCurrentPatternAs(UIA_InvokePatternId)?};
    unsafe{action.Invoke()?;}Ok(())
}
fn unique(items:Vec<IUIAutomationElement>,what:&str)->Result<Option<IUIAutomationElement>>{
    if items.len()>1{return Err(err(format!("Ambiguous {what}; refusing UI mutation")));}
    Ok(items.into_iter().next())
}
fn wait<T>(what:&str,seconds:u64,mut probe:impl FnMut()->Result<Option<T>>)->Result<T>{
    let until=Instant::now()+Duration::from_secs(seconds);
    loop{if let Some(v)=probe()?{return Ok(v);}if Instant::now()>=until{return Err(err(format!("Timed out: {what}")));}thread::sleep(Duration::from_millis(250));}
}
fn root(u:&IUIAutomation)->Result<IUIAutomationElement>{Ok(unsafe{u.GetRootElement()?})}
#[link(name="user32")]
extern "system"{
    #[link_name="EnumWindows"] fn enum_windows(callback:unsafe extern "system" fn(isize,isize)->i32,data:isize)->i32;
    #[link_name="GetClassNameW"] fn class_name(handle:isize,text:*mut u16,max:i32)->i32;
    #[link_name="GetWindowThreadProcessId"] fn window_pid(handle:isize,pid:*mut u32)->u32;
}
unsafe extern "system" fn collect_window(handle:isize,data:isize)->i32{
    (*(data as *mut Vec<isize>)).push(handle);1
}
fn all_windows()->Vec<isize>{
    let mut handles=Vec::new();unsafe{enum_windows(collect_window,&mut handles as *mut _ as isize);}handles
}
fn window_class(h:HWND)->String{
    let mut buf=[0u16;256];let len=unsafe{class_name(h.0 as isize,buf.as_mut_ptr(),buf.len() as i32)}.max(0) as usize;
    String::from_utf16_lossy(&buf[..len])
}
fn windows(u:&IUIAutomation,exe:&Path)->Result<Vec<IUIAutomationElement>>{
    let mut result=Vec::new();
    for handle in all_windows(){
        let mut p=0;unsafe{window_pid(handle,&mut p);}
        if !process_path(p).is_some_and(|v|same(&v,exe)){continue;}
        if let Ok(element)=unsafe{u.ElementFromHandle(HWND(handle as *mut _))}{result.push(element);}
    }
    Ok(result)
}
fn outside_document(u:&IUIAutomation,w:&IUIAutomationElement,e:&IUIAutomationElement)->bool{
    let Ok(walker)= (unsafe{u.RawViewWalker()}) else{return false;};
    let mut node=e.clone();
    for _ in 0..32{
        if control(&node,UIA_DocumentControlTypeId){return false;}
        if unsafe{u.CompareElements(&node,w)}.map(|b|b.as_bool()).unwrap_or(false){return true;}
        match unsafe{walker.GetParentElement(&node)}{Ok(parent)=>node=parent,Err(_)=>return false}
    }
    false
}
fn verified_page(u:&IUIAutomation,w:&IUIAutomationElement,firefox:bool)->Result<bool>{
    let list=nodes(u,w,TreeScope_Descendants)?;
    let url=if firefox{"about:debugging#/runtime/this-firefox"}else{"chrome://extensions"};
    let url_ok=list.iter().any(|e|{
        let n=name(e).to_lowercase();
        outside_document(u,w,e)&&(control(e,UIA_EditControlTypeId)||control(e,UIA_ComboBoxControlTypeId))&&
        (n.contains("address")||n.contains("search or enter")||n.contains("search with"))&&
        value(e).trim_end_matches('/')==url
    });
    let marker=list.iter().any(|e|if firefox{name(e)=="This Firefox"||name(e).starts_with("Load Temporary Add-on")}else{name(e)=="Extensions"||name(e)=="Developer mode"});
    Ok(url_ok&&marker)
}
fn assert_page(u:&IUIAutomation,w:&IUIAutomationElement,exe:&Path,firefox:bool)->Result<()>{
    let h=hwnd(w).ok_or_else(||err("Browser window disappeared"))?;
    if !process_path(pid(w)).is_some_and(|p|same(&p,exe))||unsafe{GetForegroundWindow()}!=h||!verified_page(u,w,firefox)?{
        return Err(err("Browser window, foreground or internal page changed; no UI action sent"));
    }Ok(())
}
fn named(u:&IUIAutomation,w:&IUIAutomationElement,names:&[&str])->Result<Option<IUIAutomationElement>>{
    unique(nodes(u,w,TreeScope_Descendants)?.into_iter().filter(|e|control(e,UIA_ButtonControlTypeId)&&visible(e)&&enabled(e)&&names.contains(&name(e).as_str())).collect(),"named button")
}
// Shared Windows discovery used by the outer installer and the UI backend.
// Registry values are path candidates only; never execute registered commands.
fn wide(s:&str)->Vec<u16>{s.encode_utf16().chain([0]).collect()}
#[link(name="advapi32")]
extern "system"{
    fn RegGetValueW(key:isize,subkey:*const u16,value:*const u16,flags:u32,kind:*mut u32,data:*mut core::ffi::c_void,size:*mut u32)->i32;
    fn OpenProcessToken(process:*mut core::ffi::c_void,access:u32,token:*mut *mut core::ffi::c_void)->i32;
    fn GetTokenInformation(token:*mut core::ffi::c_void,class:u32,info:*mut core::ffi::c_void,size:u32,needed:*mut u32)->i32;
    fn ConvertSidToStringSidW(sid:*const core::ffi::c_void,text:*mut *mut u16)->i32;
    fn DuplicateTokenEx(token:*mut core::ffi::c_void,access:u32,attributes:*mut core::ffi::c_void,level:u32,kind:u32,duplicate:*mut *mut core::ffi::c_void)->i32;
    fn CreateProcessWithTokenW(token:*mut core::ffi::c_void,logon:u32,application:*const u16,command:*mut u16,flags:u32,environment:*mut core::ffi::c_void,directory:*const u16,startup:*mut StartupInfo,info:*mut ProcessInfo)->i32;
}
#[link(name="kernel32")]
extern "system"{fn GetCurrentProcess()->*mut core::ffi::c_void;fn LocalFree(memory:*mut core::ffi::c_void)->*mut core::ffi::c_void;}
#[link(name="user32")]
extern "system"{fn GetShellWindow()->isize;}
#[link(name="userenv")]
extern "system"{
    fn GetUserProfileDirectoryW(token:*mut core::ffi::c_void,path:*mut u16,size:*mut u32)->i32;
    fn CreateEnvironmentBlock(environment:*mut *mut core::ffi::c_void,token:*mut core::ffi::c_void,inherit:i32)->i32;
    fn DestroyEnvironmentBlock(environment:*mut core::ffi::c_void)->i32;
}
type Handle=*mut core::ffi::c_void;
struct OwnedHandle(Handle);
impl Drop for OwnedHandle{fn drop(&mut self){if !self.0.is_null(){unsafe{CloseHandle(self.0);}}}}
struct Environment(Handle);
impl Drop for Environment{fn drop(&mut self){if !self.0.is_null(){unsafe{DestroyEnvironmentBlock(self.0);}}}}
#[repr(C)]
struct StartupInfo{
    cb:u32,reserved:*mut u16,desktop:*mut u16,title:*mut u16,x:u32,y:u32,x_size:u32,y_size:u32,
    x_chars:u32,y_chars:u32,fill:u32,flags:u32,show:u16,reserved_size:u16,reserved_bytes:*mut u8,
    stdin:Handle,stdout:Handle,stderr:Handle,
}
#[repr(C)]
struct ProcessInfo{process:Handle,thread:Handle,pid:u32,tid:u32}
fn token(process:Handle,access:u32)->Result<OwnedHandle>{
    let mut token=OwnedHandle(std::ptr::null_mut());
    if unsafe{OpenProcessToken(process,access,&mut token.0)}==0{return Err(std::io::Error::last_os_error().into());}
    Ok(token)
}
fn elevated(token:&OwnedHandle)->Result<bool>{
    let mut value=0u32;let mut needed=0;
    if unsafe{GetTokenInformation(token.0,20,(&mut value as *mut u32).cast(),4,&mut needed)}==0{return Err(std::io::Error::last_os_error().into());}
    Ok(value!=0)
}
// The shell token identifies the actual interactive account even when
// credentials for a different administrator were used to elevate setup.
fn desktop_token()->Result<OwnedHandle>{
    let shell=unsafe{GetShellWindow()};
    let mut pid=0;
    if shell==0||unsafe{window_pid(shell,&mut pid)}==0||pid==0{
        return Err(err("No interactive desktop shell; rerun Queue Optimizer from a normal user terminal"));
    }
    let process=OwnedHandle(unsafe{OpenProcess(0x1000,0,pid)});
    if process.0.is_null(){return Err(std::io::Error::last_os_error().into());}
    let limited=token(process.0,0x000a)?;
    if elevated(&limited)?{return Err(err("Interactive desktop shell is elevated; use a normal user terminal"));}
    Ok(limited)
}
fn token_sid(token:&OwnedHandle)->Option<String>{
    let mut needed=0u32;
    unsafe{GetTokenInformation(token.0,1,std::ptr::null_mut(),0,&mut needed);}
    if needed<std::mem::size_of::<usize>() as u32||needed>65536{return None;}
    let mut storage=vec![0usize;(needed as usize+std::mem::size_of::<usize>()-1)/std::mem::size_of::<usize>()];
    if unsafe{GetTokenInformation(token.0,1,storage.as_mut_ptr().cast(),needed,&mut needed)}==0{return None;}
    let sid=storage[0] as *const core::ffi::c_void;
    if sid.is_null(){return None;}
    let mut raw=std::ptr::null_mut();
    if unsafe{ConvertSidToStringSidW(sid,&mut raw)}==0||raw.is_null(){return None;}
    let mut count=0usize;
    while count<256&&unsafe{*raw.add(count)}!=0{count+=1;}
    let result=if count<256{String::from_utf16(unsafe{std::slice::from_raw_parts(raw,count)}).ok()}else{None};
    unsafe{LocalFree(raw.cast());}
    result.filter(|s|s.starts_with("S-1-")&&s.bytes().all(|b|b==b'S'||b==b'-'||b.is_ascii_digit()))
}
fn profile_directory(token:&OwnedHandle)->Option<PathBuf>{
    let mut size=0u32;
    unsafe{GetUserProfileDirectoryW(token.0,std::ptr::null_mut(),&mut size);}
    if size==0||size>32768{return None;}
    let mut path=vec![0u16;size as usize];
    if unsafe{GetUserProfileDirectoryW(token.0,path.as_mut_ptr(),&mut size)}==0{return None;}
    let end=path.iter().position(|c|*c==0)?;
    let path=PathBuf::from(String::from_utf16(&path[..end]).ok()?);
    path.is_absolute().then_some(path)
}
fn registry_value(hive:isize,key:&str,view:u32)->Option<String>{
    let key=wide(key);let mut bytes=0u32;
    let flags=0x00000006|view; // REG_SZ or REG_EXPAND_SZ, expanded by Windows
    if unsafe{RegGetValueW(hive,key.as_ptr(),std::ptr::null(),flags,std::ptr::null_mut(),std::ptr::null_mut(),&mut bytes)}!=0
        ||bytes<2||bytes>65536||bytes%2!=0{return None;}
    let mut data=vec![0u16;(bytes/2) as usize];
    if unsafe{RegGetValueW(hive,key.as_ptr(),std::ptr::null(),flags,std::ptr::null_mut(),data.as_mut_ptr().cast(),&mut bytes)}!=0{return None;}
    let n=data.iter().position(|u|*u==0)?;
    String::from_utf16(&data[..n]).ok()
}
fn expected_name(target:&str,path:&Path)->bool{
    let name=path.file_name().and_then(|s|s.to_str()).unwrap_or("");
    match target{
        "Firefox"=>name.eq_ignore_ascii_case("firefox.exe"),
        "Chrome"=>name.eq_ignore_ascii_case("chrome.exe"),
        "Chromium"=>name.eq_ignore_ascii_case("chromium.exe")||name.eq_ignore_ascii_case("chrome.exe"),
        _=>false,
    }
}
fn candidate(target:&str,p:PathBuf)->Option<PathBuf>{
    if !p.is_absolute()||!expected_name(target,&p)||!p.is_file(){return None;}
    let p=p.canonicalize().ok()?;
    if !expected_name(target,&p)||!p.is_file(){return None;}
    let text=p.to_str()?;
    // No UNC, device paths, embedded quotes or control characters.
    let path=text.strip_prefix(r"\\?\").unwrap_or(text);
    if path.starts_with('\\')||path.contains('"')||path.chars().any(char::is_control){return None;}
    let drive=path.as_bytes();
    if drive.len()<3||!drive[0].is_ascii_alphabetic()||drive[1]!=b':'||drive[2]!=b'\\'{return None;}
    Some(p)
}
fn registered_path(value:&str)->Option<PathBuf>{
    let s=value.trim();
    if let Some(tail)=s.strip_prefix('"'){
        let (path,_)=tail.split_once('"')?;
        return Some(PathBuf::from(path));
    }
    // An unquoted App Paths value may contain spaces. Accept the whole
    // value only if it is a file; never guess where arguments begin.
    let p=PathBuf::from(s);
    p.is_file().then_some(p)
}
pub(crate) fn browser_exe(target:&str,explicit:Option<&str>)->Result<Option<PathBuf>>{
    let override_key=match target{"Chrome"=>"CPO_CHROME_PATH","Chromium"=>"CPO_CHROMIUM_PATH","Firefox"=>"CPO_FIREFOX_PATH",_=>return Err(err("Unknown browser selection"))};
    let configured=env::var_os(override_key);
    if let Some(p)=explicit.map(PathBuf::from).or_else(||configured.map(PathBuf::from)){
        return candidate(target,p).map(Some).ok_or_else(||err(format!("Explicit {target} executable is invalid; use an absolute local path")));
    }
    let mut running=Vec::new();
    for handle in all_windows(){
        let mut p=0;unsafe{window_pid(handle,&mut p);}
        if let Some(path)=process_path(p).and_then(|p|candidate(target,p)){
            let s=path.to_string_lossy().replace('/' ,"\\").to_ascii_lowercase();
            // chrome.exe can also be Chromium. Require recognizable product
            // directory for auto-selecting a running Chromium/Chrome process.
            if (target=="Chrome"&&!s.contains("\\google\\"))||(target=="Chromium"&&!s.contains("\\chromium\\")){continue;}
            if !running.iter().any(|old:&PathBuf|same(old,&path)){running.push(path);}
        }
    }
    if running.len()>1{return Err(err(format!("Multiple running {target} installations; specify {override_key} or an explicit executable path")));}
    if let Some(p)=running.pop(){return Ok(Some(p));}
    let executable=match target{"Firefox"=>"firefox.exe","Chromium"=>"chromium.exe",_=>"chrome.exe"};
    let registered:&[&str]=match target{
        "Chrome"=>&["Google Chrome","Google Chrome Beta","Google Chrome Dev","Google Chrome Canary"],
        "Firefox"=>&["FIREFOX.EXE","Mozilla Firefox"],
        _=>&["Chromium"],
    };
    let is_elevated=elevated(&token(unsafe{GetCurrentProcess()},0x0008)?)?;
    let desktop=if is_elevated{desktop_token().ok()}else{None};
    let mut hives=Vec::new();
    if is_elevated{
        if let Some(sid)=desktop.as_ref().and_then(token_sid){hives.push((0x80000003u32 as i32 as isize,format!("{sid}\\")));}
    }else{hives.push((0x80000001u32 as i32 as isize,String::new()));}
    hives.push((0x80000002u32 as i32 as isize,String::new()));
    for (hive,prefix) in hives{
        for view in [0x00010000,0x00020000,0]{
            let key=format!(r"{prefix}Software\Microsoft\Windows\CurrentVersion\App Paths\{executable}");
            if let Some(p)=registry_value(hive,&key,view).as_deref().and_then(registered_path).and_then(|p|candidate(target,p)){return Ok(Some(p));}
            for name in registered{
                let key=format!(r"{prefix}Software\Clients\StartMenuInternet\{name}\shell\open\command");
                if let Some(p)=registry_value(hive,&key,view).as_deref().and_then(registered_path).and_then(|p|candidate(target,p)){return Ok(Some(p));}
            }
        }
    }
    let folders:&[&str]=match target{
        "Firefox"=>&["Mozilla Firefox/firefox.exe","Firefox Developer Edition/firefox.exe","Firefox Nightly/firefox.exe","Firefox ESR/firefox.exe"],
        "Chrome"=>&["Google/Chrome/Application/chrome.exe","Google/Chrome Beta/Application/chrome.exe","Google/Chrome Dev/Application/chrome.exe","Google/Chrome SxS/Application/chrome.exe"],
        _=>&["Chromium/Application/chromium.exe","Chromium/Application/chrome.exe"],
    };
    let mut roots=Vec::new();
    if is_elevated{
        if let Some(profile)=desktop.as_ref().and_then(profile_directory){roots.push(profile.join("AppData/Local"));}
    }else if let Some(base)=env::var_os("LOCALAPPDATA"){roots.push(PathBuf::from(base));}
    for var in ["ProgramW6432","ProgramFiles","ProgramFiles(x86)"]{
        if let Some(base)=env::var_os(var){roots.push(PathBuf::from(base));}
    }
    for base in roots{
        for folder in folders{for root in [base.clone(),base.join("Programs")]{
            if let Some(p)=candidate(target,root.join(folder)){return Ok(Some(p));}
        }}
    }
    for dir in env::split_paths(&env::var_os("PATH").unwrap_or_default()){
        if let Some(p)=candidate(target,dir.join(executable)){return Ok(Some(p));}
    }
    Ok(None)
}
// Launch the browser with the desktop shell's limited token when the
// dependency installer is elevated. Never execute user-writable browser
// paths with the administrator token, and never fall back to elevation.
fn launch_browser(exe:&Path,args:&[&str])->Result<()>{
    let current=token(unsafe{GetCurrentProcess()},0x0008)?;
    if !elevated(&current)?{Command::new(exe).args(args).spawn()?;return Ok(());}
    let limited=desktop_token()?;
    let mut primary=OwnedHandle(std::ptr::null_mut());
    if unsafe{DuplicateTokenEx(limited.0,0x018b,std::ptr::null_mut(),2,1,&mut primary.0)}==0{return Err(std::io::Error::last_os_error().into());}
    if elevated(&primary)?{return Err(err("Refusing elevated browser token"));}
    let mut environment=Environment(std::ptr::null_mut());
    if unsafe{CreateEnvironmentBlock(&mut environment.0,primary.0,0)}==0{return Err(std::io::Error::last_os_error().into());}
    let text=exe.to_str().ok_or_else(||err("Invalid browser path"))?;
    let text=text.strip_prefix(r"\\?\").unwrap_or(text);
    let app=wide(text);
    let mut command=wide(&format!("\"{text}\" {}",args.iter().map(|a|format!("\"{a}\"")).collect::<Vec<_>>().join(" ")));
    let mut desktop=wide(r"winsta0\default");
    let mut startup:StartupInfo=unsafe{std::mem::zeroed()};
    startup.cb=std::mem::size_of::<StartupInfo>() as u32;startup.desktop=desktop.as_mut_ptr();
    let mut info:ProcessInfo=unsafe{std::mem::zeroed()};
    let directory=wide(Path::new(text).parent().and_then(Path::to_str).ok_or_else(||err("Invalid browser directory"))?);
    if unsafe{CreateProcessWithTokenW(primary.0,1,app.as_ptr(),command.as_mut_ptr(),0x400,environment.0,directory.as_ptr(),&mut startup,&mut info)}==0{
        return Err(err(format!("Could not launch browser as the limited desktop user: {}; rerun from a normal terminal",std::io::Error::last_os_error())));
    }
    let _process=OwnedHandle(info.process);let _thread=OwnedHandle(info.thread);
    Ok(())
}

fn id_name(s:&str,id:&str)->bool{s==id||s==format!("ID: {id}")||s==format!("Extension ID: {id}")}
fn card(u:&IUIAutomation,w:&IUIAutomationElement,id:&str,firefox:bool)->Result<Option<IUIAutomationElement>>{
    let all=nodes(u,w,TreeScope_Descendants)?;
    let walker=unsafe{u.RawViewWalker()?};
    for e in all.iter().filter(|e|id_name(&name(e),id)){
        let mut parent=e.clone();
        for _ in 0..12{
            parent=match unsafe{walker.GetParentElement(&parent)}{Ok(v)=>v,Err(_)=>break};
            if control(&parent,UIA_DocumentControlTypeId)||unsafe{u.CompareElements(&parent,w)?}.as_bool(){break;}
            let sub=nodes(u,&parent,TreeScope_Descendants)?;
            let conflicting=sub.iter().any(|n|{
                let s=name(n);let t=s.strip_prefix("ID: ").unwrap_or(&s);
                (t.len()==32&&t.bytes().all(|c|(b'a'..=b'p').contains(&c))&&t!=id)||
                (firefox&&s.starts_with("Extension ID: ")&&!id_name(&s,id))
            });
            if conflicting{break;}
            if sub.iter().any(|n|name(n)==NAME)&&sub.iter().filter(|n|name(n)=="Reload"||name(n)=="Reload extension"||name(n)=="Reload ChatGPT Queue + Optimizer").count()==1{return Ok(Some(parent));}
        }
    }
    Ok(None)
}
fn owned_dialogs(u:&IUIAutomation,owner:HWND,exe:&Path)->Result<Vec<IUIAutomationElement>>{
    Ok(windows(u,exe)?.into_iter().filter(|e|hwnd(e).is_some_and(|h|h!=owner&&window_class(h)=="#32770"&&unsafe{GetWindow(h,GW_OWNER).ok()==Some(owner)})).collect())
}
fn install_picker(u:&IUIAutomation,w:&IUIAutomationElement,exe:&Path,firefox:bool,path:&Path)->Result<()>{
    assert_page(u,w,exe,firefox)?;
    let owner=hwnd(w).unwrap();
    if !owned_dialogs(u,owner,exe)?.is_empty(){return Err(err("Browser already owns a dialog; refusing to interfere"));}
    let labels=if firefox{vec!["Load Temporary Add-on","Load Temporary Add-on…","Load Temporary Add-on..."]}else{vec!["Load unpacked"]};
    let button=named(u,w,&labels)?.ok_or_else(||err("Install control unavailable"))?;
    // Invoke may block until the dialog closes. Reacquire the control on a
    // dedicated COM thread rather than passing COM objects across apartments.
    let owner_bits=owner.0 as usize;let exe2=exe.to_owned();let _=button;
    let worker=thread::spawn(move||->std::result::Result<(),String>{
        let f=||->Result<()>{
            let _com=Com::new()?;let u=automation()?;
            let w=unsafe{u.ElementFromHandle(HWND(owner_bits as *mut _))?};
            assert_page(&u,&w,&exe2,firefox)?;
            let b=named(&u,&w,&labels)?.ok_or_else(||err("Install button changed"))?;
            invoke(&b)
        };f().map_err(|e|e.to_string())
    });
    let dialog=wait("new browser-owned file picker",30,||{
        unique(owned_dialogs(u,owner,exe)?,"browser-owned file dialog")
    })?;
    let handle=hwnd(&dialog).ok_or_else(||err("Dialog handle unavailable"))?;
    let assert_dialog=||->Result<()>{
        if unsafe{GetForegroundWindow()}!=handle||unsafe{GetWindow(handle,GW_OWNER).ok()}!=Some(owner)||!process_path(pid(&dialog)).is_some_and(|p|same(&p,exe)){
            return Err(err("File picker ownership or foreground changed"));
        }Ok(())
    };
    assert_dialog()?;
    let fields=nodes(u,&dialog,TreeScope_Descendants)?;
    let field=unique(fields.into_iter().filter(|e|{
        let n=name(e).trim_end_matches(':').to_owned();
        control(e,UIA_EditControlTypeId)&&visible(e)&&enabled(e)&&
        (n=="File name"||(!firefox&&n=="Folder"))&&value_pattern(e).is_some()
    }).collect(),"file picker path field")?.ok_or_else(||err("No verified accessible path field; use manual selection"))?;
    let pattern=value_pattern(&field).ok_or_else(||err("Path field changed"))?;
    let path_text=path.to_string_lossy().trim_start_matches("\\\\?\\").to_owned();
    assert_dialog()?;unsafe{pattern.SetValue(&BSTR::from(path_text.as_str()))?;}
    if !unsafe{pattern.CurrentValue()?}.to_string().eq_ignore_ascii_case(&path_text){return Err(err("Picker did not retain the exact package path"));}
    let select=named(u,&dialog,if firefox{&["Open"][..]}else{&["Select Folder","Select","Open"][..]})?.ok_or_else(||err("Verified picker confirm button unavailable"))?;
    assert_dialog()?;invoke(&select)?;
    wait("file picker close",20,||Ok((!unsafe{IsWindow(Some(handle))}.as_bool()).then_some(())))?;
    if worker.is_finished(){worker.join().map_err(|_|err("UIA worker panicked"))?.map_err(err)?;}
    Ok(())
}
pub fn install(repo:&Path,target:&str,explicit:Option<&str>)->Result<i32>{
    let _com=Com::new()?;let u=automation()?;let firefox=target=="Firefox";
    let Some(exe)=browser_exe(target,explicit)? else{println!("{target} executable not found in running processes, registered App Paths, installation directories or PATH; specify an explicit executable");return Ok(2);};
    let (path,id)=prepare(repo,firefox)?;
    println!("Native UIA: {} package {}",target,path.display());
    let args:&[&str]=if firefox{&["--new-window","about:debugging#/runtime/this-firefox"]}
        else{&["--new-window","--force-renderer-accessibility=complete","--enable-features=UiaProvider","chrome://extensions/"]};
    launch_browser(&exe,args)?;
    let w=wait("foreground verified internal browser page",30,||{
        let fg=unsafe{GetForegroundWindow()};
        for w in windows(&u,&exe)?{if hwnd(&w)==Some(fg)&&verified_page(&u,&w,firefox)?{return Ok(Some(w));}}
        Ok(None)
    })?;
    assert_page(&u,&w,&exe,firefox)?;
    if !firefox{
        if named(&u,&w,&["Load unpacked"])?.is_none(){
            let toggle=unique(nodes(&u,&w,TreeScope_Descendants)?.into_iter().filter(|e|name(e)=="Developer mode"&&visible(e)&&enabled(e)&&unsafe{e.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId).is_ok()}).collect(),"Developer mode toggle")?.ok_or_else(||err("Developer mode toggle unavailable"))?;
            let pattern:IUIAutomationTogglePattern=unsafe{toggle.GetCurrentPatternAs(UIA_TogglePatternId)?};
            assert_page(&u,&w,&exe,firefox)?;
            if unsafe{pattern.CurrentToggleState()?}==ToggleState_Off{unsafe{pattern.Toggle()?;}}
            wait("Load unpacked",20,||named(&u,&w,&["Load unpacked"]))?;
        }
        if nodes(&u,&w,TreeScope_Descendants)?.iter().any(|e|id_name(&name(e),&id)){
            let card=card(&u,&w,&id,false)?.ok_or_else(||err("Existing local ID found without a unique reload card"))?;
            let reload=named(&u,&card,&["Reload","Reload extension","Reload ChatGPT Queue + Optimizer"])?.ok_or_else(||err("Local reload control unavailable"))?;
            assert_page(&u,&w,&exe,false)?;invoke(&reload)?;
            wait("local ID after reload",20,||{assert_page(&u,&w,&exe,false)?;Ok(card_exists(&u,&w,&id,false)?.then_some(()))})?;
            println!("Reload requested for exact local extension ID {id}");return Ok(0);
        }
    }
    install_picker(&u,&w,&exe,firefox,&path)?;
    wait("installed extension identity",30,||{
        assert_page(&u,&w,&exe,firefox)?;
        let Some(card)=card(&u,&w,&id,firefox)?else{return Ok(None);};
        if firefox{
            let expected=path.to_string_lossy().trim_start_matches("\\\\?\\").replace('\\',"/").to_lowercase();
            if !nodes(&u,&card,TreeScope_Descendants)?.iter().any(|n|name(n).replace('\\',"/").to_lowercase().contains(&expected)){return Ok(None);}
        }
        Ok(Some(()))
    })?;
    println!("Verified installed extension ID {id}");Ok(0)
}
fn card_exists(u:&IUIAutomation,w:&IUIAutomationElement,id:&str,firefox:bool)->Result<bool>{Ok(card(u,w,id,firefox)?.is_some())}


#[cfg(test)]
mod discovery_tests{
    use super::*;
    #[test]
    fn registered_command_returns_only_quoted_executable(){
        let path=registered_path(r#""D:\Google\Chrome\Application\chrome.exe" --ignored"#).unwrap();
        assert_eq!(path,PathBuf::from(r"D:\Google\Chrome\Application\chrome.exe"));
        assert!(registered_path("\"unterminated").is_none());
    }
    #[test]
    fn browser_names_are_target_specific(){
        assert!(expected_name("Chrome",Path::new(r"D:\Chrome\CHROME.EXE")));
        assert!(!expected_name("Chrome",Path::new(r"D:\Chromium\chromium.exe")));
        assert!(!expected_name("Firefox",Path::new(r"D:\Chrome\chrome.exe")));
        assert!(candidate("Chrome",PathBuf::from("chrome.exe")).is_none());
    }
}
