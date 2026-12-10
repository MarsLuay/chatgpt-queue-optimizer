//! Install only the locally validated XPI through an explicitly selected,
//! already-running Firefox RDP Unix socket. Never start a debugger, change
//! preferences, use TCP, open DevTools, or create a browsing profile.
use super::{err,Result};
use serde_json::{json,Value};
use std::{fs,io::{BufRead,BufReader,Read,Write},os::unix::{fs::{FileTypeExt,MetadataExt},net::UnixStream},path::Path,time::Duration};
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
    let mut stream=UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(Duration::from_secs(4)))?;stream.set_write_timeout(Some(Duration::from_secs(4)))?;
    let mut reader=BufReader::new(stream.try_clone()?);
    let greeting=receive(&mut reader)?;
    if greeting["from"]!="root"{return Err(err("Not a Firefox RDP root greeting"));}
    let root=request(&mut stream,&mut reader,json!({"to":"root","type":"getRoot"}),"root")?;
    let actor=root["addonsActor"].as_str().filter(|s|!s.is_empty()).ok_or_else(||err("Firefox debugger has no add-ons actor"))?;
    let path=xpi.to_str().ok_or_else(||err("Firefox XPI path is not UTF-8"))?;
    let reply=request(&mut stream,&mut reader,json!({"to":actor,"type":"installTemporaryAddon","addonPath":path,"openDevTools":false}),actor)?;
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
