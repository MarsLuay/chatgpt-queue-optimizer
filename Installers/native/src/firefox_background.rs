//! Install a validated XPI through a private Firefox RDP Unix socket.
//! macOS can start an ephemeral listener in the existing profile and request
//! a graceful restart once if needed and enable the two developer preferences
//! in the verified offline profile. Never disable connection authorization,
//! expose TCP, force quit the browser, or create a browsing profile.
use super::{err,Result};
use serde_json::{json,Value};
use sha2::{Digest,Sha256};
use std::{fs,io::{self,Read,Write,BufReader},os::unix::{fs::{FileTypeExt,MetadataExt},net::UnixStream},path::{Path,PathBuf},time::{Duration,Instant}};
const MAX:usize=4*1024*1024;
const HANDSHAKE:Duration=Duration::from_secs(90);
const REQUEST:Duration=Duration::from_secs(45);

#[derive(Debug)]
struct DebuggerFailure{kind:&'static str,detail:String}
impl std::fmt::Display for DebuggerFailure{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{write!(f,"{}: {}",self.kind,self.detail)}
}
impl std::error::Error for DebuggerFailure{}
fn failure(kind:&'static str,detail:impl Into<String>)->Box<dyn std::error::Error>{
    Box::new(DebuggerFailure{kind,detail:detail.into()})
}
#[cfg(target_os="macos")]
pub(super) fn authorization_uncertain(error:&(dyn std::error::Error + 'static))->bool{
    error.downcast_ref::<DebuggerFailure>().is_some_and(|e|matches!(e.kind,"authorization-pending"|"authorization-or-disconnect"|"authorization-denied"))
}
fn timed_out(e:&io::Error)->bool{matches!(e.kind(),io::ErrorKind::WouldBlock|io::ErrorKind::TimedOut)}
// Unlike read_exact with a socket timeout, keep already received bytes on
// every EAGAIN/EINTR and enforce an absolute packet/request deadline.
fn read_until(reader:&mut impl Read,mut bytes:&mut [u8],deadline:Instant)->io::Result<()>{
    while !bytes.is_empty(){
        if Instant::now()>=deadline{return Err(io::Error::new(io::ErrorKind::TimedOut,"Firefox packet deadline exceeded"));}
        match reader.read(bytes){
            Ok(0)=>return Err(io::Error::new(io::ErrorKind::UnexpectedEof,"Firefox closed the debugger connection")),
            Ok(n)=>{let (_,rest)=bytes.split_at_mut(n);bytes=rest;}
            Err(e) if timed_out(&e)||e.kind()==io::ErrorKind::Interrupted=>continue,
            Err(e)=>return Err(e),
        }
    }
    Ok(())
}
fn receive(reader:&mut impl Read,deadline:Instant)->Result<Value>{
    let mut header=Vec::new();
    loop{
        let mut b=[0];read_until(reader,&mut b,deadline)?;
        if b[0]==b':'{break;}
        if !b[0].is_ascii_digit()||header.len()>=8{return Err(failure("protocol-error","Invalid Firefox debugger packet header"));}
        header.push(b[0]);
    }
    let n=std::str::from_utf8(&header)?.parse::<usize>()?;
    if n==0||n>MAX{return Err(failure("protocol-error","Firefox debugger packet exceeds bound"));}
    let mut body=vec![0;n];read_until(reader,&mut body,deadline)?;
    let value:Value=serde_json::from_slice(&body)?;
    if !value.is_object(){return Err(failure("protocol-error","Expected Firefox RDP object"));}
    Ok(value)
}
struct Session{stream:UnixStream,reader:BufReader<UnixStream>}
impl Session{
    fn request(&mut self,packet:Value,actor:&str,field:&str)->Result<Value>{
        let body=serde_json::to_vec(&packet)?;
        write!(self.stream,"{}:",body.len())?;
        self.stream.write_all(&body)?;self.stream.flush()?;
        let deadline=Instant::now()+REQUEST;
        for _ in 0..256{
            let response=receive(&mut self.reader,deadline)?;
            if response["from"].as_str()!=Some(actor){continue;}
            if let Some(code)=response["error"].as_str(){
                // Do not echo browser-provided messages containing local paths.
                let code=if code.len()<=64&&code.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_'){code}else{"unknown"};
                return Err(failure("request-rejected",format!("Firefox rejected operation ({code})")));
            }
            if response.get("type").is_some(){continue;}
            if response.get(field).is_some(){return Ok(response);}
            return Err(failure("protocol-error",format!("Firefox response missing {field}")));
        }
        Err(failure("protocol-error","Too many unrelated Firefox debugger packets"))
    }
    fn addons(&mut self)->Result<Vec<Value>>{
        let reply=self.request(json!({"to":"root","type":"listAddons","iconDataURL":false}),"root","addons")?;
        reply["addons"].as_array().cloned().ok_or_else(||failure("protocol-error","Firefox add-on inventory is not an array"))
    }
}
fn socket_identity(socket:&Path)->Result<(u64,u64)>{
    if !socket.is_absolute()||socket.canonicalize()?!=socket{return Err(failure("unsafe-socket","Debugger socket must be an absolute canonical path"));}
    let m=fs::symlink_metadata(socket)?;
    let parent=fs::symlink_metadata(socket.parent().ok_or_else(||err("Debugger socket directory required"))?)?;
    let uid=std::process::Command::new("/usr/bin/id").arg("-u").output()?;
    if !uid.status.success(){return Err(err("Cannot identify current debugger user"));}
    let uid=std::str::from_utf8(&uid.stdout)?.trim().parse::<u32>()?;
    if !m.file_type().is_socket()||m.uid()!=uid||!parent.is_dir()||parent.uid()!=uid||parent.mode()&0o077!=0{
        return Err(failure("unsafe-socket","Debugger socket must be owned by the current user in a private directory"));
    }
    Ok((m.dev(),m.ino()))
}
fn connect(socket:&Path)->Result<UnixStream>{
    let identity=socket_identity(socket)?;
    // Retry only failed connect calls: once connected, authorization may
    // be pending and the same connection must be retained.
    let deadline=Instant::now()+Duration::from_secs(8);
    loop{
        if socket_identity(socket)?!=identity{return Err(failure("stale-socket","Debugger socket was replaced; refusing another endpoint"));}
        match UnixStream::connect(socket){
            Ok(stream)=>{
                if socket_identity(socket)?!=identity{return Err(failure("stale-socket","Debugger socket changed during connect"));}
                return Ok(stream);
            }
            Err(e) if matches!(e.kind(),io::ErrorKind::ConnectionRefused|io::ErrorKind::Interrupted)&&Instant::now()<deadline=>{
                std::thread::sleep(Duration::from_millis(250));
            }
            Err(e)=>return Err(failure("socket-unreachable",format!("Firefox debugger connection failed: {e}"))),
        }
    }
}
#[cfg(target_os="macos")]
fn peer_pid(stream:&UnixStream)->Result<u32>{
    use std::os::fd::AsRawFd;
    use std::ffi::{c_int,c_void};
    extern "C"{fn getsockopt(fd:c_int,level:c_int,name:c_int,value:*mut c_void,len:*mut u32)->c_int;}
    // Darwin SOL_LOCAL=0, LOCAL_PEERPID=2; socket credential, not a
    // PID inferred from an endpoint name or a browser window.
    let mut pid:c_int=0;let mut len=std::mem::size_of::<c_int>() as u32;
    let result=unsafe{getsockopt(stream.as_raw_fd(),0,2,(&mut pid as *mut c_int).cast(),&mut len)};
    if result!=0||len!=std::mem::size_of::<c_int>() as u32||pid<=1{return Err(failure("profile-unverified","Cannot verify debugger peer process"));}
    Ok(pid as u32)
}
struct Artifact{version:String,digest:String,source_hash:String}
struct ArchiveIdentity{version:String,source_hash:String,receipt:Option<String>}
// Match the packager's deterministic tree fingerprint. AMO's META-INF
// signature files are not part of our source payload; all other bytes are.
fn archive_identity<R:Read+io::Seek>(archive:&mut zip::ZipArchive<R>,id:&str,signed:bool)->Result<ArchiveIdentity>{
    let manifest:Value={
        let entry=archive.by_name("manifest.json")?;
        if entry.size()>1024*1024{return Err(err("XPI manifest exceeds bound"));}
        serde_json::from_reader(entry)?
    };
    if manifest["browser_specific_settings"]["gecko"]["id"].as_str()!=Some(id){return Err(err("XPI identity mismatch"));}
    let version=manifest["version"].as_str().filter(|s|!s.is_empty()).ok_or_else(||err("XPI version missing"))?.to_owned();
    let receipt=match archive.by_name(".cpo-source.json"){
        Ok(entry) if entry.size()<=4096=>{
            let value:Value=serde_json::from_reader(entry)?;
            value["source_hash"].as_str().filter(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit())).map(str::to_owned)
        }
        _=>None,
    };
    let mut files=Vec::new();let mut names=std::collections::BTreeSet::new();let mut total=0u64;
    if archive.len()>20000{return Err(err("XPI contains too many entries"));}
    for i in 0..archive.len(){
        let entry=archive.by_index(i)?;
        if entry.is_dir(){continue;}
        let name=entry.name().to_owned();
        if name.contains('\\')||name.split('/').any(|part|part.is_empty()||part=="."||part=="..")||!names.insert(name.clone()){
            return Err(err("Invalid or duplicate XPI entry"));
        }
        if (signed&&name.starts_with("META-INF/"))||name.rsplit('/').next()==Some(".cpo-source.json"){continue;}
        total=total.checked_add(entry.size()).ok_or_else(||err("XPI size overflow"))?;
        if total>512*1024*1024{return Err(err("XPI expanded payload exceeds bound"));}
        files.push((name,i));
    }
    files.sort_by(|a,b|a.0.split('/').cmp(b.0.split('/')));
    let mut hash=Sha256::new();
    for (name,i) in files{
        let entry=archive.by_index(i)?;
        let size=entry.size();
        let mut bytes=Vec::new();
        entry.take(size+1).read_to_end(&mut bytes)?;
        if bytes.len() as u64!=size{return Err(err("XPI entry size changed"));}
        if name=="manifest.json"{
            let mut value:Value=serde_json::from_slice(&bytes)?;
            value["version"]=json!("0.0.0");
            bytes=serde_json::to_vec(&value)?;
        }
        hash.update((name.len() as u64).to_le_bytes());hash.update(name.as_bytes());
        hash.update((bytes.len() as u64).to_le_bytes());hash.update(&bytes);
    }
    let source_hash=format!("{:x}",hash.finalize());
    Ok(ArchiveIdentity{version,source_hash,receipt})
}
fn artifact(xpi:&Path,id:&str)->Result<Artifact>{
    if !xpi.is_absolute()||xpi.canonicalize()?!=xpi{return Err(err("Absolute canonical XPI path required"));}
    let m=fs::symlink_metadata(xpi)?;
    if !m.is_file()||m.len()>256*1024*1024{return Err(err("Unsafe XPI file"));}
    let bytes=fs::read(xpi)?;
    let digest=format!("{:x}",Sha256::digest(&bytes));
    let expected_name=format!("chatgpt-queue-optimizer-{digest}.xpi");
    if xpi.file_name().and_then(|v|v.to_str())!=Some(expected_name.as_str()){return Err(err("XPI filename does not match packaged SHA-256"));}
    let mut archive=zip::ZipArchive::new(io::Cursor::new(bytes))?;
    let identity=archive_identity(&mut archive,id,false)?;
    if identity.receipt.as_deref()!=Some(identity.source_hash.as_str()){
        return Err(err("XPI payload does not match the packaged source fingerprint"));
    }
    Ok(Artifact{version:identity.version,digest,source_hash:identity.source_hash})
}
fn file_uri(uri:&str)->Option<PathBuf>{
    let raw=uri.strip_prefix("file://")?;
    if !raw.starts_with('/')||raw.contains(['?','#']){return None;}
    let raw=raw.as_bytes();let mut decoded=Vec::with_capacity(raw.len());let mut i=0;
    while i<raw.len(){
        if raw[i]==b'%'{
            let code=std::str::from_utf8(raw.get(i+1..i+3)?).ok()?;
            decoded.push(u8::from_str_radix(code,16).ok()?);i+=3;
        }else{decoded.push(raw[i]);i+=1;}
    }
    if decoded.contains(&0){return None;}
    Some(PathBuf::from(String::from_utf8(decoded).ok()?))
}
fn matches_addon(addons:&[Value],xpi:&Path,id:&str,expected:&Artifact)->Result<bool>{
    let mut found=addons.iter().filter(|a|a["id"].as_str()==Some(id));
    let Some(addon)=found.next()else{return Ok(false);};
    if found.next().is_some(){return Err(failure("identity-unverified","Ambiguous installed add-on identity"));}
    if addon["temporarilyInstalled"]!=true{return Ok(false);}
    let Some(source)=addon["url"].as_str().and_then(file_uri)else{return Ok(false);};
    if source.canonicalize().ok().as_deref()!=Some(xpi){return Ok(false);}
    // Current Firefox listAddons descriptors expose the source URL, but
    // not necessarily a version. Verify the referenced actual XPI bytes
    // and manifest; reject a conflicting version if the actor supplies it.
    if addon["version"].as_str().is_some_and(|v|v!=expected.version){return Ok(false);}
    let actual=artifact(xpi,id)?;
    Ok(actual.version==expected.version&&actual.digest==expected.digest&&actual.source_hash==expected.source_hash&&addon["debuggable"]!=false)
}
fn install_verified(socket:&Path,xpi:&Path,id:&str,verify_peer:impl Fn(&UnixStream)->Result<()>,mut report:impl FnMut(&str)->Result<()>)->Result<()>{
    let expected=artifact(xpi,id)?;
    let stream=connect(socket)?;
    verify_peer(&stream)?;
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    stream.set_write_timeout(Some(Duration::from_secs(4)))?;
    let mut session=Session{reader:BufReader::new(stream.try_clone()?),stream};
    report("Firefox: debugger socket connected; awaiting authorized root greeting on the same connection.")?;
    let greeting=receive(&mut session.reader,Instant::now()+HANDSHAKE).map_err(|e|{
        if let Some(io)=e.downcast_ref::<io::Error>(){
            if timed_out(io){return failure("authorization-pending","No root greeting before deadline; approve the Firefox connection prompt if shown. No reconnect or restart attempted.");}
            if matches!(io.kind(),io::ErrorKind::UnexpectedEof|io::ErrorKind::ConnectionReset|io::ErrorKind::BrokenPipe){return failure("authorization-or-disconnect","Firefox closed the connection before the root greeting; authorization may have been declined. No automatic retry.");}
        }
        failure("protocol-error",format!("Invalid Firefox root greeting: {e}"))
    })?;
    if greeting.get("error").is_some(){return Err(failure("authorization-denied","Firefox returned an error before the root greeting"));}
    if greeting["from"]!="root"||greeting["applicationType"]!="browser"||!greeting["traits"].is_object(){return Err(failure("protocol-error","Not a Firefox browser RDP root greeting"));}
    verify_peer(&session.stream)?;
    let root=session.request(json!({"to":"root","type":"getRoot"}),"root","addonsActor")?;
    let actor=root["addonsActor"].as_str().filter(|s|!s.is_empty()).ok_or_else(||failure("protocol-error","Firefox debugger has no add-ons actor"))?.to_owned();
    let current=session.addons()?;
    report("Firefox: authorized root and add-on inventory responsive.")?;
    if matches_addon(&current,xpi,id,&expected)?{
        return report(&format!("Firefox: already active temporary add-on {id} v{} (XPI SHA-256 {}; source SHA-256 {}); no reinstall.",expected.version,expected.digest,expected.source_hash));
    }
    let path=xpi.to_str().ok_or_else(||err("Firefox XPI path is not UTF-8"))?;
    verify_peer(&session.stream)?;
    let packet=json!({"to":actor,"type":"installTemporaryAddon","addonPath":path,"openDevTools":false});
    let mut result=session.request(packet.clone(),&actor,"addon");
    // Retry at most once only after an explicit transient rejection.
    // A timeout/disconnect is ambiguous: never replay a mutation blindly.
    if result.as_ref().err().and_then(|e|e.downcast_ref::<DebuggerFailure>()).is_some_and(|e|
        e.kind=="request-rejected"&&["(busy)","(temporarilyUnavailable)","(notReady)"].iter().any(|code|e.detail.ends_with(code))){
        std::thread::sleep(Duration::from_millis(500));
        verify_peer(&session.stream)?;
        if matches_addon(&session.addons()?,xpi,id,&expected)?{
            return report(&format!("Firefox: verified temporary add-on {id} v{} (XPI SHA-256 {}; source SHA-256 {}).",expected.version,expected.digest,expected.source_hash));
        }
        result=session.request(packet,&actor,"addon");
    }
    let reply=result?;
    if reply["addon"]["id"].as_str()!=Some(id){return Err(failure("identity-unverified","Firefox temporary add-on reply identity mismatch"));}
    for _ in 0..8{
        verify_peer(&session.stream)?;
        if matches_addon(&session.addons()?,xpi,id,&expected)?{
            return report(&format!("Firefox: verified live temporary add-on {id} v{} (XPI SHA-256 {}; source SHA-256 {}).",expected.version,expected.digest,expected.source_hash));
        }
        std::thread::sleep(Duration::from_millis(400));
    }
    Err(failure("identity-unverified","Firefox acknowledged installation but live temporary add-on source/version could not be verified"))
}
#[cfg(not(target_os="macos"))]
pub(super) fn install(socket:&Path,xpi:&Path,id:&str,report:impl FnMut(&str)->Result<()>)->Result<()>{
    install_verified(socket,xpi,id,|_|Ok(()),report)
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn bounded_rdp_packets(){
        let body=br#"{"from":"root"}"#;
        let mut input=io::Cursor::new([format!("{}:",body.len()).as_bytes(),body].concat());
        assert_eq!(receive(&mut input,Instant::now()+REQUEST).unwrap()["from"],"root");
        assert!(receive(&mut io::Cursor::new(b"99999999:"),Instant::now()+REQUEST).is_err());
        assert!(receive(&mut io::Cursor::new(b"bad:"),Instant::now()+REQUEST).is_err());
    }
    #[test]fn partial_frames_survive_temporary_read_errors(){
        struct Fragment{data:io::Cursor<Vec<u8>>,pause:bool}
        impl Read for Fragment{fn read(&mut self,out:&mut [u8])->io::Result<usize>{
            self.pause=!self.pause;
            if self.pause{return Err(io::Error::from(io::ErrorKind::WouldBlock));}
            let n=out.len().min(1);self.data.read(&mut out[..n])
        }}
        let body=br#"{"from":"root"}"#;
        let mut reader=Fragment{data:io::Cursor::new([format!("{}:",body.len()).as_bytes(),body].concat()),pause:false};
        assert_eq!(receive(&mut reader,Instant::now()+REQUEST).unwrap()["from"],"root");
    }
    #[test]fn source_fingerprint_matches_packager_and_ignores_signatures(){
        fn archive(signed:bool,version:&str)->Vec<u8>{
            let mut writer=zip::ZipWriter::new(io::Cursor::new(Vec::new()));
            let options=zip::write::FileOptions::default();
            for (name,body) in [
                ("manifest.json",serde_json::to_vec(&json!({"version":version,"browser_specific_settings":{"gecko":{"id":"test@cpo"}}})).unwrap()),
                ("a/x.js",b"one".to_vec()),("a.txt",b"two".to_vec())
            ]{
                writer.start_file(name,options).unwrap();writer.write_all(&body).unwrap();
            }
            if signed{writer.start_file("META-INF/signature",options).unwrap();writer.write_all(b"signature").unwrap();}
            writer.finish().unwrap().into_inner()
        }
        let mut a=zip::ZipArchive::new(io::Cursor::new(archive(false,"1.0"))).unwrap();
        let mut b=zip::ZipArchive::new(io::Cursor::new(archive(true,"1.1"))).unwrap();
        let a=archive_identity(&mut a,"test@cpo",false).unwrap();
        let b=archive_identity(&mut b,"test@cpo",true).unwrap();
        assert_eq!(a.source_hash,b.source_hash);
        assert_ne!(a.version,b.version);
    }
    #[test]fn only_local_file_urls_are_accepted(){
        assert_eq!(file_uri("file:///private/a%20b.xpi"),Some(PathBuf::from("/private/a b.xpi")));
        assert!(file_uri("file://remote/a.xpi").is_none());
        assert!(file_uri("file:///bad%00.xpi").is_none());
        assert!(file_uri("https://example.com/a.xpi").is_none());
    }
}

