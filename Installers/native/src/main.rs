#[cfg(windows)]
mod windows_ui;
mod secrets;
mod wasm_bindings;
mod browser_api_bindings;
mod history_viewer_bindings;
mod history_store_bindings;
mod queue_bindings;
mod content_bindings;
mod popup_bindings;
mod lite_bindings;
mod browser_bridge_bindings;
mod background_bindings;
mod local_artifacts;
mod installer;
#[cfg(test)]
mod release_tests;
use serde_json::{json, Value};
use std::{env, fs, io::{self, Write, BufRead, BufReader}, path::{Path, PathBuf}, process::{Command, Stdio}, time::{SystemTime, UNIX_EPOCH}};
use zip::{ZipWriter, write::FileOptions};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const ID: &str = "chatgpt-queue-optimizer@marsluay.local";
const FILES: &[&str] = &["manifest.json","background.js","rust-queue-bridge.js","content.js","rust-browser-bindings.js","rust-browser-bridge.js","utils.js","popup.html","popup.js","lite.html","lite.js","options.html","history-viewer.html","history-viewer.js","history-store.js","history-viewer.css","styles.css","icon_16.png","icon_48.png","icon_128.png","optimizer_core.wasm","optimizer_browser.wasm","optimizer_history.wasm","optimizer_queue.wasm"];
const MODULES: &[(&str,&str)] = &[("optimizer_core","optimizer_core.rs"),("optimizer_browser","browser_engine.rs"),("optimizer_history","history_engine.rs"),("optimizer_queue","queue_engine.rs")];
fn err(message: impl Into<String>) -> Box<dyn std::error::Error> { io::Error::new(io::ErrorKind::Other,message.into()).into() }
fn stamp()->u128 {SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()}
#[cfg(test)]
fn fixture_stamp()->String{
    static NEXT:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0);
    format!("{}-{}",stamp(),NEXT.fetch_add(1,std::sync::atomic::Ordering::Relaxed))
}
// Keep the source checkout and all generated output separate in external
// installer mode. Standalone development and release builds retain their
// original layout. Children inherit the same explicit artifact root.
fn artifact_root(repo:&Path)->PathBuf{
    env::var_os("CPO_ARTIFACT_ROOT").map(PathBuf::from).unwrap_or_else(||repo.to_owned())
}
fn build_root(repo:&Path)->PathBuf{artifact_root(repo).join("build")}
fn validate_artifact_root(repo:&Path)->Result<()>{
    let Some(value)=env::var_os("CPO_ARTIFACT_ROOT")else{return Ok(());};
    #[cfg(target_os="macos")]{
        use std::os::unix::fs::MetadataExt;
        let path=PathBuf::from(value);
        let base=PathBuf::from(env::var_os("INSTALL_DEPENDENCIES_EXTERNAL_ROOT").ok_or_else(||err("External installer root missing"))?);
        let mount=base.parent().ok_or_else(||err("External installer mount missing"))?;
        let mut hash=0xcbf29ce484222325u64;
        for b in repo.as_os_str().as_encoded_bytes(){hash=(hash^u64::from(*b)).wrapping_mul(0x100000001b3);}
        if mount.parent()!=Some(Path::new("/Volumes"))||path!=base.join(format!("queue-optimizer-{hash:016x}"))||
            path.canonicalize()?!=path||base.canonicalize()?!=base||path.starts_with(repo){
            return Err(err("Invalid external Queue Optimizer artifact root"));
        }
        let root=fs::symlink_metadata(&base)?;
        let m=fs::symlink_metadata(&path)?;
        let volume=fs::symlink_metadata(mount)?;
        let internal=fs::metadata("/System/Volumes/Data")?;
        let uid=std::process::Command::new("/usr/bin/id").arg("-u").output()?;
        if !uid.status.success(){return Err(err("Cannot verify artifact owner"));}
        let uid=std::str::from_utf8(&uid.stdout)?.trim().parse::<u32>()?;
        if uid==0||!root.is_dir()||!m.is_dir()||!volume.is_dir()||root.uid()!=uid||m.uid()!=uid||
            root.mode()&0o077!=0||m.mode()&0o077!=0||root.dev()!=m.dev()||root.dev()!=volume.dev()||root.dev()==internal.dev(){
            return Err(err("External artifact root is not private on a separate volume"));
        }
        // Reject redirected descendants before any generation or publication.
        fn check(path:&Path,uid:u32,dev:u64)->Result<()>{
            for entry in fs::read_dir(path)?{
                let entry=entry?;let m=fs::symlink_metadata(entry.path())?;
                if m.uid()!=uid||m.dev()!=dev||m.mode()&0o022!=0||(!m.is_dir()&&!m.is_file()){
                    return Err(err("Unsafe external artifact cache entry"));
                }
                if m.is_dir(){check(&entry.path(),uid,dev)?;}
            }
            Ok(())
        }
        check(&path,uid,root.dev())?;
        Ok(())
    }
    #[cfg(not(target_os="macos"))]{let _=(repo,value);Err(err("External installer artifact root is supported only on macOS"))}
}
fn checked(command:&mut Command)->Result<()> {
    let status=command.status()?;
    if !status.success(){return Err(err(format!("Child process failed: {status}")));}
    Ok(())
}
fn build_wasm(repo:&Path, stage:&Path)->Result<()> {
    let target="wasm32-unknown-unknown";
    let (opt,strip,debug)=wasm_profile()?;
    let lib=Command::new("rustc").args(["--print","target-libdir","--target",target]).output()?;
    if !lib.status.success(){return Err(err("Rust target discovery failed"));}
    let lib=PathBuf::from(String::from_utf8(lib.stdout)?.trim());
    let installed=fs::read_dir(lib).ok().into_iter().flatten().flatten()
        .any(|e|e.file_name().to_string_lossy().starts_with("libcore-"));
    if !installed {checked(Command::new("rustup").args(["target","add",target]))?;}
    for &(name,source) in MODULES {
        let output=stage.join(format!("{name}.wasm"));
        checked(Command::new("rustc").current_dir(repo)
            .args(["--edition=2021","--crate-name",name,"--crate-type","cdylib","--target",target,
                "-C",opt,"-C","panic=abort","-C",strip,"-C",debug,"-C","link-arg=-zstack-size=16384"])
            .arg(repo.join("rust").join(source)).arg("-o").arg(&output))?;
        let bytes=fs::read(&output)?;
        if !bytes.starts_with(b"\0asm\x01\0\0\0"){return Err(err("Invalid generated WASM module"));}
        println!("Built {} ({} bytes)",name,bytes.len());
    }
    browser_bridge_bindings::generate(stage)?;
    wasm_bindings::generate(repo,stage)?;
    browser_api_bindings::generate(stage)?;
    history_viewer_bindings::generate(stage)?;
    history_store_bindings::generate(stage)?;
    queue_bindings::generate(stage)?;
    content_bindings::generate(stage)?;
    popup_bindings::generate(stage)?;
    lite_bindings::generate(stage)?;
    background_bindings::generate(stage)?;
    Ok(())
}
fn firefox_manifest(base:&Value)->Result<Value>{
    if base["manifest_version"]!=3 || !base["version"].is_string() || !base["action"].is_object(){return Err(err("Invalid Chromium manifest"));}
    let mut permissions=Vec::<String>::new();
    for key in ["permissions","host_permissions"]{
        if let Some(items)=base[key].as_array(){for item in items{permissions.push(item.as_str().ok_or_else(||err("Invalid permission"))?.to_string());}}
    }
    permissions.extend(["cookies".to_owned(), "contextualIdentities".to_owned()]);
    permissions.sort();permissions.dedup();
    Ok(json!({
        "manifest_version":2,"name":base["name"],"description":base["description"],"version":base["version"],
        "offline_enabled":base["offline_enabled"].as_bool().unwrap_or(true),
        "browser_action":base["action"],
        "background":{"scripts":["utils.js","rust-queue-bridge.js","rust-browser-bindings.js","rust-browser-bridge.js","background.js"],"persistent":true},
        "options_ui":{"page":"options.html","open_in_tab":true},
        "commands":base["commands"],"content_scripts":base["content_scripts"],"permissions":permissions,"icons":base["icons"],
        "content_security_policy":"script-src 'self' 'wasm-unsafe-eval'; object-src 'self'",
        "web_accessible_resources":["optimizer_core.wasm","optimizer_browser.wasm","optimizer_queue.wasm","icon_16.png","icon_48.png","icon_128.png","popup.html","popup.js","styles.css"],
        "browser_specific_settings":{"gecko":{"id":ID,"strict_min_version":"140.0","data_collection_permissions":{"required":["none"]}},"gecko_android":{"strict_min_version":"142.0"}}
    }))
}
fn copy_tree(src:&Path,dst:&Path)->Result<()>{
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)?{
        let entry=entry?;let kind=entry.file_type()?;let dest=dst.join(entry.file_name());
        if kind.is_dir(){copy_tree(&entry.path(),&dest)?;}
        else if kind.is_file(){fs::copy(entry.path(),dest)?;}
        else{return Err(err("Refusing non-regular package asset"));}
    }
    Ok(())
}
fn archive(dir:&Path,out:&Path)->Result<()>{
    fn add(zip:&mut ZipWriter<fs::File>,root:&Path,dir:&Path)->Result<()>{
        let mut entries=fs::read_dir(dir)?.collect::<std::result::Result<Vec<_>,_>>()?;
        entries.sort_by_key(|e|e.file_name());
        for entry in entries{
            let path=entry.path();
            if entry.file_type()?.is_dir(){add(zip,root,&path)?;}
            else if entry.file_type()?.is_file(){
                let name=path.strip_prefix(root)?.to_str().ok_or_else(||err("Invalid asset name"))?.replace('\\',"/");
                zip.start_file(name,FileOptions::default().compression_method(zip::CompressionMethod::Deflated))?;
                io::copy(&mut fs::File::open(path)?,zip)?;
            }else{return Err(err("Invalid archive asset"));}
        }
        Ok(())
    }
    let mut zip=ZipWriter::new(fs::File::create(out)?);add(&mut zip,dir,dir)?;zip.finish()?;Ok(())
}
// Replace only generated outputs, preserving the old artifact if the rename fails.
fn publish_path(from:&Path,to:&Path)->Result<()>{
    let backup=to.with_extension(format!("old-{}-{}",std::process::id(),stamp()));
    if to.exists(){fs::rename(to,&backup)?;}
    if let Err(e)=fs::rename(from,to){if backup.exists(){let _=fs::rename(&backup,to);}return Err(e.into());}
    if backup.is_dir(){fs::remove_dir_all(backup)?;}else if backup.exists(){fs::remove_file(backup)?;}
    Ok(())
}
struct Cleanup(PathBuf);
impl Drop for Cleanup{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}

