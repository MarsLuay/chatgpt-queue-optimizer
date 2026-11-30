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
fn snapshot(f:&[&[u16]])->Option<Vec<Vec<u16>>>{
    const HEADER:usize=19;
    if f.len()<HEADER||!eq(f[0],"1"){return None;}
    let provider_number=number(f[1]);
    let dom_number=number(f[2]);
    let row_number=number(f[18]);
    if !provider_number.is_finite()||provider_number.fract()!=0.0||!(1.0..=3.0).contains(&provider_number)||
        !dom_number.is_finite()||dom_number.fract()!=0.0||!(0.0..=31.0).contains(&dom_number)||
        !row_number.is_finite()||row_number.fract()!=0.0||!(0.0..=4096.0).contains(&row_number)||
        !(eq(f[11],"0")||eq(f[11],"1"))||!(eq(f[17],"0")||eq(f[17],"1")){return None;}
    let provider=provider_number as u32;
    let dom=dom_number as u32;
    let row_count=row_number as usize;
    if f.len()!=HEADER.checked_add(row_count.checked_mul(6)?)?{return None;}

    // Normalize generation facts, compatibility and failure signal precedence
    // in the same native pass that binds the current assistant response.
    let mut generation=super::provider_generation_text(&[f[1],f[3],f[4],f[11]])?;
    if generation.len()!=7{return None;}
    let tool=!generation[1].is_empty()||(provider==1&&dom&4!=0);
    let capacity=eq(&generation[6],"1");
    let error=!generation[2].is_empty();
    let retry=dom&16!=0&&!capacity;
    let generation_flags=(dom&3)|(u32::from(tool)<<2)|(u32::from(error)<<3)|
        (u32::from(retry)<<4)|(u32::from(eq(&generation[4],"1"))<<5)|(u32::from(capacity)<<6);
    let state=super::super::cpo_generation_state(generation_flags);
    let facts=u32::from(tool)|(u32::from(error)<<1)|(u32::from(retry)<<2);
    let error_choice=if capacity{
        if !f[9].is_empty(){1}else if !f[7].is_empty(){2}else{3}
    }else if eq(f[11],"1"){4}
    else if error&&!f[9].is_empty(){1}
    else if error&&!f[7].is_empty(){2}
    else if retry&&!f[10].is_empty(){5}
    else{0};

    // Reuse the native turn snapshot and response binder directly. Only turn
    // IDs, fingerprints and compact state flags cross this boundary.
    let mut turn_fields=Vec::with_capacity(2+row_count*6);
    turn_fields.push(f[16]);
    turn_fields.push(f[17]);
    turn_fields.extend_from_slice(&f[HEADER..]);
    let turns=super::turn_snapshot(&turn_fields)?;
    if turns.len()<3||(turns.len()-3)%7!=0{return None;}
    let turn_rows=&turns[3..];
    let user_count=turn_rows.chunks_exact(7).filter(|row|eq(&row[0],"1")).count();
    let bound_generation=u32::from(capacity)|(u32::from(error)<<2)|(u32::from(eq(&generation[5],"1"))<<3)|
        (u32::from(retry)<<4)|(u32::from(state&1!=0)<<9)|(u32::from(state&2!=0)<<10);
    let mut bound_fields=vec![
        f[12].to_vec(),turns[2].clone(),turns[0].clone(),f[14].to_vec(),f[15].to_vec(),
        ascii(&bound_generation.to_string()),generation[0].clone(),ascii(&user_count.to_string())
    ];
    for row in turn_rows.chunks_exact(7){
        if eq(&row[0],"1"){bound_fields.push(row[2].clone());bound_fields.push(row[1].clone());}
    }
    for row in turn_rows.chunks_exact(7){
        if eq(&row[0],"2"){
            bound_fields.push(row[2].clone());bound_fields.push(row[3].clone());
            bound_fields.push(row[1].clone());bound_fields.push(row[5].clone());bound_fields.push(row[6].clone());
        }
    }
    let bound_refs=bound_fields.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let response=super::bound_response(&bound_refs)?;
    if response.len()!=7{return None;}

    generation.push(ascii(&state.to_string()));
    generation.push(ascii(&facts.to_string()));
    let out=vec![
        ascii("1"),ascii(&provider.to_string()),ascii(&dom.to_string()),
        generation[0].clone(),generation[1].clone(),generation[2].clone(),generation[3].clone(),
        generation[4].clone(),generation[5].clone(),generation[6].clone(),
        generation[7].clone(),generation[8].clone(),ascii(&error_choice.to_string()),
        f[5].to_vec(),f[6].to_vec(),f[7].to_vec(),f[8].to_vec(),f[9].to_vec(),f[10].to_vec(),
        response[0].clone(),response[1].clone(),response[2].clone(),response[3].clone(),
        response[4].clone(),response[5].clone(),response[6].clone(),
        turns[0].clone(),turns[1].clone(),turns[2].clone()
    ];
    if out.len()!=29{return None;}
    Some(out)
}

pub(super) fn execute(mode:u32,fields:&[&[u16]])->Option<Vec<Vec<u16>>>{
    match mode{0=>generation(fields),1=>command_response(fields),2=>wait(fields),3=>snapshot(fields),_=>None}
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
    #[test]fn browser_snapshot_is_versioned_bounded_and_binds_turns(){
        let snapshot=run(3,&[
            "1","1","1","Deep research is searching the web","","stop-selector","stream-selector",
            "status-selector","spinner-selector","alert-selector","retry-selector","0",
            "u","","conv","conv","fp","0","2",
            "1","u","","fp","0","","2","a","","assistant-fp","16",""
        ]);
        assert_eq!(snapshot.len(),29);
        assert_eq!(snapshot[0],"1");
        assert_eq!(snapshot[1],"1");
        assert_eq!(snapshot[3],"Deep research is searching the web");
        assert_eq!(snapshot[4],"deep research");
        assert_eq!(snapshot[10],"35");
        assert_eq!(snapshot[11],"1");
        assert_eq!(snapshot[13],"stop-selector");
        assert_eq!(snapshot[18],"retry-selector");
        assert_eq!(snapshot[19],"active");
        assert_eq!(snapshot[20],"deep-research");
        assert_eq!(snapshot[21],"u");
        assert_eq!(snapshot[22],"a");
        assert_eq!(snapshot[23],"conv");
        assert_eq!(snapshot[26],"u");
        assert_eq!(snapshot[27],"a");
        assert_eq!(snapshot[28],"u");
    }
    #[test]fn browser_snapshot_rejects_unknown_versions_and_malformed_rows(){
        let values=["2","1","0","","","","","","","","","0","","","","","","0","0"]
            .iter().map(|value|ascii(value)).collect::<Vec<_>>();
        let refs=values.iter().map(Vec::as_slice).collect::<Vec<_>>();
        assert!(execute(3,&refs).is_none());
        let malformed=["1","1","0","","","","","","","","","0","","","","","","0","1"]
            .iter().map(|value|ascii(value)).collect::<Vec<_>>();
        let refs=malformed.iter().map(Vec::as_slice).collect::<Vec<_>>();
        assert!(execute(3,&refs).is_none());
    }
    #[test]fn unified_interface_rejects_invalid_modes_and_frames(){
        let values=[ascii("9"),ascii("x")];let refs=values.iter().map(Vec::as_slice).collect::<Vec<_>>();
        assert!(super::super::execute(42,&refs).is_none());assert!(execute(1,&[]).is_none());
    }
}
