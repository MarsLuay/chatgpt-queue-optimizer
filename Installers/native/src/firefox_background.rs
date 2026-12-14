//! Install a validated XPI through a private Firefox RDP Unix socket.
//! macOS can start an ephemeral listener in the existing profile and request
//! a graceful restart once if needed and enable the two developer preferences
//! in the verified offline profile. Never disable connection authorization,
//! expose TCP, force quit the browser, or create a browsing profile.
use super::{err,Result};
use serde_json::{json,Value};
use std::{fs,io::{BufRead,BufReader,Write},os::unix::{fs::{FileTypeExt,MetadataExt},net::UnixStream},path::Path,time::Duration};
const MAX:usize=4*1024*1024;
fn receive(reader:&mut impl BufRead)->Result<Value>{
    let mut header=Vec::new();
    loop{
        let mut b=[0];reader.read_exact(&mut b)?;
        if b[0]==b':'{break;}
        if !b[0].is_ascii_digit()||header.len()>=8{return Err(err("Invalid Firefox debugger packet header"));}
        header.push(b[0]);
    }
    let n=std::str::from_utf8(&header)?.parse::<usize>()?;
    if n==0||n>MAX{return Err(err("Firefox debugger packet exceeds bound"));}
    let mut body=vec![0;n];reader.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body)?)
}
fn request(stream:&mut UnixStream,reader:&mut BufReader<UnixStream>,packet:Value,actor:&str)->Result<Value>{
    let body=serde_json::to_vec(&packet)?;
    write!(stream,"{}:",body.len())?;stream.write_all(&body)?;stream.flush()?;
    for _ in 0..16{
        let response=receive(reader)?;
        if response["from"].as_str()!=Some(actor){continue;}
        if response.get("error").is_some(){return Err(err("Firefox debugger rejected the requested add-on operation"));}
        if response.get("type").is_some(){continue;}
        return Ok(response);
    }
    Err(err("No matching Firefox debugger response"))
}
pub(super) fn install(socket:&Path,xpi:&Path,id:&str)->Result<()>{
    if !socket.is_absolute()||!xpi.is_absolute(){return Err(err("Absolute debugger socket and XPI paths required"));}
    let m=fs::symlink_metadata(socket)?;
    let parent=fs::symlink_metadata(socket.parent().ok_or_else(||err("Debugger socket directory required"))?)?;
    let uid=std::process::Command::new("/usr/bin/id").arg("-u").output()?;
    if !uid.status.success(){return Err(err("Cannot identify current debugger user"));}
    let uid=std::str::from_utf8(&uid.stdout)?.trim().parse::<u32>()?;
    if !m.file_type().is_socket()||m.uid()!=uid||!parent.is_dir()||parent.uid()!=uid||parent.mode()&0o077!=0{
        return Err(err("Debugger socket must be owned by the current user in a private directory"));
    }
    let mut stream=UnixStream::connect(socket).map_err(|e|err(format!("Firefox debugger socket connection failed: {e}")))?;
    // Firefox may wait for the user to approve its connection dialog before
    // issuing the root greeting. Give that one connection time to settle;
    // never reconnect to bypass a denied or unanswered authorization.
    stream.set_read_timeout(Some(Duration::from_secs(60)))?;
    stream.set_write_timeout(Some(Duration::from_secs(4)))?;
    let mut reader=BufReader::new(stream.try_clone()?);
    let greeting=receive(&mut reader).map_err(|e|err(format!("Firefox debugger root greeting unavailable: {e}; approve the browser connection prompt if shown")))?;
    if greeting["from"]!="root"{return Err(err("Not a Firefox RDP root greeting"));}
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let root=request(&mut stream,&mut reader,json!({"to":"root","type":"getRoot"}),"root")
        .map_err(|e|err(format!("Firefox debugger getRoot failed: {e}")))?;
    let actor=root["addonsActor"].as_str().filter(|s|!s.is_empty()).ok_or_else(||err("Firefox debugger has no add-ons actor"))?;
    let path=xpi.to_str().ok_or_else(||err("Firefox XPI path is not UTF-8"))?;
    let reply=request(&mut stream,&mut reader,json!({"to":actor,"type":"installTemporaryAddon","addonPath":path,"openDevTools":false}),actor)
        .map_err(|e|err(format!("Firefox debugger temporary add-on request failed: {e}")))?;
    if reply["addon"]["id"].as_str()!=Some(id){return Err(err("Firefox temporary add-on identity not verified"));}
    Ok(())
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn bounded_rdp_packets(){
        let body=br#"{"from":"root"}"#;
        let mut input=std::io::Cursor::new([format!("{}:",body.len()).as_bytes(),body].concat());
        assert_eq!(receive(&mut input).unwrap()["from"],"root");
        assert!(receive(&mut std::io::Cursor::new(b"99999999:")).is_err());
        assert!(receive(&mut std::io::Cursor::new(b"bad:")).is_err());
    }
}

