//! Native one-click installation. Dependency discovery, packaging, diagnostics
//! and platform routing are owned by Rust. No signature or enterprise-policy
//! overrides, no termination of arbitrary existing browser processes.
use super::{err,Result,local_artifacts,logged_child,stamp};
use std::{env,fs,io::Write,path::{Path,PathBuf},process::Command};
#[cfg(unix)]
#[path="firefox_background.rs"]
mod firefox_background;

#[derive(Default)]
pub(super) struct Options{
    pub update_repo:bool,pub skip_chrome:bool,pub skip_firefox:bool,
    pub no_restart:bool,pub no_temporary_loader:bool,pub no_dependencies:bool,
}
fn find(names:&[&str],roots:&[PathBuf])->Option<PathBuf>{
    for root in roots{
        for name in names{let p=root.join(name);if p.is_file(){return Some(p);}}
    }
    for root in env::split_paths(&env::var_os("PATH").unwrap_or_default()){
        for name in names{let p=root.join(name);if p.is_file(){return Some(p);}}
    }
    None
}
fn home()->PathBuf{
    env::var_os(if cfg!(windows){"USERPROFILE"}else{"HOME"}).map(PathBuf::from).unwrap_or_default()
}
fn path_refresh()->Result<()>{
    let mut dirs=vec![home().join(".cargo/bin")];
    if cfg!(windows){
        for key in ["ProgramFiles","ProgramFiles(x86)","LOCALAPPDATA"]{
            if let Some(value)=env::var_os(key){
                let root=PathBuf::from(value);
                for relative in ["nodejs","Programs/nodejs","Git/cmd","Programs/Git/cmd","Microsoft/WinGet/Links"]{
                    dirs.push(root.join(relative));
                }
            }
        }
    }else if cfg!(target_os="macos"){
        dirs.extend([PathBuf::from("/opt/homebrew/bin"),PathBuf::from("/usr/local/bin"),PathBuf::from("/usr/bin")]);
    }
    dirs.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
    dirs.retain(|p|p.is_dir());
    env::set_var("PATH",env::join_paths(dirs)?);
    Ok(())
}
#[cfg(windows)]
fn browser(target:&str,explicit:Option<&str>)->Result<Option<PathBuf>>{crate::windows_ui::browser_exe(target,explicit)}
#[cfg(not(windows))]
fn browser(target:&str,explicit:Option<&str>)->Result<Option<PathBuf>>{
    if let Some(p)=explicit{
        let p=PathBuf::from(p).canonicalize()?;
        if !p.is_file(){return Err(err("Explicit browser path is not a file"));}
        return Ok(Some(p));
    }
    let mut roots=Vec::new();
    if cfg!(target_os="macos"){
        roots.extend([PathBuf::from("/Applications"),home().join("Applications")]);
        let names:&[&str]=match target{
            "Firefox"=>&["Firefox.app/Contents/MacOS/firefox","Firefox Developer Edition.app/Contents/MacOS/firefox"],
            "Chromium"=>&["Chromium.app/Contents/MacOS/Chromium"],
            _=>&["Google Chrome.app/Contents/MacOS/Google Chrome"]
        };
        Ok(find(names,&roots))
    }else{
        Ok(find(match target{"Firefox"=>&["firefox-developer-edition","firefox"],"Chromium"=>&["chromium","chromium-browser"],_=>&["google-chrome","google-chrome-stable"]},&roots))
    }
}
fn dependency(package:&str,cask:bool,log:&mut fs::File)->Result<bool>{
    let mut command=if cfg!(windows){
        let Some(winget)=find(&["winget.exe"],&[])else{return Ok(false);};
        let mut cmd=Command::new(winget);
        cmd.args(["install","--id",package,"--exact","--source","winget","--accept-package-agreements","--accept-source-agreements"]);cmd
    }else if cfg!(target_os="macos"){
        let Some(brew)=find(&["brew"],&[PathBuf::from("/opt/homebrew/bin"),PathBuf::from("/usr/local/bin")])else{return Ok(false);};
        let mut cmd=Command::new(brew);cmd.arg("install");if cask{cmd.arg("--cask");}cmd.arg(package);cmd
    }else{return Ok(false);};
    let result=logged_child(&mut command,log)?==0;path_refresh()?;Ok(result)
}
fn help(repo:&Path,lines:&[String])->Result<()>{
    fs::write(super::build_root(repo).join("installer-help-links.txt"),lines.join("\n")+"\n")?;
    for line in lines{println!("{line}");}Ok(())
}
fn targets(browser:&str,options:&Options)->Result<Vec<&'static str>>{
    let mut out=match browser{
        ""|"All"=>vec!["Chrome","Firefox"],
        "Chrome"=>vec!["Chrome"],"Firefox"=>vec!["Firefox"],"Chromium"=>vec!["Chromium"],
        _=>return Err(err("Unknown browser selection"))
    };
    out.retain(|t|!(*t=="Firefox"&&options.skip_firefox||*t!="Firefox"&&options.skip_chrome));
    if out.is_empty(){return Err(err("No browser selected"));}Ok(out)
}
fn report(log:&mut fs::File,message:&str)->Result<()>{println!("{message}");writeln!(log,"[{0}] {message}",stamp())?;log.flush()?;Ok(())}
// Signed installation is an independent, browser-owned route. In a
// managed ObsidianNotes installation the existing signed AMO policy is
// handled by the dependency installer. Standalone users can explicitly
// open the official listing; that is not proof of installation.
fn signed_firefox_route(exe:&Path,log:&mut fs::File)->Result<()>{
    const AMO:&str="https://addons.mozilla.org/firefox/addon/chatgpt-queue-optimizer/";
    report(log,&format!("Firefox signed deployment: use existing managed AMO policy or approve the official signed release at {AMO}."))?;
    if env::var("CPO_FIREFOX_OPEN_AMO").as_deref()!=Ok("1"){
        return report(log,"Firefox signed deployment: no new tab requested; signed approval remains browser-owned and independent of temporary installation.");
    }
    let opened=if cfg!(target_os="macos"){
        let bundle=exe.ancestors().find(|p|p.extension().is_some_and(|e|e=="app"))
            .ok_or_else(||err("Firefox signed route requires a verified application bundle"))?;
        Command::new("/usr/bin/open").args(["-g","-a"]).arg(bundle).arg(AMO).status()?.success()
    }else{
        Command::new(exe).args(["-new-tab",AMO]).spawn().is_ok()
    };
    if opened{report(log,"Firefox signed deployment: official AMO listing requested; browser approval and installed version are not yet verified.")}
    else{Err(err("Could not open the signed AMO listing"))}
}
#[cfg(target_os="macos")]
fn dialog(message:&str){
    if env::var("CHATGPT_QUEUE_OPTIMIZER_INSTALLER_NO_DIALOG").ok().as_deref()==Some("true"){return;}
    let script="on run argv\ndisplay dialog (item 1 of argv) with title \"ChatGPT Queue Optimizer\" buttons {\"OK\"} default button \"OK\"\nend run";
    let _=Command::new("/usr/bin/osascript").args(["-e",script]).arg(message).status();
}
#[cfg(not(target_os="macos"))]
fn dialog(_message:&str){}
// Normal Firefox startup selects the installation's own profile and forwards
// to an existing browser session. Never use web-ext run (clones a profile),
// --keep-profile-changes (weakens daily-use preferences), -no-remote or -P.
fn browser_page(target:&str)->(&'static str,Vec<&'static str>){
    if target=="Firefox"{
        let page="about:debugging#/runtime/this-firefox";
        (page,vec!["-new-tab",page])
    }else{
        let page="chrome://extensions/";
        (page,vec![page])
    }
}
// On platforms without Windows UIA, use the browser's own developer controls.
// Do not pretend that opening an internal page verifies installation.
fn manual(repo:&Path,target:&str,exe:&Path,log:&mut fs::File)->Result<()>{
    let firefox=target=="Firefox";
    let (path,id)=local_artifacts::prepare(repo,firefox)?;
    #[cfg(all(unix,not(target_os="macos")))]
    if firefox {
        if let Some(socket)=env::var_os("CPO_FIREFOX_DEBUG_SOCKET"){
            // Explicit sockets on other Unix systems are caller-selected;
            // do not fall through to a different browser/profile on error.
            return firefox_background::install(&PathBuf::from(socket),&path,&id,|message|report(log,message));
        }
    }
    #[cfg(target_os="macos")]
    if firefox {
        let bundle=exe.ancestors().find(|p|p.extension().is_some_and(|e|e=="app"))
            .ok_or_else(||err("Firefox executable is not inside a macOS application bundle"))?;
        let output=Command::new("/usr/bin/plutil").args(["-extract","CFBundleIdentifier","raw","-o","-"])
            .arg(bundle.join("Contents/Info.plist")).output()?;
        if !output.status.success(){return Err(err("Could not identify Firefox application bundle"));}
        let bundle_id=String::from_utf8(output.stdout)?.trim().to_owned();
        if let Some(socket)=env::var_os("CPO_FIREFOX_DEBUG_SOCKET"){
            // Never switch profiles or start another listener after an
            // explicitly selected socket fails or awaits authorization.
            return firefox_background::install_existing(exe,bundle,&PathBuf::from(socket),&path,&id,|message|report(log,message));
        }
        match firefox_background::start_or_restart(exe,bundle,&path,&id,|message|report(log,message)){
            Ok(())=>return report(log,"Firefox: temporary add-on installed and verified through the private debugger."),
            Err(error) if firefox_background::authorization_uncertain(error.as_ref())=>{
                report(log,&format!("Firefox authorization not established: {error}; no second connection, restart or UI fallback attempted."))?;
                return Err(error);
            }
            Err(error)=>{
                report(log,&format!("Firefox automatic debugger unavailable: {error}; no automatic browser mutation will be replayed."))?;
                // Only a listener which never started is eligible for the
                // UI route. Other errors can follow an ambiguous mutation.
                if !error.to_string().starts_with("Debugger not started;"){return Err(error);}
            }
        }
        let ui_attempt=||->Option<String>{
            let automation=Command::new("/usr/bin/osascript").args(["-e",include_str!("firefox_install.applescript")])
                .arg(&bundle_id).arg(&path).arg(&id).output();
            automation.ok().filter(|o|o.status.success())
                .map(|o|String::from_utf8_lossy(&o.stdout).trim().to_owned())
        };
        match ui_attempt().as_deref(){
            Some("installed")=>{
                report(log,"Firefox UI reports the expected add-on and fingerprinted filename; independent live RDP verification remains unavailable.")?;
                return Err(err("Firefox UI installation reported; live source/version verification pending"));
            },
            Some("background") if env::var("CPO_FIREFOX_OPEN_DEBUG_TAB").as_deref()==Ok("1")=>{
                // LaunchServices -g does not activate Firefox. Retry the
                // guarded loader briefly if the user selects the opened tab;
                // never steal focus or send input to another application.
                let opened=Command::new("/usr/bin/open").args(["-g","-a"]).arg(bundle)
                    .arg(browser_page("Firefox").0).status().is_ok_and(|s|s.success());
                if opened{
                    for _ in 0..8{
                        std::thread::sleep(std::time::Duration::from_millis(500));
                        match ui_attempt().as_deref(){
                            Some("installed")=>{
                                report(log,"Firefox UI reports the expected add-on and fingerprinted filename; independent live RDP verification remains unavailable.")?;
                                return Err(err("Firefox UI installation reported; live source/version verification pending"));
                            },
                            Some("background")=>continue,
                            _=>break,
                        }
                    }
                }
            }
            _=>{}
        }
        report(log,&format!("Firefox temporary installation deferred without stealing focus. Select about:debugging#/runtime/this-firefox and rerun the installer, or choose Load Temporary Add-on and select {}. Existing explicitly configured local debugger sockets support fully background loading.",path.display()))?;
        return Err(err("Firefox unsigned installation not verified; signed installation is independent"));
    }
    let (_,args)=browser_page(target);
    Command::new(exe).args(args).spawn()?;
    let message=if firefox{format!("Firefox: in your normal browser profile, choose Load Temporary Add-on and select:\n{}\nExpected ID: {id}",path.display())}
        else{format!("{target}: enable Developer mode, choose Load unpacked (or Reload for the existing local copy), and select:\n{}\nExpected ID: {id}",path.display())};
    report(log,&message)?;dialog(&message);
    Err(err(format!("{target} requires manual confirmation; installation was not automatically verified")))
}
pub(super) fn run(repo:&Path,selection:&str,paths:&[Option<String>;3],opts:&Options)->Result<()>{
    path_refresh()?;
    let build=super::build_root(repo);fs::create_dir_all(&build)?;
    let mut log=fs::OpenOptions::new().create(true).append(true).open(build.join("installer.log"))?;
    let mut links=Vec::new();
    report(&mut log,&format!("Native installer: {}",repo.display()))?;
    if opts.update_repo{
        if logged_child(Command::new("git").current_dir(repo).args(["pull","--ff-only","origin","main"]),&mut log)?!=0{
            return Err(err("Repository update failed; no browser modified"));
        }
    }
    let selected=targets(selection,opts)?;
    let firefox_selected=selected.contains(&"Firefox");
    let mut failures=Vec::new();
    let mut available=Vec::new();
    for target in selected{
        let index=match target{"Firefox"=>0,"Chromium"=>1,_=>2};
        // Artifact-only builds must not require or install a browser.
        if opts.no_restart{available.push((target,index,PathBuf::new()));continue;}
        let explicit=paths[index].as_deref();
        let mut exe=browser(target,explicit)?;
        if exe.is_none()&&!opts.no_dependencies&&explicit.is_none(){
            let package=match (cfg!(windows),target){
                (true,"Firefox")=>"Mozilla.Firefox",(true,"Chrome")=>"Google.Chrome",(true,_)=>"Hibbiki.Chromium",
                (false,"Firefox")=>"firefox",(false,"Chrome")=>"google-chrome",(false,_)=>"chromium"
            };
            if let Err(e)=dependency(package,true,&mut log){report(&mut log,&format!("Dependency setup: {e}"))?;}
            exe=browser(target,None)?;
        }
        if let Some(exe)=exe{report(&mut log,&format!("{target}: {}",exe.display()))?;available.push((target,index,exe));}
        else{
            failures.push(format!("{target} not found in browser discovery; supply an explicit executable path"));
            links.push(match target{"Firefox"=>"Firefox - https://www.mozilla.org/firefox/","Chromium"=>"Chromium - https://www.chromium.org/getting-involved/download-chromium/",_=>"Chrome - https://www.google.com/chrome/"}.into());
        }
    }
    if opts.no_temporary_loader{
        report(&mut log,"Legacy --no-temporary-loader accepted; normal-profile Firefox debugging is now the default on macOS and Linux.")?;
    }
    if !opts.no_restart{
        if let Some((_,_,exe))=available.iter().find(|(target,_,_)|*target=="Firefox"){
            if let Err(error)=signed_firefox_route(exe,&mut log){
                report(&mut log,&format!("Firefox signed deployment deferred: {error}; unsigned workflow continues."))?;
            }
        }
    }
    let code=logged_child(Command::new(env::current_exe()?).arg("package").arg("--repo-dir").arg(repo),&mut log)?;
    if code!=0{return Err(err("Packaging failed; no browser modified"));}
    if firefox_selected&&!opts.no_restart{
        match super::auto_publish_if_different(repo){
            Ok(message)=>report(&mut log,&message)?,
            Err(error)=>report(&mut log,&format!("AMO auto-publish deferred: {error}; continuing with the unsigned Firefox installation attempt."))?,
        }
    }
    for (target,index,exe) in available{
        let result=if opts.no_restart{
            local_artifacts::prepare(repo,target=="Firefox").and_then(|(p,id)|report(&mut log,&format!("Prepared {target}: {} (ID {id}); no browser launched",p.display())))
        }else if cfg!(windows){
            let mut cmd=Command::new(env::current_exe()?);
            cmd.arg("native-ui").arg("--repo-dir").arg(repo).args(["--browser",target]);
            // Use the same validated executable resolved by the shared
            // Windows resolver rather than selecting a different browser.
            cmd.arg(["--firefox-path","--chromium-path","--chrome-path"][index]).arg(&exe);
            logged_child(&mut cmd,&mut log).and_then(|code|if code==0{Ok(())}else{Err(err(format!("{target} UI installation exited {code}")))})
        }else{manual(repo,target,&exe,&mut log)};
        if let Err(e)=result{report(&mut log,&format!("Needs attention: {e}"))?;failures.push(e.to_string());}
    }
    if !failures.is_empty(){links.push("Repository - https://github.com/MarsLuay/chatgpt-queue-optimizer".into());}
    help(repo,&links)?;
    let summary=if failures.is_empty(){if opts.no_restart{"Native artifacts prepared; browser installation not verified".into()}else{"Native browser installation workflow completed".into()}}else{format!("Installation needs attention:\n{}",failures.join("\n"))};
    report(&mut log,&summary)?;
    report(&mut log,&format!("Log: {}",build.join("installer.log").display()))?;
    // No modal summary when Firefox was selected on macOS: it would steal
    // focus even when the background installer deliberately deferred.
    if !(cfg!(target_os="macos")&&firefox_selected){dialog(&summary);}
    if failures.is_empty(){Ok(())}else{Err(err(summary))}
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn firefox_install_opens_normal_profile_without_debug_launcher(){
        let (page,args)=browser_page("Firefox");
        assert_eq!(page,"about:debugging#/runtime/this-firefox");
        assert_eq!(args,vec!["-new-tab",page]);
        assert_eq!(browser_page("Chrome").1,vec!["chrome://extensions/"]);
    }
    #[test]fn selection_and_skip_flags(){
        assert_eq!(targets("",&Options::default()).unwrap(),vec!["Chrome","Firefox"]);
        assert_eq!(targets("All",&Options{skip_chrome:true,..Options::default()}).unwrap(),vec!["Firefox"]);
        assert!(targets("Firefox",&Options{skip_firefox:true,..Options::default()}).is_err());
        assert!(targets("unknown",&Options::default()).is_err());
    }
}