#[cfg(target_os="macos")]
mod startup {
    use super::*;
    use std::{collections::BTreeSet,os::unix::fs::PermissionsExt,process::{Command,Stdio},thread};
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
    fn verify_owner(stream:&UnixStream,bundle:&Path,exe:&Path,pid:u32,profile:&Path)->Result<()>{
        if peer_pid(stream)?!=pid||!running(bundle,exe)?.contains(&pid)||active_profile(pid)?!=profile{
            return Err(failure("profile-mismatch","Debugger peer does not own the selected Firefox profile"));
        }
        Ok(())
    }
    pub(super) fn existing(exe:&Path,bundle:&Path,socket:&Path,xpi:&Path,id:&str,mut report:impl FnMut(&str)->Result<()>)->Result<()>{
        let bundle=bundle.canonicalize()?;let exe=exe.canonicalize()?;
        let (pid,profile)=select_owner(&running(&bundle,&exe)?)?;
        report_signed(&profile,id,xpi,&mut report)?;
        install_verified(socket,xpi,id,|stream|verify_owner(stream,&bundle,&exe,pid,&profile),report)
    }
    // Independent signed state is inspected before the same-ID temporary
    // add-on can shadow it. Browser-owned metadata is read, never edited.
    fn report_signed(profile:&Path,id:&str,local_xpi:&Path,report:&mut impl FnMut(&str)->Result<()>)->Result<()>{
        let inspect=(||->Result<String>{
            let path=profile.join("extensions.json");
            let meta=fs::symlink_metadata(&path)?;
            if !meta.is_file()||meta.len()>16*1024*1024{return Err(err("Unsafe Firefox add-on metadata"));}
            let data:Value=serde_json::from_slice(&fs::read(path)?)?;
            let addons=data["addons"].as_array().ok_or_else(||err("Firefox add-on metadata missing"))?;
            let signed:Vec<_>=addons.iter().filter(|a|a["id"].as_str()==Some(id)&&a["temporarilyInstalled"]!=true&&a["location"]=="app-profile"&&a["signedState"].as_i64().is_some_and(|v|v>=2)).collect();
            if signed.len()!=1{return Ok("Firefox signed lane: no unique signed profile add-on verified; normal AMO deployment remains independent.".into());}
            let addon=signed[0];
            let installed=profile.join("extensions").join(format!("{id}.xpi"));
            if installed.canonicalize()?!=installed{return Err(err("Signed add-on archive resolves outside selected profile"));}
            let expected=artifact(local_xpi,id)?;
            let archive_meta=fs::symlink_metadata(&installed)?;
            if !archive_meta.is_file()||archive_meta.len()>256*1024*1024{return Err(err("Unsafe signed Firefox archive"));}
            let mut archive=zip::ZipArchive::new(fs::File::open(&installed)?)?;
            let actual=archive_identity(&mut archive,id,true)?;
            if addon["version"].as_str()!=Some(actual.version.as_str()){return Err(err("Signed add-on version does not match profile metadata"));}
            let state=if addon["active"]==true{"active"}else{"not active"};
            let receipt=if actual.receipt.as_deref()==Some(actual.source_hash.as_str()){"receipt verified"}else{"receipt missing or differs from payload"};
            let source=if actual.source_hash==expected.source_hash{"source payload matches local package"}else{"source payload differs from local package"};
            Ok(format!("Firefox signed lane: profile metadata reports signed v{} ({state}); {source}; {receipt}. Source SHA-256 {}. Signature trust remains Firefox-owned.",actual.version,actual.source_hash))
        })();
        match inspect{Ok(message)=>report(&message),Err(_)=>report("Firefox signed lane: installed version/source not verified; unsigned deployment remains independent.")}
    }
    pub(super) fn run(exe:&Path,bundle:&Path,xpi:&Path,id:&str,mut report:impl FnMut(&str)->Result<()>)->Result<()>{
        let bundle=bundle.canonicalize()?;
        let exe=exe.canonicalize()?;
        if !exe.starts_with(bundle.join("Contents/MacOS")){return Err(err("Firefox executable outside selected application bundle"));}
        let initial=running(&bundle,&exe)?;
        if initial.is_empty(){return Err(err("No running Firefox session to identify; use the normal-profile UI fallback"));}
        let (pid,profile)=select_owner(&initial)?;
        report(&format!("Firefox: selected verified profile owner PID {pid} from {} unique browser candidates.",initial.len()))?;
        report_signed(&profile,id,xpi,&mut report)?;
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
            return install_verified(&socket,xpi,id,|stream|verify_owner(stream,&bundle,&exe,pid,&profile),report);
        }
        if std::env::var_os("CPO_FIREFOX_NO_RESTART").is_some()||std::env::var("CPO_FIREFOX_ALLOW_RESTART").as_deref()!=Ok("1"){
            return Err(err("Debugger not started; preserving the running browser session (restart requires CPO_FIREFOX_ALLOW_RESTART=1)"));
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
        let deadline=Instant::now()+Duration::from_secs(20);
        let new_pid=loop{
            let live=running(&bundle,&exe)?;
            if let Some((owner,actual))=select_owner(&live).ok(){if actual==profile&&!remaining.contains(&owner){break owner;}}
            if Instant::now()>=deadline{return Err(failure("profile-unverified","Reopened profile owner not verified"));}
            thread::sleep(Duration::from_millis(250));
        };
        install_verified(&socket,xpi,id,|stream|verify_owner(stream,&bundle,&exe,new_pid,&profile),report)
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

#[cfg(target_os="macos")]
pub(super) fn install_existing(exe:&Path,bundle:&Path,socket:&Path,xpi:&Path,id:&str,report:impl FnMut(&str)->Result<()>)->Result<()>{
    startup::existing(exe,bundle,socket,xpi,id,report)
}
