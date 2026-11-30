// Pure interpretation of browser observations. The host supplies DOM-derived
// facts and text; Rust owns normalization, response binding and wait semantics.
use super::*;
fn flag(value:&[u16])->bool{eq(value,"1")}
fn generation(f:&[&[u16]])->Option<Vec<Vec<u16>>>{
    if f.len()!=4{return None;}
    let provider=number(f[0]) as u32;
    let dom=number(f[3]) as u32;
    let assistant=ascii(if dom&8!=0{"1"}else{"0"});
    let mut result=provider_generation_text(&[f[0],f[1],f[2],&assistant])?;
    let tool=!result[1].is_empty()||(provider==1&&dom&4!=0);
    let capacity=eq(&result[6],"1");
    let error=!result[2].is_empty();
    let retry=dom&16!=0&&!capacity;
    let flags=(dom&3)|(u32::from(tool)<<2)|(u32::from(error)<<3)|
        (u32::from(retry)<<4)|(u32::from(eq(&result[4],"1"))<<5)|(u32::from(capacity)<<6);
    let state=super::super::cpo_generation_state(flags);
    let facts=u32::from(tool)|(u32::from(error)<<1)|(u32::from(retry)<<2);
    result.push(ascii(&state.to_string()));
    result.push(ascii(&facts.to_string()));
    Some(result)
}
fn command_response(f:&[&[u16]])->Option<Vec<Vec<u16>>>{
    let (flags,observed,user,assistant,conversation)=if f.len()==5{
        (number(f[0]) as u32,flag(f[1]),f[2],f[3],f[4])
    }else if f.len()==11{
        let flags=u32::from(flag(f[0]))|(u32::from(flag(f[1]))<<2)|
            (u32::from(flag(f[2]))<<3)|(u32::from(flag(f[3]))<<4)|
            (u32::from(flag(f[5]))<<8)|(u32::from(flag(f[6]))<<9)|
            (u32::from(flag(f[7]))<<10);
        (flags,flag(f[4]),f[8],f[9],f[10])
    }else{return None;};
    let code=super::super::cpo_response_class(flags);
    let (phase,source,bits)=match code{
        1..=6=>("error",if flags&8!=0{"delivery-timeout"}else if flags&16!=0{"retry-visible"}else{"generation-error"},u32::from(flags&1024!=0)<<1),
        10|12=>("active",if flags&1024!=0{"deep-research"}else{"generating"},u32::from(flags&512!=0)|(u32::from(flags&1024!=0)<<1)),
        13=>("terminal","assistant-turn-completed",4),
        _ if !observed=>("transient-idle","unknown-idle",8),
        _=>("transient-idle","unknown-idle",0)
    };
    Some(vec![ascii(phase),ascii(source),ascii(&bits.to_string()),user.to_vec(),
        if bits&4!=0{assistant.to_vec()}else{Vec::new()},conversation.to_vec()])
}
fn delivery_timeout(text:&[u16])->bool{
    let text=lower_ascii(text);let prefix=ascii("delivery time");let suffix=ascii("out");
    for (index,value) in text.windows(prefix.len()).enumerate(){
        if value!=prefix.as_slice(){continue;}
        let mut rest=&text[index+prefix.len()..];
        if rest.first()==Some(&100){
            rest=&rest[1..];
            while rest.first().is_some_and(|value|super::super::whitespace(*value)){rest=&rest[1..];}
        }
        if rest.starts_with(&suffix){return true;}
    }
    false
}
fn wait(f:&[&[u16]])->Option<Vec<Vec<u16>>>{
    let (timeout,capacity,error,aware,deep_active,incomplete,generating,phase,source,matched,snippet)=if f.len()==5{
        let flags=number(f[0]) as u32;
        (flags&1!=0,flags&2!=0,flags&4!=0,flags&8!=0,flags&16!=0,
            flags&32!=0,flags&64!=0,f[1],f[2],f[3],f[4])
    }else if f.len()==11{
        (flag(f[0]),flag(f[1]),flag(f[2]),flag(f[3]),flag(f[4]),flag(f[5]),
            flag(f[6]),f[7],f[8],f[9],f[10])
    }else{return None;};
    let timeout=timeout||delivery_timeout(matched)||delivery_timeout(snippet);
    let capacity=capacity||eq(source,"conversation-max-length");
    let error=error||eq(phase,"error");
    let failure=super::super::cpo_wait_failure((timeout as u32)|((capacity as u32)<<1)|
        ((error as u32)<<2)|((eq(phase,"waiting-for-user") as u32)<<3)|
        ((eq(phase,"interrupted") as u32)<<4));
    let deep=aware&&deep_active;
    let incomplete=incomplete||eq(source,"incomplete-tool-turn");
    let generating=generating||eq(phase,"active")||incomplete;
    let result=(deep as u32)|((incomplete as u32)<<1)|((generating as u32)<<2)|
        (((generating||deep) as u32)<<3);
    Some(vec![ascii(&failure.to_string()),ascii(&result.to_string())])
}
pub(super) fn execute(mode:u32,fields:&[&[u16]])->Option<Vec<Vec<u16>>>{
    match mode{0=>generation(fields),1=>command_response(fields),2=>wait(fields),_=>None}
}
#[cfg(test)]
mod tests{
    use super::*;
    fn run(mode:u32,args:&[&str])->Vec<String>{
        let mut values=vec![ascii(&mode.to_string())];
        values.extend(args.iter().map(|value|ascii(value)));
        let refs=values.iter().map(Vec::as_slice).collect::<Vec<_>>();
        super::super::execute(42,&refs).unwrap().iter().map(|value|String::from_utf16_lossy(value)).collect()
    }
    #[test]fn unified_interface_normalizes_generation_and_wait_facts(){
        let generation=run(0,&["1"," Deep research  ","","1"]);
        assert_eq!(generation[0],"Deep research");assert_eq!(generation[4],"1");
        let timeout=run(2,&["1","0","0","1","0","0","0","","","Delivery timed out",""]);
        assert_eq!(timeout[0],"1");
        let incomplete=run(2,&["0","0","0","1","0","1","0","","incomplete-tool-turn","",""]);
        assert_eq!(incomplete[1],"14");
    }
    #[test]fn unified_interface_keeps_lazy_assistant_observation_native(){
        let initial=run(1,&["0","0","0","0","0","0","0","0","u","a","c"]);
        assert_eq!(initial[0],"transient-idle");assert_eq!(initial[2],"8");
        let terminal=run(1,&["0","0","0","0","1","1","0","0","u","a","c"]);
        assert_eq!(terminal[0],"terminal");assert_eq!(terminal[1],"assistant-turn-completed");assert_eq!(terminal[4],"a");
    }
    #[test]fn unified_interface_rejects_invalid_modes_and_frames(){
        let values=[ascii("9"),ascii("x")];let refs=values.iter().map(Vec::as_slice).collect::<Vec<_>>();
        assert!(super::super::execute(42,&refs).is_none());assert!(execute(1,&[]).is_none());
    }
}