#[cfg(target_os="macos")]
mod startup {
    use super::*;
    use std::{collections::BTreeSet,os::unix::fs::PermissionsExt,path::PathBuf,process::{Command,Stdio},thread,time::Instant};
    // Only the selected exact application bundle may be inspected or asked
    // to terminate. NSRunningApplication.terminate is a graceful request.
    const APP_CONTROL:&str=r#"
ObjC.import('AppKit');
function run(argv) {
    var wanted = argv[0];
    var operation = argv[1];
    var apps = $.NSWorkspace.sharedWorkspace.runningApplications;
    var matches = [];
    for (var i=0; i<Number(apps.count); i++) {
        var app=apps.objectAtIndex(i);
        try {
            // Helpers can report the containing Firefox bundle URL. Only
            // the actual foreground-capable browser application executable
            // is eligible for profile discovery and graceful termination.
            var bundlePath=ObjC.unwrap(app.bundleURL.URLByResolvingSymlinksInPath.path);
            var executablePath=ObjC.unwrap(app.executableURL.URLByResolvingSymlinksInPath.path);
            if (bundlePath === wanted &&
                executablePath === argv[3] &&
                Number(app.activationPolicy) === 0 &&
                !app.terminated) matches.push(app);
        } catch (_) {}
    }
    // NSWorkspace can enumerate multiple records for a PID. Select by
    // process identity, not array length or foreground window order.
    var byPid = {};
    for (var j=0; j<matches.length; j++) {
        var pid=String(matches[j].processIdentifier);
        byPid[pid]=matches[j];
    }
    var pids=Object.keys(byPid);
    if (operation === 'quit') {
        if (!Object.prototype.hasOwnProperty.call(byPid,argv[2])) return 'changed';
        return byPid[argv[2]].terminate ? 'requested' : 'refused';
    }
    return pids.length ? pids.join(',') : 'none';
}
"#;
    fn app_control(bundle:&Path,exe:&Path,operation:&str,pid:Option<u32>)->Result<String>{
        let output=Command::new("/usr/bin/osascript").args(["-l","JavaScript","-e",APP_CONTROL])
            .arg(bundle).arg(operation).arg(pid.map(|v|v.to_string()).unwrap_or_default()).arg(exe).output()?;
        if !output.status.success(){return Err(err("Could not query or gracefully quit the selected Firefox application"));}
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    }
    fn parse_pids(value:&str)->Result<BTreeSet<u32>>{
        if value=="none"{return Ok(BTreeSet::new());}
        value.split(',').map(|v|v.parse::<u32>().ok().filter(|p|*p>1)
            .ok_or_else(||err("Unverified Firefox application process"))).collect()
    }
    fn running(bundle:&Path,exe:&Path)->Result<BTreeSet<u32>>{
        parse_pids(&app_control(bundle,exe,"status",None)?)
    }
    // Discover the live profile from Firefox's own open Places database.
    // Do not infer a default from an arbitrary profile directory or read any
    // browsing history. Refuse ambiguous or unavailable profile identities.
    fn active_profile(pid:u32)->Result<PathBuf>{
        let output=Command::new("/usr/sbin/lsof").args(["-a","-p",&pid.to_string(),"-Fn"]).output()?;
        if !output.status.success(){return Err(err("Cannot identify the existing Firefox profile; refusing to restart"));}
        let mut profiles=BTreeSet::new();
        for line in std::str::from_utf8(&output.stdout)?.lines(){
            let Some(name)=line.strip_prefix('n')else{continue;};
            let path=Path::new(name);
            if path.file_name().and_then(|s|s.to_str())!=Some("places.sqlite"){continue;}
            let Some(dir)=path.parent()else{continue;};
            if dir.is_absolute()&&dir.join("prefs.js").is_file()&&dir.join("compatibility.ini").is_file(){
                profiles.insert(dir.canonicalize()?);
            }
        }
        if profiles.len()!=1{return Err(err("Firefox profile is not uniquely identifiable; refusing to restart"));}
        Ok(profiles.into_iter().next().unwrap())
    }
    // Only use a configured default when it identifies exactly one of
    // the active profile owners. Do not assume a profile name or select the
    // oldest/newest PID. The install-specific defaults may differ across
    // Firefox editions; conflicting active defaults remain ambiguous.
    fn configured_defaults(text:&str,root:&Path)->BTreeSet<PathBuf>{
        let mut defaults=BTreeSet::new();
        let mut in_section=false;
        for line in text.lines(){
            let line=line.trim();
            if line.starts_with('['){in_section=line.ends_with(']')&&line.len()>2;continue;}
            if !in_section{continue;}
            if let Some(value)=line.strip_prefix("Default="){
                let value=value.trim();
                if value.is_empty(){continue;}
                let path=Path::new(value);
                let path=if path.is_absolute(){path.to_owned()}else{root.join(path)};
                if let Ok(path)=path.canonicalize(){defaults.insert(path);}
            }
        }
        defaults
    }
    fn choose_owner(owners:&[(u32,PathBuf)],defaults:&BTreeSet<PathBuf>)->Option<(u32,PathBuf)>{
        if owners.len()==1{return owners.first().cloned();}
        let mut matching=owners.iter().filter(|(_,profile)|defaults.contains(profile));
        let first=matching.next()?;
        if matching.next().is_some(){None}else{Some(first.clone())}
    }
    fn select_owner(pids:&BTreeSet<u32>)->Result<(u32,PathBuf)>{
        let owners:Vec<_>=pids.iter().filter_map(|&pid|active_profile(pid).ok().map(|profile|(pid,profile))).collect();
        let defaults=if owners.len()>1{
            std::env::var_os("HOME").map(PathBuf::from).and_then(|home|{
                let root=home.join("Library/Application Support/Firefox");
                let file=root.join("installs.ini");
                if fs::metadata(&file).ok()?.len()>1024*1024{return None;}
                let text=fs::read_to_string(file).ok()?;
                Some(configured_defaults(&text,&root))
            }).unwrap_or_default()
        }else{BTreeSet::new()};
        choose_owner(&owners,&defaults).ok_or_else(||err(format!(
            "Cannot select Firefox profile safely: {} unique browser PIDs, {} verified profile owners, {} configured defaults; no restart attempted",
            pids.len(),owners.len(),defaults.len())))
    }
    // Only these two Firefox developer-tool preferences are managed.
    // Never change connection authorization, signature verification, enterprise
    // policy, TCP settings, user.js, or preferences belonging to another profile.
    const DEBUGGER_PREFS:[&str;2]=["devtools.chrome.enabled","devtools.debugger.remote-enabled"];