fn wasm_profile()->Result<(&'static str,&'static str,&'static str)>{
    match env::var("CPO_WASM_PROFILE").as_deref(){
        Ok("build")=>Ok(("opt-level=3","strip=symbols","debuginfo=0")),
        Ok("dev")=>Ok(("opt-level=0","strip=none","debuginfo=1")),
        Ok("standard")|Err(env::VarError::NotPresent)=>Ok(("opt-level=z","strip=symbols","debuginfo=0")),
        _=>Err(err("Invalid CPO_WASM_PROFILE")),
    }
}
fn generated_asset(asset:&str)->bool{
    asset.ends_with(".wasm")||[wasm_bindings::OUTPUT,browser_api_bindings::OUTPUT,
        history_viewer_bindings::OUTPUT,history_store_bindings::OUTPUT,queue_bindings::OUTPUT,
        content_bindings::OUTPUT,lite_bindings::OUTPUT,popup_bindings::OUTPUT,
        browser_bridge_bindings::OUTPUT,background_bindings::OUTPUT].contains(&asset)
}
fn cache_hash(paths:impl IntoIterator<Item=PathBuf>,seed:&[u8])->Result<String>{
    use sha2::{Digest,Sha256};
    fn add(h:&mut Sha256,path:&Path)->Result<()>{
        let meta=fs::symlink_metadata(path)?;
        let name=path.to_str().ok_or_else(||err("Non-UTF-8 cache input path"))?.as_bytes();
        h.update((name.len() as u64).to_le_bytes());h.update(name);
        if meta.is_dir(){
            h.update(b"D");
            let mut children=fs::read_dir(path)?.collect::<std::result::Result<Vec<_>,_>>()?;
            children.sort_by_key(|e|e.file_name());
            for child in children{add(h,&child.path())?;}
        }else if meta.is_file(){
            h.update(b"F");h.update(meta.len().to_le_bytes());
            let mut file=fs::File::open(path)?;
            let mut buffer=[0u8;65536];
            loop{let count=io::Read::read(&mut file,&mut buffer)?;if count==0{break;}h.update(&buffer[..count]);}
        }else{return Err(err("Refusing non-regular cache input"));}
        Ok(())
    }
    let mut h=Sha256::new();h.update(seed);
    for path in paths{add(&mut h,&path)?;}
    Ok(format!("{:x}",h.finalize()))
}
fn package_input_hash(repo:&Path)->Result<String>{
    let compiler=Command::new("rustc").arg("-vV").output()?;
    if !compiler.status.success(){return Err(err("Rust compiler version discovery failed"));}
    let profile=wasm_profile()?;
    let mut seed=compiler.stdout;
    seed.extend_from_slice(format!("{profile:?}").as_bytes());
    let mut paths=vec![env::current_exe()?,repo.join("rust"),repo.join("Installers/native/src"),repo.join("Installers/native/Cargo.toml")];
    if repo.join("Installers/native/Cargo.lock").is_file(){paths.push(repo.join("Installers/native/Cargo.lock"));}
    paths.extend(FILES.iter().filter(|asset|!generated_asset(asset)).map(|asset|repo.join(asset)));
    if repo.join("icons").is_dir(){paths.push(repo.join("icons"));}
    cache_hash(paths,&seed)
}
fn package_outputs()->Vec<PathBuf>{
    let mut paths:Vec<PathBuf>=FILES.iter().filter(|asset|generated_asset(asset)).map(|asset|PathBuf::from(*asset)).collect();
    paths.extend(["chrome-src","firefox-src","chatgpt-queue-optimizer-chrome-store.zip","chatgpt-queue-optimizer-firefox-store.zip"].iter().map(|name|Path::new("build").join(name)));
    paths
}
fn package_output_hash(repo:&Path)->Result<String>{
    cache_hash(package_outputs().iter().map(|path|repo.join(path)),b"optimizer-package-v1")
}
fn copy_package_outputs(from:&Path,to:&Path)->Result<()>{
    for relative in package_outputs(){
        let src=from.join(&relative);let dest=to.join(&relative);
        let meta=fs::symlink_metadata(&src)?;
        fs::create_dir_all(dest.parent().ok_or_else(||err("Missing package output parent"))?)?;
        if meta.is_dir(){copy_tree(&src,&dest)?;}
        else if meta.is_file(){fs::copy(src,dest)?;}
        else{return Err(err("Refusing linked package output"));}
    }
    Ok(())
}
fn package_version(repo:&Path)->Result<String>{
    let manifest:Value=serde_json::from_slice(&fs::read(repo.join("manifest.json"))?)?;
    Ok(manifest["version"].as_str().ok_or_else(||err("Missing version"))?.to_owned())
}

const FIREFOX_SOURCE_RECEIPT:&str=".cpo-source.json";
const AMO_LATEST_XPI:&str="https://addons.mozilla.org/firefox/downloads/latest/chatgpt-queue-optimizer/latest.xpi";