    fn enabled_debugger_preferences(text:&str)->Result<String>{
        let mut output=String::with_capacity(text.len()+160);
        let mut seen=[false;2];
        for line in text.split_inclusive('\n'){
            let mut matched=false;
            for (index,key) in DEBUGGER_PREFS.iter().enumerate(){
                let prefix=format!("user_pref(\"{key}\",");
                if let Some(value)=line.trim().strip_prefix(&prefix){
                    if !matches!(value.trim(),"true);"|"false);"){
                        return Err(err("Unexpected Firefox debugger preference syntax; leaving preferences unchanged"));
                    }
                    if !seen[index]{
                        output.push_str(&format!("user_pref(\"{key}\", true);\n"));
                        seen[index]=true;
                    }
                    matched=true;
                    break;
                }
            }
            if !matched{output.push_str(line);}
        }
        for (index,key) in DEBUGGER_PREFS.iter().enumerate(){
            if !seen[index]{
                if !output.is_empty()&&!output.ends_with('\n'){output.push('\n');}
                output.push_str(&format!("user_pref(\"{key}\", true);\n"));
            }
        }
        Ok(output)
    }

    // Firefox owns prefs.js while running. Only write after the verified
    // profile owner has quit; recheck process identity and original bytes
    // before atomically publishing. Never create a new profile.
    fn enable_debugger_offline(profile:&Path,still_idle:impl Fn()->Result<bool>)->Result<bool>{
        use std::os::unix::fs::OpenOptionsExt;
        let uid=Command::new("/usr/bin/id").arg("-u").output()?;
        if !uid.status.success(){return Err(err("Cannot identify Firefox profile owner"));}
        let uid=std::str::from_utf8(&uid.stdout)?.trim().parse::<u32>()?;
        let directory=fs::symlink_metadata(profile)?;
        if profile.canonicalize()?!=profile||!directory.is_dir()||directory.uid()!=uid||directory.mode()&0o022!=0{
            return Err(err("Unsafe Firefox profile directory"));
        }
        let path=profile.join("prefs.js");
        let meta=fs::symlink_metadata(&path)?;
        if !meta.is_file()||meta.uid()!=uid||meta.nlink()!=1||meta.mode()&0o022!=0||meta.len()>16*1024*1024{
            return Err(err("Unsafe Firefox prefs.js; refusing to edit"));
        }
        if !still_idle()?{return Err(err("Firefox profile is active; preference update deferred"));}
        let original=fs::read_to_string(&path)?;
        let updated=enabled_debugger_preferences(&original)?;
        if updated==original{return Ok(false);}
        let stage_dir=Command::new("/usr/bin/mktemp").arg("-d").arg(profile.join(".cpo-prefs.XXXXXXXX")).output()?;
        if !stage_dir.status.success(){return Err(err("Could not stage Firefox preferences"));}
        let stage_dir=PathBuf::from(std::str::from_utf8(&stage_dir.stdout)?.trim());
        let staged=stage_dir.join("prefs.js");
        let result=(||->Result<()>{
            let dir=fs::symlink_metadata(&stage_dir)?;
            if stage_dir.parent()!=Some(profile)||!dir.is_dir()||dir.uid()!=uid||dir.mode()&0o077!=0{
                return Err(err("Unsafe Firefox preference staging directory"));
            }
            let mut file=fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&staged)?;
            file.write_all(updated.as_bytes())?;
            file.sync_all()?;
            let current=fs::symlink_metadata(&path)?;
            if !still_idle()?||!current.is_file()||current.uid()!=uid||current.nlink()!=1||
                current.dev()!=meta.dev()||current.ino()!=meta.ino()||fs::read_to_string(&path)?!=original{
                return Err(err("Firefox preferences or profile owner changed; update deferred"));
            }
            fs::rename(&staged,&path)?;
            Ok(())
        })();
        let _=fs::remove_file(&staged);
        let _=fs::remove_dir(&stage_dir);
        result?;
        Ok(true)
    }
    struct PrivateSocket{dir:PathBuf}
    impl PrivateSocket{
        fn new()->Result<Self>{
            let output=Command::new("/usr/bin/mktemp").args(["-d","/private/tmp/cpo-rdp.XXXXXXXX"]).output()?;
            if !output.status.success(){return Err(err("Could not create private debugger directory"));}
            let dir=PathBuf::from(std::str::from_utf8(&output.stdout)?.trim());
            let m=fs::symlink_metadata(&dir)?;
            if !dir.starts_with("/private/tmp")||!m.is_dir()||m.file_type().is_symlink()||m.permissions().mode()&0o077!=0{
                return Err(err("Unsafe debugger directory"));
            }
            Ok(Self{dir})
        }
        fn path(&self)->PathBuf{self.dir.join("debug.sock")}
    }
    impl Drop for PrivateSocket{
        fn drop(&mut self){
            // Disconnecting does not necessarily stop Firefox's listener.
            // Remove our private endpoint so it is no longer reachable by
            // pathname; Firefox closes the listener on its next normal quit.
            let _=fs::remove_file(self.path());
            let _=fs::remove_dir(&self.dir);
        }
    }
    fn wait_socket(path:&Path,seconds:u64)->bool{
        let deadline=Instant::now()+Duration::from_secs(seconds);
        loop{
            if fs::symlink_metadata(path).is_ok_and(|m|m.file_type().is_socket()){return true;}
            if Instant::now()>=deadline{return false;}
            thread::sleep(Duration::from_millis(200));
        }
    }
    fn debugger_args<'a>(profile:&'a Path,socket:&'a Path)->[&'a std::ffi::OsStr;4]{
        [std::ffi::OsStr::new("--profile"),profile.as_os_str(),std::ffi::OsStr::new("--start-debugger-server"),socket.as_os_str()]
    }
    pub(super) fn run(exe:&Path,bundle:&Path,xpi:&Path,id:&str,mut report:impl FnMut(&str)->Result<()>)->Result<()>{
        let bundle=bundle.canonicalize()?;
        let exe=exe.canonicalize()?;
        if !exe.starts_with(bundle.join("Contents/MacOS")){return Err(err("Firefox executable outside selected application bundle"));}
        let initial=running(&bundle,&exe)?;
        if initial.is_empty(){return Err(err("No running Firefox session to identify; use the normal-profile UI fallback"));}
        let (pid,profile)=select_owner(&initial)?;
        report(&format!("Firefox: selected verified profile owner PID {pid} from {} unique browser candidates.",initial.len()))?;
        let private=PrivateSocket::new()?;
        let socket=private.path();
        report("Firefox: requesting debugger startup in the current profile using a private Unix socket.")?;
        // Firefox's command-line remote handler forwards to the profile's
        // existing process. No URL, new window, no-remote or new profile.
        let mut remote=Command::new(&exe).args(debugger_args(&profile,&socket))
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        let ready=wait_socket(&socket,8);
        let _=remote.try_wait();
        if ready{
            // An existing listener may be asking for authorization. Never
            // restart to bypass a rejected or unanswered connection prompt.
            return install(&socket,xpi,id);
        }
        if std::env::var_os("CPO_FIREFOX_NO_RESTART").is_some(){
            return Err(err("Debugger not started; restart fallback disabled"));
        }
        // Do not quit while the original command is still waiting on the
        // profile lock: it could acquire the lock during shutdown and race
        // our controlled relaunch.
        if remote.try_wait()?.is_none(){
            return Err(err("Firefox debugger command is still running; restart deferred"));
        }
        let current=running(&bundle,&exe)?;
        if !current.contains(&pid)||select_owner(&current)?!=(pid,profile.clone())||active_profile(pid)?!=profile{
            return Err(err("Firefox session changed; refusing to restart"));
        }
        report("Firefox: debugger unavailable. Requesting one graceful restart of the same profile to enable browser/add-on and remote debugging; open tabs may require session restoration.")?;
        if app_control(&bundle,&exe,"quit",Some(pid))?!="requested"{
            return Err(err("Firefox declined graceful quit; no force quit attempted"));
        }
        let deadline=Instant::now()+Duration::from_secs(25);
        let remaining=loop{
            let live=running(&bundle,&exe)?;
            if live.iter().any(|candidate|!current.contains(candidate)){
                return Err(err("Firefox was relaunched externally; refusing competing launch"));
            }
            if !live.contains(&pid){
                if live.iter().any(|candidate|active_profile(*candidate).is_ok_and(|p|p==profile)){
                    return Err(err("Selected Firefox profile is already running; refusing competing launch"));
                }
                break live;
            }
            if Instant::now()>=deadline{return Err(err("Firefox did not quit; restart cancelled without force"));}
            thread::sleep(Duration::from_millis(250));
        };
        // A remote invocation that is still running may own the old profile
        // or be waiting on its lock. Do not start a competing process.
        if remote.try_wait()?.is_none(){
            return Err(err("Firefox debugger launch is still running; refusing competing restart"));
        }
        if !profile.join("prefs.js").is_file()||!profile.join("compatibility.ini").is_file(){
            return Err(err("Existing Firefox profile disappeared; refusing to create a new profile"));
        }
        // If other browser processes remain, LaunchServices must start
        // the selected existing profile rather than forward to their windows.
        // Firefox's own profile locking remains authoritative.
        let launch_flag=if remaining.is_empty(){"-g"}else{"-gn"};
        let idle=||->Result<bool>{
            let live=running(&bundle,&exe)?;
            if !live.is_subset(&remaining){return Ok(false);}
            // Any surviving browser whose profile cannot be established is
            // treated as ambiguous instead of assuming it is unrelated.
            for candidate in live{
                if active_profile(candidate)?==profile{return Ok(false);}
            }
            Ok(true)
        };
        match enable_debugger_offline(&profile,idle){
            Ok(true)=>report("Firefox: enabled browser/add-on and remote debugging in the verified profile; connection authorization unchanged.")?,
            Ok(false)=>report("Firefox: debugger preferences already enabled; retrying startup.")?,
            Err(error)=>{
                // Do not strand the browser on a failed configuration write.
                if idle().unwrap_or(false){
                    let _=Command::new("/usr/bin/open").args([launch_flag,"-a"]).arg(&bundle)
                        .args(["--args","--profile"]).arg(&profile).status();
                }
                return Err(error);
            }
        }
        let status=Command::new("/usr/bin/open").args([launch_flag,"-a"]).arg(&bundle)
            .arg("--args").args(debugger_args(&profile,&socket)).status()?;
        if !status.success(){
            // The user authorized a restart, not leaving their browser shut.
            // Best-effort normal reopening with the same existing profile.
            if running(&bundle,&exe).is_ok_and(|v|v.is_subset(&remaining)&&!v.iter().any(|p|active_profile(*p).is_ok_and(|p|p==profile))){
                let _=Command::new("/usr/bin/open").args([launch_flag,"-a"]).arg(&bundle)
                    .args(["--args","--profile"]).arg(&profile).status();
            }
            return Err(err("Could not reopen Firefox with the debugger; normal reopening attempted"));
        }
        if !wait_socket(&socket,45){
            return Err(err("Firefox reopened with debugger preferences enabled but no private listener appeared; check Firefox policy or user.js overrides"));
        }
        install(&socket,xpi,id)
    }
    #[cfg(test)]
    mod tests{
        use super::*;
        #[test]fn duplicates_are_not_distinct_processes(){
            assert_eq!(parse_pids("42,42,43").unwrap(),BTreeSet::from([42,43]));
            assert!(parse_pids("42,garbage").is_err());
            assert!(parse_pids("none").unwrap().is_empty());
        }
        #[test]fn owner_selection_requires_unique_profile_or_default(){
            let a=PathBuf::from("/profiles/default");
            let b=PathBuf::from("/profiles/other");
            let owners=vec![(42,a.clone()),(43,b.clone())];
            assert_eq!(choose_owner(&owners[..1],&BTreeSet::new()),Some((42,a.clone())));
            assert_eq!(choose_owner(&owners,&BTreeSet::from([a.clone()])),Some((42,a.clone())));
            assert!(choose_owner(&owners,&BTreeSet::new()).is_none());
            assert!(choose_owner(&owners,&BTreeSet::from([a.clone(),b])).is_none());
            assert!(choose_owner(&[(42,a.clone()),(43,a.clone())],&BTreeSet::from([a])).is_none());
        }
        #[test]fn debugger_preferences_are_idempotent_and_preserve_other_settings(){
            let original="user_pref(\"devtools.chrome.enabled\", false);\nuser_pref(\"devtools.debugger.prompt-connection\", true);\nuser_pref(\"browser.startup.page\", 3);\n";
            let updated=enabled_debugger_preferences(original).unwrap();
            assert!(updated.contains("user_pref(\"devtools.chrome.enabled\", true);"));
            assert!(updated.contains("user_pref(\"devtools.debugger.remote-enabled\", true);"));
            assert!(updated.contains("user_pref(\"devtools.debugger.prompt-connection\", true);"));
            assert!(updated.contains("user_pref(\"browser.startup.page\", 3);"));
            assert_eq!(enabled_debugger_preferences(&updated).unwrap(),updated);
            assert!(enabled_debugger_preferences("user_pref(\"devtools.chrome.enabled\", 7);\n").is_err());
        }
        #[test]fn launch_keeps_exact_profile_and_private_socket(){
            let args=debugger_args(Path::new("/existing profile"),Path::new("/private/tmp/cpo-rdp.test/debug.sock"));
            assert_eq!(args[0],"--profile");
            assert_eq!(args[1],"/existing profile");
            assert_eq!(args[2],"--start-debugger-server");
            assert_eq!(args[3],"/private/tmp/cpo-rdp.test/debug.sock");
        }
    }
}
#[cfg(target_os="macos")]
pub(super) fn start_or_restart(exe:&Path,bundle:&Path,xpi:&Path,id:&str,report:impl FnMut(&str)->Result<()>)->Result<()>{
    startup::run(exe,bundle,xpi,id,report)
}