/// Hash the packaged Firefox payload, ignoring only its release version and
/// this receipt. This lets the signed XPI identify the exact source tree that
/// produced it, even when AMO requires a patch-version bump.
fn firefox_source_hash(root:&Path)->Result<String>{
    use sha2::{Digest,Sha256};
    fn visit(root:&Path,path:&Path,hash:&mut Sha256)->Result<()>{
        let mut entries=fs::read_dir(path)?.collect::<std::result::Result<Vec<_>,_>>()?;
        entries.sort_by_key(|entry|entry.file_name());
        for entry in entries{
            let child=entry.path();
            if child.file_name().and_then(|name|name.to_str())==Some(FIREFOX_SOURCE_RECEIPT){continue;}
            let meta=fs::symlink_metadata(&child)?;
            if meta.is_dir(){visit(root,&child,hash)?;}
            else if meta.is_file(){
                let relative=child.strip_prefix(root)?.to_str().ok_or_else(||err("Non-UTF-8 Firefox source path"))?.replace('\\',"/");
                hash.update((relative.len() as u64).to_le_bytes());hash.update(relative.as_bytes());
                let bytes=if relative=="manifest.json"{
                    let mut manifest:Value=serde_json::from_slice(&fs::read(&child)?)?;
                    manifest["version"]=json!("0.0.0");
                    serde_json::to_vec(&manifest)?
                }else{fs::read(&child)?};
                hash.update((bytes.len() as u64).to_le_bytes());hash.update(bytes);
            }else{return Err(err("Refusing non-regular Firefox source asset"));}
        }
        Ok(())
    }
    let mut hash=Sha256::new();visit(root,root,&mut hash)?;
    Ok(format!("{:x}",hash.finalize()))
}
fn write_firefox_source_receipt(root:&Path)->Result<String>{
    let source_hash=firefox_source_hash(root)?;
    let value=json!({"schema":1,"source_hash":source_hash});
    fs::write(root.join(FIREFOX_SOURCE_RECEIPT),serde_json::to_vec_pretty(&value)?)?;
    Ok(source_hash)
}
fn latest_signed_firefox_info(repo:&Path)->Result<(String,Option<String>)>{
    let path=build_root(repo).join(format!("amo-latest-{}-{}.xpi",std::process::id(),stamp()));
    let output=Command::new("curl").args(["--fail","--location","--silent","--show-error","--max-time","90","--output"])
        .arg(&path).arg(AMO_LATEST_XPI).output()?;
    if !output.status.success(){
        let _=fs::remove_file(&path);
        return Err(err(format!("Could not retrieve the latest signed AMO XPI: {}",String::from_utf8_lossy(&output.stderr).trim())));
    }
    let result=(||->Result<(String,Option<String>)>{
        let mut archive=zip::ZipArchive::new(fs::File::open(&path)?)?;
        let mut manifest_raw=String::new();
        {let mut entry=archive.by_name("manifest.json")?;io::Read::read_to_string(&mut entry,&mut manifest_raw)?;}
        let manifest:Value=serde_json::from_str(&manifest_raw)?;
        let version=manifest["version"].as_str().ok_or_else(||err("Latest signed Firefox XPI has no version"))?.to_owned();
        let source_hash=if archive.file_names().any(|name|name==FIREFOX_SOURCE_RECEIPT){
            let mut raw=String::new();
            {let mut entry=archive.by_name(FIREFOX_SOURCE_RECEIPT)?;io::Read::read_to_string(&mut entry,&mut raw)?;}
            let receipt:Value=serde_json::from_str(&raw)?;
            receipt["source_hash"].as_str().map(str::to_owned)
        }else{None};
        Ok((version,source_hash))
    })();
    let _=fs::remove_file(&path);
    result
}
fn write_package_receipt(path:&Path,value:&Value)->Result<()>{
    let staged=path.with_extension(format!("stage-{}-{}",std::process::id(),stamp()));
    fs::write(&staged,serde_json::to_vec(value)?)?;
    if let Err(error)=publish_path(&staged,path){let _=fs::remove_file(&staged);return Err(error);}
    Ok(())
}
fn package(repo:&Path)->Result<String>{
    let build=build_root(repo);fs::create_dir_all(&build)?;
    let lock=build.join("optimizer-package.lock");
    fs::create_dir(&lock).map_err(|e|err(format!("Cannot acquire package lock (remove only if no optimizer build is running): {e}")))?;
    let _lock=Cleanup(lock);
    let receipt=build.join("optimizer-package-cache.json");
    let input=package_input_hash(repo)?;
    let profile=match wasm_profile()?.0{"opt-level=3"=>"build","opt-level=0"=>"dev",_=>"standard"};
    let profiles=build.join("optimizer-profile-cache");fs::create_dir_all(&profiles)?;
    let snapshot=profiles.join(profile);
    let snapshot_receipt=snapshot.join("receipt.json");
    let saved=fs::read(&snapshot_receipt).ok().and_then(|raw|serde_json::from_slice::<Value>(&raw).ok());
    let active=fs::read(&receipt).ok().and_then(|raw|serde_json::from_slice::<Value>(&raw).ok());
    if let Some(saved)=active.as_ref().filter(|saved|saved["input"].as_str()==Some(input.as_str())){
        if let Ok(output)=package_output_hash(&artifact_root(repo)){
            if saved["output"].as_str()==Some(output.as_str()){
                let version=package_version(repo)?;
                // A valid active cache from an older installer is still usable;
                // ensure it is also retained for later profile switches.
                if !snapshot_valid(&snapshot,&input){
                    save_package_snapshot(repo,&profiles,&snapshot,&input,&output)?;
                }
                println!("Package cache hit: v{version}; no WASM compilation or ZIP rebuild");
                return Ok(version);
            }
        }
    }
    if let Some(saved)=saved.filter(|saved|saved["input"].as_str()==Some(input.as_str())){
        if snapshot_valid(&snapshot,&input){
            let stage=build.join(format!("profile-restore-{}-{}",std::process::id(),stamp()));
            fs::create_dir(&stage)?;let _cleanup=Cleanup(stage.clone());
            copy_package_outputs(&snapshot,&stage)?;
            // Invalidate the active receipt before replacing any output.
            if receipt.exists(){fs::remove_file(&receipt)?;}
            for relative in package_outputs(){publish_path(&stage.join(&relative),&artifact_root(repo).join(&relative))?;}
            let output=package_output_hash(&artifact_root(repo))?;
            if saved["active_output"].as_str()!=Some(output.as_str())||package_input_hash(repo)?!=input{
                return Err(err("Restored package failed integrity or source validation; retry"));
            }
            write_package_receipt(&receipt,&json!({"input":input,"output":output}))?;
            let version=package_version(repo)?;
            println!("Restored cached {profile} package v{version}; no WASM compilation or ZIP rebuild");
            return Ok(version);
        }
    }
    let version=package_uncached(repo)?;
    if package_input_hash(repo)?!=input{return Err(err("Package sources changed during build; retry"));}
    let output=package_output_hash(&artifact_root(repo))?;
    save_package_snapshot(repo,&profiles,&snapshot,&input,&output)?;
    write_package_receipt(&receipt,&json!({"input":input,"output":output}))?;
    Ok(version)
}
fn snapshot_valid(snapshot:&Path,input:&str)->bool{
    let Ok(raw)=fs::read(snapshot.join("receipt.json"))else{return false};
    let Ok(saved)=serde_json::from_slice::<Value>(&raw)else{return false};
    saved["input"].as_str()==Some(input)&&package_output_hash(snapshot).ok().is_some_and(|hash|saved["snapshot_output"].as_str()==Some(hash.as_str()))
}
fn save_package_snapshot(repo:&Path,profiles:&Path,snapshot:&Path,input:&str,output:&str)->Result<()>{
    let stage=profiles.join(format!("stage-{}-{}",std::process::id(),stamp()));
    fs::create_dir(&stage)?;let _cleanup=Cleanup(stage.clone());
    copy_package_outputs(&artifact_root(repo),&stage)?;
    publish_path(&stage,snapshot)?;
    let hash=package_output_hash(snapshot)?;
    write_package_receipt(&snapshot.join("receipt.json"),&json!({"input":input,"active_output":output,"snapshot_output":hash}))?;
    Ok(())
}

fn package_uncached(repo:&Path)->Result<String>{
    let base:Value=serde_json::from_slice(&fs::read(repo.join("manifest.json"))?)?;
    let version=base["version"].as_str().filter(|s|!s.is_empty()).ok_or_else(||err("Missing version"))?.to_owned();
    let ff=firefox_manifest(&base)?;
    let build=build_root(repo);fs::create_dir_all(&build)?;
    let stage=build.join(format!("native-stage-{}-{}",std::process::id(),stamp()));
    fs::create_dir(&stage)?;let _cleanup=Cleanup(stage.clone());
    build_wasm(repo,&stage)?;
    for name in ["chrome-src","firefox-src"]{
        let dest=stage.join(name);fs::create_dir(&dest)?;
        for asset in FILES{
            let src=if asset.ends_with(".wasm")||*asset==wasm_bindings::OUTPUT||*asset==browser_api_bindings::OUTPUT||*asset==history_viewer_bindings::OUTPUT||*asset==history_store_bindings::OUTPUT||*asset==queue_bindings::OUTPUT||*asset==content_bindings::OUTPUT||*asset==lite_bindings::OUTPUT||*asset==popup_bindings::OUTPUT||*asset==browser_bridge_bindings::OUTPUT||*asset==background_bindings::OUTPUT{stage.join(asset)}else{repo.join(asset)};
            if !fs::symlink_metadata(&src)?.file_type().is_file(){return Err(err(format!("Not a regular file: {asset}")));}
            fs::copy(src,dest.join(asset))?;
        }
        if repo.join("icons").is_dir(){copy_tree(&repo.join("icons"),&dest.join("icons"))?;}
        if name=="firefox-src"{fs::write(dest.join("manifest.json"),serde_json::to_string_pretty(&ff)?+"\n")?;write_firefox_source_receipt(&dest)?;}
    }
    let chrome="chatgpt-queue-optimizer-chrome-store.zip";
    let firefox="chatgpt-queue-optimizer-firefox-store.zip";
    archive(&stage.join("chrome-src"),&stage.join(chrome))?;
    archive(&stage.join("firefox-src"),&stage.join(firefox))?;
    for &(name,_) in MODULES{let file=format!("{name}.wasm");publish_path(&stage.join(&file),&artifact_root(repo).join(&file))?;}
    publish_path(&stage.join(wasm_bindings::OUTPUT),&artifact_root(repo).join(wasm_bindings::OUTPUT))?;
    publish_path(&stage.join(browser_api_bindings::OUTPUT),&artifact_root(repo).join(browser_api_bindings::OUTPUT))?;
    publish_path(&stage.join(history_viewer_bindings::OUTPUT),&artifact_root(repo).join(history_viewer_bindings::OUTPUT))?;
    publish_path(&stage.join(history_store_bindings::OUTPUT),&artifact_root(repo).join(history_store_bindings::OUTPUT))?;
    publish_path(&stage.join(queue_bindings::OUTPUT),&artifact_root(repo).join(queue_bindings::OUTPUT))?;
    publish_path(&stage.join(content_bindings::OUTPUT),&artifact_root(repo).join(content_bindings::OUTPUT))?;
    publish_path(&stage.join(lite_bindings::OUTPUT),&artifact_root(repo).join(lite_bindings::OUTPUT))?;
    publish_path(&stage.join(popup_bindings::OUTPUT),&artifact_root(repo).join(popup_bindings::OUTPUT))?;
    publish_path(&stage.join(browser_bridge_bindings::OUTPUT),&artifact_root(repo).join(browser_bridge_bindings::OUTPUT))?;
    publish_path(&stage.join(background_bindings::OUTPUT),&artifact_root(repo).join(background_bindings::OUTPUT))?;
    for file in ["chrome-src","firefox-src",chrome,firefox]{publish_path(&stage.join(file),&build.join(file))?;}
    println!("Packaged v{version}: {}, {}",build.join(chrome).display(),build.join(firefox).display());
    Ok(version)
}
fn logged_child(command:&mut Command, log:&mut fs::File)->Result<i32>{
    // Merge output at the receiver to avoid deadlocking on a full stderr pipe.
    let mut child=command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (tx,rx)=std::sync::mpsc::channel::<String>();
    let mut threads=Vec::new();
    for (stream,prefix) in [(Box::new(child.stdout.take().unwrap()) as Box<dyn io::Read+Send>,""),(Box::new(child.stderr.take().unwrap()) as Box<dyn io::Read+Send>,"[stderr] ")]{
        let tx=tx.clone();threads.push(std::thread::spawn(move||{
            for line in BufReader::new(stream).split(b'\n'){match line{Ok(line)=>{if tx.send(format!("{prefix}{}",String::from_utf8_lossy(&line).trim_end_matches('\r'))).is_err(){break;}},Err(_)=>break}}
        }));
    }
    drop(tx);
    let mut log_error=None;
    for line in rx{println!("{line}");if let Err(e)=writeln!(log,"[{0}] {line}",stamp()){log_error=Some(e);}}
    for thread in threads{let _=thread.join();}
    let code=child.wait()?.code().unwrap_or(1);
    if let Some(e)=log_error{return Err(e.into());}Ok(code)
}
fn install(repo:&Path, browser:&str, paths:&[Option<String>;3])->Result<()>{
    if !cfg!(windows){return Err(err("Local UI installation is Windows-only"));}
    let browser=if browser.is_empty(){
        println!("1. Firefox\n2. Chromium");let mut line=String::new();io::stdin().read_line(&mut line)?;
        match line.trim(){"1"=>"Firefox","2"=>"Chromium",_=>return Err(err("Invalid browser selection"))}
    }else{browser};
    let targets=match browser{"All"=>vec!["Firefox","Chromium"],"Firefox"|"Chromium"|"Chrome"=>vec![browser],_=>return Err(err("Unknown browser"))};
    let logs=build_root(repo).join("logs");fs::create_dir_all(&logs)?;
    let log_path=logs.join(format!("install-local-{}-{}.log",stamp(),std::process::id()));
    let mut log=fs::File::create(&log_path)?;
    let result=(||->Result<()>{
        writeln!(log,"Selected browser: {browser}")?;
        // Run packaging in a child of this binary so every compiler diagnostic is retained.
        let mut build=Command::new(env::current_exe()?);
        build.arg("package").arg("--repo-dir").arg(repo);
        if logged_child(&mut build,&mut log)?!=0{return Err(err("Packaging failed; no browser modified"));}
        let mut installed=0;let mut failed=false;
        for target in targets{
            let mut cmd=Command::new(env::current_exe()?);
            cmd.arg("native-ui").arg("--repo-dir").arg(repo).args(["--browser",target]);
            let index=if target=="Firefox"{0}else if target=="Chromium"{1}else{2};
            if let Some(p)=&paths[index]{cmd.arg(["--firefox-path","--chromium-path","--chrome-path"][index]).arg(p);}
            let code=logged_child(&mut cmd,&mut log)?;writeln!(log,"{target} exit code: {code}")?;
            if code==0{installed+=1;}else if !(code==2&&browser=="All"){failed=true;}
        }
        if failed||installed==0{return Err(err("One or more browser installs failed or no browser was installed"));}
        Ok(())
    })();
    writeln!(log,"Result: {}",if result.is_ok(){"success"}else{"failed"})?;drop(log);
    println!("Full diagnostic log: {}\n================ BEGIN FULL INSTALLER LOG ================\n{}\n================ END FULL INSTALLER LOG =================",log_path.display(),fs::read_to_string(&log_path)?);
    result
}
fn npm()->Command{
    if cfg!(windows){Command::new("npm.cmd")}else{Command::new("npm")}
}

fn local_firefox_command(repo:&Path,source:&Path)->Command{
    let mut command=npm();
    command.current_dir(repo).args(["exec","--yes","--package=web-ext@10.7.0","--","web-ext","run","--source-dir"]).arg(source)
        .args(["--no-config-discovery","--start-url","https://chatgpt.com/"]).env_remove("WEB_EXT_API_KEY").env_remove("WEB_EXT_API_SECRET");
    command
}
fn amo_command(repo:&Path,source:&Path,artifacts:&Path,key:&str,secret:&str)->Command{
    let mut command=npm();
    command.current_dir(repo).args(["exec","--yes","--package=web-ext@10.7.0","--","web-ext","sign","--source-dir"]).arg(source)
        .arg("--artifacts-dir").arg(artifacts).args(["--channel","listed","--approval-timeout","0","--no-input","--no-config-discovery"])
        .env("WEB_EXT_API_KEY",key).env("WEB_EXT_API_SECRET",secret);
    command
}
fn redact_release_output(bytes:&[u8],key:&str,secret:&str)->String{
    let text=String::from_utf8_lossy(bytes);
    let mut values=[key,secret];values.sort_by_key(|v|std::cmp::Reverse(v.len()));
    let mut result=String::new();let mut offset=0;
    while offset<text.len(){
        let remaining=&text[offset..];
        if let Some(value)=values.iter().find(|v|!v.is_empty()&&remaining.starts_with(**v)){
            result.push_str("[redacted]");offset+=value.len();
        }else{let ch=remaining.chars().next().unwrap();result.push(ch);offset+=ch.len_utf8();}
    }
    result
}
fn read_credentials_with(mut key:String,mut secret:String,interactive:bool,mut prompt:impl FnMut(&str)->Result<String>)->Result<(String,String)>{
    if key.trim().is_empty()||secret.trim().is_empty(){
        if !interactive{return Err(err("AMO credentials must be configured in the environment for noninteractive publishing"));}
        if key.trim().is_empty(){key=prompt("AMO API key (hidden): ")?;}
        if secret.trim().is_empty(){secret=prompt("AMO API secret (hidden): ")?;}
    }
    if key.trim().is_empty()||secret.trim().is_empty(){return Err(err("Both AMO credentials are required"));}
    Ok((key.trim().to_owned(),secret.trim().to_owned()))
}
fn finish_upload(local_only:bool,managed:bool,local_failed:bool,credentials:impl FnOnce()->Result<(String,String)>,submit:impl FnOnce((String,String))->Result<()>)->Result<()>{
    if local_only{return if local_failed{Err(err("Temporary Firefox test failed"))}else{Ok(())};}
    let values=credentials()?;
    submit(values)?;
    if local_failed&&!managed{return Err(err("AMO submission accepted, but temporary Firefox test failed; inspect logs before retrying."));}
    Ok(())
}
fn publish(repo:&Path,local_only:bool,configured:Option<(String,String)>)->Result<()>{
    publish_verified(repo,local_only,configured,None)
}
fn publish_verified(repo:&Path,local_only:bool,configured:Option<(String,String)>,verified_hash:Option<&str>)->Result<()>{
    validate_artifact_root(repo)?;
    let version=package(repo)?;
    if let Some(expected)=verified_hash{
        if firefox_source_hash(&build_root(repo).join("firefox-src"))?!=expected{
            return Err(err("Packaged Firefox payload changed after release validation; submission blocked"));
        }
    }
    let source=build_root(repo).join("firefox-src");let artifacts=build_root(repo).join("amo-artifacts");
    fs::create_dir_all(&artifacts)?;
    let logs=build_root(repo).join("logs");fs::create_dir_all(&logs)?;
    let managed=configured.is_some();
    let skip_local_test=env::var("CPO_SKIP_FIREFOX_TEMPORARY_TEST").as_deref()==Ok("true");
    let local_failed=if skip_local_test{
        println!("Skipping publisher's duplicate temporary Firefox test; the installer will attempt the unsigned build separately.");
        false
    }else{
        let output=fs::File::create(logs.join("upload-firefox-test.log"))?;
        let mut command=local_firefox_command(repo,&source);
        command.stdin(Stdio::null()).stdout(Stdio::from(output.try_clone()?)).stderr(Stdio::from(output));
        #[cfg(windows)] {use std::os::windows::process::CommandExt;command.creation_flags(0x00000200);}
        let mut child=command.spawn()?;fs::write(logs.join("upload-firefox-test.pid"),format!("{}\n",child.id()))?;
        println!("Started isolated Firefox test for v{version}; see build/logs/upload-firefox-test.log.");
        if managed{false}else{
            let deadline=std::time::Instant::now()+std::time::Duration::from_secs(20);
            loop{
                let output=fs::read(logs.join("upload-firefox-test.log")).unwrap_or_default();
                let lower=String::from_utf8_lossy(&output).to_ascii_lowercase();
                if lower.contains("installed")&&lower.contains("temporary add-on"){break false;}
                if child.try_wait()?.is_some(){break true;}
                if std::time::Instant::now()>=deadline{break false;}
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        }
    };
    if local_failed{eprintln!("Temporary Firefox test failed; see build/logs/upload-firefox-test.log.");}
    finish_upload(local_only,managed,local_failed,||match configured{Some(values)=>Ok(values),None=>credentials()},|(key,secret)|{
    // Never expose signing secrets on a command line or in raw logs.
    if key.trim().is_empty()||secret.trim().is_empty(){return Err(err("Set WEB_EXT_API_KEY and WEB_EXT_API_SECRET before explicit publishing."));}
    let result=amo_command(repo,&source,&artifacts,&key,&secret).output()?;
    let redact=|bytes:&[u8]|redact_release_output(bytes,&key,&secret);
    let message=format!("{}\n{}",redact(&result.stdout),redact(&result.stderr));
    fs::write(logs.join("upload.log"),&message)?;println!("{message}");
    if !result.status.success(){return Err(err("AMO submission failed; see redacted upload.log"));}
    println!("AMO accepted the submission request; approval may remain pending.");
    Ok(())
    })
}
fn git_output(repo:&Path,args:&[&str])->Result<String>{
    let result=Command::new("git").current_dir(repo).args(args).output()?;
    if !result.status.success(){return Err(err(format!("Git {} failed",args.first().unwrap_or(&"command"))));}
    Ok(String::from_utf8(result.stdout)?.trim_end().to_owned())
}
fn credentials()->Result<(String,String)>{
    use std::io::IsTerminal;
    let key=env::var("WEB_EXT_API_KEY").unwrap_or_default();
    let secret=env::var("WEB_EXT_API_SECRET").unwrap_or_default();
    if key.trim().is_empty()||secret.trim().is_empty(){
        println!("Create AMO credentials at https://addons.mozilla.org/developers/addon/api/key/");
    }
    read_credentials_with(key,secret,io::stdin().is_terminal(),|prompt|Ok(rpassword::prompt_password(prompt)?))
}
pub(crate) fn auto_publish_if_different(repo:&Path)->Result<String>{
    let profile=env::var("CPO_WASM_PROFILE").unwrap_or_else(|_|"standard".into());
    if profile!="standard"{
        return Ok(format!("AMO auto-publish skipped for the {profile} build profile; only canonical standard artifacts are submitted. The unsigned Firefox installation will still be attempted."));
    }
    let key=env::var("WEB_EXT_API_KEY").unwrap_or_default();
    let secret=env::var("WEB_EXT_API_SECRET").unwrap_or_default();
    if key.trim().is_empty()||secret.trim().is_empty(){
        return Ok("AMO auto-publish skipped: configure WEB_EXT_API_KEY and WEB_EXT_API_SECRET; unsigned Firefox installation will still be attempted.".into());
    }
    package(repo)?;
    let source=build_root(repo).join("firefox-src");
    let local_hash=firefox_source_hash(&source)?;
    let force=env::var("CPO_AMO_FORCE_PUBLISH").as_deref()==Ok("true");
    let receipt_path=repo.join(".amo-release.json");
    if !force{
        let receipt=fs::read(&receipt_path).ok().and_then(|bytes|serde_json::from_slice::<Value>(&bytes).ok());
        if let Some(receipt)=receipt{
            if receipt["source_hash"].as_str()==Some(local_hash.as_str()){
                return Ok(format!("Firefox source {} already submitted to AMO as v{}; awaiting or retaining Mozilla approval.",&local_hash[..12],receipt["version"].as_str().unwrap_or("unknown")));
            }
        }
    }
    let (signed_version,signed_hash)=latest_signed_firefox_info(repo)?;
    if !force&&signed_hash.as_deref()==Some(local_hash.as_str()){
        return Ok(format!("Firefox source {} already matches the latest signed AMO version v{signed_version}; no submission needed.",&local_hash[..12]));
    }
    println!("Firefox source differs from signed AMO v{signed_version}; submitting an updated listed version.");
    let previous=env::var_os("CPO_SKIP_FIREFOX_TEMPORARY_TEST");
    env::set_var("CPO_SKIP_FIREFOX_TEMPORARY_TEST","true");
    let result=managed_publish_versioned(repo,Some(&signed_version));
    if let Some(value)=previous{env::set_var("CPO_SKIP_FIREFOX_TEMPORARY_TEST",value);}else{env::remove_var("CPO_SKIP_FIREFOX_TEMPORARY_TEST");}
    result?;
    Ok(format!("Firefox source {} submitted to AMO; Mozilla approval may remain pending. The installer will still attempt the unsigned temporary build.",&local_hash[..12]))
}
fn managed_publish(repo:&Path)->Result<()>{
    managed_publish_versioned(repo,None)
}
// Stage only tracked source into a private external scratch tree. Relative
// imports, WASM fixtures, lint and typecheck continue to see the normal
// project layout without copying ignored local files or credentials.
fn copy_release_sources(repo:&Path,dest:&Path)->Result<()>{
    let output=Command::new("git").current_dir(repo).args(["ls-files","--stage","-z"]).output()?;
    if !output.status.success(){return Err(err("Cannot enumerate release sources"));}
    let mut count=0usize;
    for record in output.stdout.split(|b|*b==0).filter(|r|!r.is_empty()){
        let record=std::str::from_utf8(record)?;
        let (meta,name)=record.split_once('\t').ok_or_else(||err("Invalid Git index record"))?;
        let mut fields=meta.split_whitespace();
        let mode=fields.next().unwrap_or("");
        let _oid=fields.next();
        if !matches!(mode,"100644"|"100755")||fields.next()!=Some("0")||fields.next().is_some(){
            return Err(err("Release staging requires regular, conflict-free tracked files"));
        }
        let relative=Path::new(name);
        if !relative.components().all(|p|matches!(p,std::path::Component::Normal(_)))||
            relative.components().any(|p|p.as_os_str()==".git"){
            return Err(err("Invalid tracked release path"));
        }
        let source=repo.join(relative);
        if source.canonicalize()?!=source||!fs::symlink_metadata(&source)?.is_file(){
            return Err(err("Refusing redirected tracked release source"));
        }
        let target=dest.join(relative);
        fs::create_dir_all(target.parent().ok_or_else(||err("Missing release source parent"))?)?;
        fs::copy(source,target)?;
        count+=1;
    }
    if count==0||!dest.join("package-lock.json").is_file()||!dest.join("manifest.json").is_file(){
        return Err(err("Incomplete tracked release source snapshot"));
    }
    Ok(())
}
fn release_validation_commands(repo:&Path,scratch:Option<&Path>)->Result<()>{
    let configure=|command:&mut Command|{
        command.current_dir(repo).env_remove("WEB_EXT_API_KEY").env_remove("WEB_EXT_API_SECRET");
        if let Some(scratch)=scratch{
            command.env_remove("CPO_ARTIFACT_ROOT")
                .env("CARGO_TARGET_DIR",scratch.join("cargo-target"))
                .env("CARGO_BUILD_BUILD_DIR",scratch.join("cargo-target"))
                .env("TMPDIR",scratch.join("tmp")).env("TMP",scratch.join("tmp")).env("TEMP",scratch.join("tmp"))
                .env("NPM_CONFIG_CACHE",scratch.join("npm-cache"));
            // Do not let inherited repository selectors redirect the temporary
            // Git index used by the existing tracked-file secret scanner.
            for key in ["GIT_DIR","GIT_WORK_TREE","GIT_INDEX_FILE","GIT_COMMON_DIR","GIT_OBJECT_DIRECTORY","GIT_ALTERNATE_OBJECT_DIRECTORIES"]{command.env_remove(key);}
        }
    };
    let mut install=npm();configure(&mut install);
    checked(install.args(["ci","--ignore-scripts","--no-audit","--no-fund"]))?;
    let mut check=npm();configure(&mut check);
    checked(check.args(["run","check"]))?;
    let mut cargo=Command::new("cargo");configure(&mut cargo);
    checked(cargo.args(["test","--manifest-path","Installers/native/Cargo.toml"]))?;
    for (_,source) in MODULES{
        let output=match scratch{Some(dir)=>dir.join("native-tests"),None=>build_root(repo)};
        fs::create_dir_all(&output)?;
        let executable=output.join(format!("release-test-{}{}",source.trim_end_matches(".rs"),env::consts::EXE_SUFFIX));
        let mut compiler=Command::new("rustc");configure(&mut compiler);
        checked(compiler.args(["--edition=2021","--test"]).arg(repo.join("rust").join(source)).arg("-o").arg(&executable))?;
        let mut test=Command::new(&executable);configure(&mut test);checked(&mut test)?;
    }
    Ok(())
}
fn validate_external_release(repo:&Path)->Result<()>{
    validate_artifact_root(repo)?;
    let artifacts=artifact_root(repo);
    // Separate scratch from the persistent artifact tree: npm creates links
    // inside node_modules and those are not valid persistent cache entries.
    let base=artifacts.parent().ok_or_else(||err("External cache parent missing"))?;
    let scratch=base.join(format!(".queue-optimizer-release-validation-{}-{}",std::process::id(),stamp()));
    let mut builder=fs::DirBuilder::new();
    #[cfg(unix)]{use std::os::unix::fs::DirBuilderExt;builder.mode(0o700);}
    builder.create(&scratch)?;
    let _cleanup=Cleanup(scratch.clone());
    let stage=scratch.join("source");fs::create_dir(&stage)?;
    fs::create_dir(scratch.join("tmp"))?;
    let head=git_output(repo,&["rev-parse","HEAD"])?;
    let input=package_input_hash(repo)?;
    let output=package_output_hash(&artifacts)?;
    copy_release_sources(repo,&stage)?;
    // Provide a private index for the unchanged npm check:secrets script and
    // Rust secret-scanner tests. No original Git metadata, remote or history
    // is copied. Only tracked source is staged, before generated files exist.
    let git=|args:&[&str]|->Result<()>{
        let mut cmd=Command::new("git");
        cmd.current_dir(&stage).args(args).env_remove("WEB_EXT_API_KEY").env_remove("WEB_EXT_API_SECRET");
        for key in ["GIT_DIR","GIT_WORK_TREE","GIT_INDEX_FILE","GIT_COMMON_DIR","GIT_OBJECT_DIRECTORY","GIT_ALTERNATE_OBJECT_DIRECTORIES"]{cmd.env_remove(key);}
        checked(&mut cmd)
    };
    git(&["init","--quiet","--template="])?;
    git(&["add","--force","--","."])?;
    // Reuse the actual resolved native lockfile if present, without making
    // the original ignored lockfile a tracked release source.
    let lock=repo.join("Installers/native/Cargo.lock");
    if lock.exists(){
        if lock.canonicalize()?!=lock||!fs::symlink_metadata(&lock)?.is_file(){return Err(err("Unsafe native release lockfile"));}
        fs::copy(lock,stage.join("Installers/native/Cargo.lock"))?;
    }
    copy_package_outputs(&artifacts,&stage)?;
    let staged_output=package_output_hash(&stage)?;
    println!("Running complete release validation in external scratch: {}",scratch.display());
    release_validation_commands(&stage,Some(&scratch))?;
    if package_output_hash(&stage)?!=staged_output||package_output_hash(&artifacts)?!=output||
        package_input_hash(repo)?!=input||git_output(repo,&["rev-parse","HEAD"])?!=head||
        !git_output(repo,&["status","--porcelain","--untracked-files=normal"])?.is_empty(){
        return Err(err("Release source or generated artifacts changed during validation; retry"));
    }
    println!("External release validation passed; source checkout left unchanged.");
    Ok(())
}
fn managed_publish_versioned(repo:&Path,minimum_version:Option<&str>)->Result<()>{
    let verified=std::cell::RefCell::new(None::<String>);
    managed_publish_with(repo,minimum_version,||{
        secrets::require_clean(repo)?;
        package(repo)?;
        if env::var_os("CPO_ARTIFACT_ROOT").is_some(){
            validate_external_release(repo)?;
        }else{
            release_validation_commands(repo,None)?;
        }
        *verified.borrow_mut()=Some(firefox_source_hash(&build_root(repo).join("firefox-src"))?);
        Ok(())
    },credentials,|values|{
        let hash=verified.borrow();
        publish_verified(repo,false,Some(values),hash.as_deref())
    })
}
fn managed_publish_with(repo:&Path,minimum_version:Option<&str>,preflight:impl FnOnce()->Result<()>,get_credentials:impl FnOnce()->Result<(String,String)>,submit:impl FnOnce((String,String))->Result<()>)->Result<()>{
    let top=PathBuf::from(git_output(repo,&["rev-parse","--show-toplevel"])?).canonicalize()?;
    if top!=repo||git_output(repo,&["branch","--show-current"])?!="main"{
        return Err(err("Publishing requires the intended checkout root and main branch"));
    }
    let clean=||git_output(repo,&["status","--porcelain","--untracked-files=normal"]);
    if !clean()?.is_empty(){return Err(err("Working tree must be clean before publishing"));}
    git_output(repo,&["remote","get-url","origin"])?;
    checked(Command::new("git").current_dir(repo).args(["pull","--ff-only","origin","main"]))?;
    if !clean()?.is_empty(){return Err(err("Working tree changed while pulling main"));}
    preflight()?;
    if !clean()?.is_empty(){return Err(err("Preflight produced unexpected tracked changes"));}
    let credentials=get_credentials()?;
    let path=repo.join("manifest.json");
    let original=fs::read_to_string(&path)?;
    let mut base:Value=serde_json::from_str(&original)?;
    let version=base["version"].as_str().ok_or_else(||err("Missing version"))?;
    let mut next=next_patch_version(version)?;
    if let Some(minimum)=minimum_version{
        let candidate=next_patch_version(minimum)?;
        let candidate_parts=version_parts(&candidate)?;
        let next_parts=version_parts(&next)?;
        if candidate_parts>next_parts{next=candidate;}
    }
    base["version"]=json!(next);
    fs::write(&path,serde_json::to_string_pretty(&base)?+"\n")?;
    let submission=submit(credentials);
    if let Err(e)=submission{
        eprintln!("Keeping the bumped manifest because submission may already have started. Inspect AMO and git status before retrying.");
        return Err(e);
    }
    let receipt_path=repo.join(".amo-release.json");
    let receipt_written=if build_root(repo).join("firefox-src").is_dir(){
        let source_hash=firefox_source_hash(&build_root(repo).join("firefox-src"))?;
        fs::write(&receipt_path,serde_json::to_vec_pretty(&json!({
            "schema":1,"source_hash":source_hash,"version":next,"channel":"listed","status":"submitted"
        }))?)?;
        true
    }else{false};
    let changed=clean()?;
    let lines=changed.lines().collect::<Vec<_>>();
    let valid_manifest=lines.iter().any(|line|*line==" M manifest.json");
    let valid_receipt=!receipt_written||lines.iter().any(|line|*line=="?? .amo-release.json"||*line==" M .amo-release.json");
    if !valid_manifest||!valid_receipt||lines.len()!=(if receipt_written{2}else{1}){
        return Err(err("Unexpected changes after submission; refusing automatic commit"));
    }
    if receipt_written{
        checked(Command::new("git").current_dir(repo).args(["add","--","manifest.json",".amo-release.json"]))?;
    }else{
        checked(Command::new("git").current_dir(repo).args(["add","--","manifest.json"]))?;
    }
    checked(Command::new("git").current_dir(repo).args(["commit","-m",&format!("chore(release): Firefox extension v{next}")]))?;
    checked(Command::new("git").current_dir(repo).args(["push","origin","main"]))?;
    println!("Release {next} submitted and version committed/pushed; Mozilla approval may remain pending.");
    Ok(())
}
fn build_only(repo:&Path)->Result<()>{
    let dir=build_root(repo);fs::create_dir_all(&dir)?;
    let stage=dir.join(format!("wasm-stage-{}-{}",std::process::id(),stamp()));
    fs::create_dir(&stage)?;let _cleanup=Cleanup(stage.clone());
    build_wasm(repo,&stage)?;
    for &(name,_) in MODULES{let file=format!("{name}.wasm");publish_path(&stage.join(&file),&artifact_root(repo).join(&file))?;}
    publish_path(&stage.join(wasm_bindings::OUTPUT),&artifact_root(repo).join(wasm_bindings::OUTPUT))?;
    publish_path(&stage.join(browser_api_bindings::OUTPUT),&artifact_root(repo).join(browser_api_bindings::OUTPUT))?;
    publish_path(&stage.join(history_viewer_bindings::OUTPUT),&artifact_root(repo).join(history_viewer_bindings::OUTPUT))?;
    publish_path(&stage.join(history_store_bindings::OUTPUT),&artifact_root(repo).join(history_store_bindings::OUTPUT))?;
    publish_path(&stage.join(queue_bindings::OUTPUT),&artifact_root(repo).join(queue_bindings::OUTPUT))?;
    publish_path(&stage.join(content_bindings::OUTPUT),&artifact_root(repo).join(content_bindings::OUTPUT))?;
    publish_path(&stage.join(lite_bindings::OUTPUT),&artifact_root(repo).join(lite_bindings::OUTPUT))?;
    publish_path(&stage.join(popup_bindings::OUTPUT),&artifact_root(repo).join(popup_bindings::OUTPUT))?;
    publish_path(&stage.join(browser_bridge_bindings::OUTPUT),&artifact_root(repo).join(browser_bridge_bindings::OUTPUT))?;
    publish_path(&stage.join(background_bindings::OUTPUT),&artifact_root(repo).join(background_bindings::OUTPUT))?;
    Ok(())
}

fn version_parts(version:&str)->Result<[u32;3]>{
    let parts=version.split('.').map(str::parse::<u32>).collect::<std::result::Result<Vec<_>,_>>()?;
    parts.try_into().map_err(|_|err("Expected three-part version"))
}
fn next_patch_version(version:&str)->Result<String>{
    let [major,minor,patch]=version_parts(version)?;
    Ok(format!("{major}.{minor}.{}",patch.checked_add(1).ok_or_else(||err("Version overflow"))?))
}

#[cfg(target_os="macos")]
fn install_upload_launcher(repo:&Path)->Result<()>{
    use std::os::unix::fs::PermissionsExt;
    let dir=repo.join("upload.app/Contents/MacOS");
    fs::create_dir_all(&dir)?;
    let target=dir.join("upload");
    let temp=dir.join(format!(".upload-{}-{}",std::process::id(),stamp()));
    fs::copy(env::current_exe()?,&temp)?;
    fs::set_permissions(&temp,fs::Permissions::from_mode(0o755))?;
    if let Err(error)=publish_path(&temp,&target){let _=fs::remove_file(&temp);return Err(error);}
    println!("Native macOS publisher ready: {}",repo.join("upload.app").display());
    Ok(())
}
#[cfg(not(target_os="macos"))]
fn install_upload_launcher(_repo:&Path)->Result<()>{
    Err(err("Build the macOS publisher on macOS"))
}

#[cfg(target_os="macos")]
fn macos_upload_launcher(executable:&Path)->Result<()>{
    let repo=executable.ancestors().nth(4).ok_or_else(||err("Invalid upload.app path"))?.canonicalize()?;
    if !repo.join("manifest.json").is_file(){return Err(err("Keep upload.app in the extension checkout"));}
    // Finder launches without a TTY and often without the user's PATH.
    // Terminal provides interactive hidden credential prompts. Pass paths
    // as osascript arguments and quote them inside AppleScript.
    let script=r#"on run argv
set executablePath to item 1 of argv
set repoPath to item 2 of argv
tell application "Terminal"
activate
do script "cd " & quoted form of repoPath & " && " & quoted form of executablePath & " publish --repo-dir " & quoted form of repoPath
end tell
end run"#;
    checked(Command::new("/usr/bin/osascript").arg("-e").arg(script).arg(executable).arg(repo))
}

fn run()->Result<()>{
    let mut args=env::args().skip(1);
    #[cfg(target_os="macos")]
    {
        let executable=env::current_exe()?;
        if executable.file_name().and_then(|v|v.to_str())==Some("upload")&&env::args().skip(1).all(|v|v.starts_with("-psn_")){
            return macos_upload_launcher(&executable);
        }
    }
    let action=args.next().unwrap_or_else(||"package".into());
    let mut repo=None;let mut browser=String::new();let mut paths=[None,None,None];let mut local_only=false;let mut installer_options=installer::Options::default();
    while let Some(arg)=args.next(){match arg.as_str(){
        "--repo-dir"|"--repo-root"=>repo=Some(PathBuf::from(args.next().ok_or_else(||err("Missing repository path"))?)),
        "--browser"|"-Browser"=>browser=args.next().ok_or_else(||err("Missing browser"))?,
        "--firefox-path"|"-FirefoxPath"=>paths[0]=Some(args.next().ok_or_else(||err("Missing Firefox path"))?),
        "--chromium-path"|"-ChromiumPath"=>paths[1]=Some(args.next().ok_or_else(||err("Missing Chromium path"))?),
        "--chrome-path"|"-ChromePath"=>paths[2]=Some(args.next().ok_or_else(||err("Missing Chrome path"))?),
        "--local-only"=>local_only=true,"--update-repo"=>installer_options.update_repo=true,
        "--skip-chrome"=>installer_options.skip_chrome=true,"--skip-firefox"=>installer_options.skip_firefox=true,
        "--no-restart"=>installer_options.no_restart=true,"--no-temporary-loader"=>installer_options.no_temporary_loader=true,
        "--no-dependencies"=>installer_options.no_dependencies=true,_=>return Err(err(format!("Unknown argument: {arg}")))
    }}
    let repo=repo.unwrap_or_else(||PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).canonicalize()?;
    if action=="check-secrets"{
        let status=secrets::run(&repo);
        if status!=0{std::process::exit(status);}
        return Ok(());
    }
    if !repo.join("manifest.json").is_file(){return Err(err("Missing extension manifest"));}
    validate_artifact_root(&repo)?;
    match action.as_str(){"package"=>{package(&repo)?;},"build"=>build_only(&repo)?,"install"=>install(&repo,&browser,&paths)?,
        "install-auto"=>installer::run(&repo,&browser,&paths,&installer_options)?,
        "native-ui"=>{
            #[cfg(windows)]{
                let index=match browser.as_str(){"Firefox"=>0,"Chromium"=>1,"Chrome"=>2,_=>return Err(err("Select one browser for native UI"))};
                let code=windows_ui::install(&repo,&browser,paths[index].as_deref())?;
                if code!=0{std::process::exit(code);}
            }
            #[cfg(not(windows))]{return Err(err("Native Windows UI Automation requires Windows"));}
        },
        "publish"=>publish(&repo,local_only,None)?, "managed-publish"=>managed_publish(&repo)?, "auto-publish"=>println!("{}",auto_publish_if_different(&repo)?), "install-upload-launcher"=>install_upload_launcher(&repo)?,_=>return Err(err("Expected build, package, install, install-auto, native-ui, publish, managed-publish, auto-publish, install-upload-launcher or check-secrets"))}
    Ok(())
}
fn main(){if let Err(error)=run(){eprintln!("[ERROR] {error}");std::process::exit(1);}}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn patch_version_validation(){
        assert_eq!(next_patch_version("1.0.7").unwrap(),"1.0.8");
        assert_eq!(next_patch_version("0.9.99").unwrap(),"0.9.100");
        for invalid in ["1.0","1.0.0.1","1.0.beta","1.0.4294967295",""]{assert!(next_patch_version(invalid).is_err());}
        let mut manifest=json!({"name":"Demo","version":"1.0.7","other":true});
        manifest["version"]=json!(next_patch_version(manifest["version"].as_str().unwrap()).unwrap());
        assert_eq!(manifest,json!({"name":"Demo","version":"1.0.8","other":true}));
    }
    #[test]fn managed_publish_refuses_invalid_checkout_before_any_external_effect(){
        let root=env::temp_dir().join(format!("cpo-release-guard-{}-{}",std::process::id(),fixture_stamp()));
        fs::create_dir_all(&root).unwrap();
        let _cleanup=Cleanup(root.clone());
        let root=root.canonicalize().unwrap();
        checked(Command::new("git").current_dir(&root).args(["init","-b","main"])).unwrap();
        fs::write(root.join("manifest.json"),r#"{"version":"1.0.7"}"#).unwrap();
        checked(Command::new("git").current_dir(&root).args(["add","manifest.json"])).unwrap();
        checked(Command::new("git").current_dir(&root).args(["-c","user.name=CPO Test","-c","user.email=test@example.invalid","commit","-m","fixture"])).unwrap();
        fs::write(root.join("dirty.txt"),"untracked").unwrap();
        assert!(managed_publish(&root).unwrap_err().to_string().contains("clean"));
        assert_eq!(fs::read_to_string(root.join("manifest.json")).unwrap(),r#"{"version":"1.0.7"}"#);
        fs::remove_file(root.join("dirty.txt")).unwrap();
        checked(Command::new("git").current_dir(&root).args(["switch","-c","feature"])).unwrap();
        assert!(managed_publish(&root).unwrap_err().to_string().contains("main branch"));
        assert_eq!(fs::read_to_string(root.join("manifest.json")).unwrap(),r#"{"version":"1.0.7"}"#);
    }
    #[test]fn manifest_conversion(){
        let base=json!({"manifest_version":3,"name":"test","description":"test","version":"1.0","action":{},
            "permissions":["storage","alarms"],"host_permissions":["storage"],"commands":{},"content_scripts":[],"icons":{}});
        let result=firefox_manifest(&base).unwrap();assert_eq!(result["manifest_version"],2);
        assert_eq!(result["browser_specific_settings"]["gecko"]["id"],ID);
        assert_eq!(result["permissions"],json!(["alarms","contextualIdentities","cookies","storage"]));
    }
}
