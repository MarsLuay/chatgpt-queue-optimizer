//! Queue execution decisions and streaming legacy-compatible UTF-16 fingerprints.

mod browser_api;
mod lite_workspace;
pub use lite_workspace::{cpo_lite_limit,cpo_lite_redirect,cpo_lite_target};

// A missing or malformed preference uses the enabled-by-default policy.
// While disabled, allow status and cancellation but reject new work.
#[no_mangle]
pub extern "C" fn cpo_extension_allowed(explicitly_disabled: u32, surface: u32, event: u32) -> u32 {
    if explicitly_disabled == 0 {
        return 1;
    }
    u32::from(match surface {
        1 => matches!(event, 1 | 6..=10 | 13..=15),
        2 => matches!(event, 1 | 2 | 8..=12 | 15),
        _ => false,
    })
}

mod queue_schema;
mod background_controller;
pub use background_controller::*;
mod background_runtime;
mod command_identity;
mod recovery_effects;
pub use recovery_effects::cpo_worker_outcome;
mod background_schedule;
mod worker_collections;
mod diagnostic_records;
mod scheduled_transaction;
mod durable_projection;
#[no_mangle]
pub extern "C" fn cpo_completed_run_count(count:f64)->f64{
    if !count.is_finite()||count<0.0||count.fract()!=0.0{1.0}else{(count+1.0).min(9007199254740991.0)}
}
pub use worker_collections::{cpo_worker_input,cpo_worker_dispatch,cpo_worker_output,cpo_worker_wipe};
pub use background_schedule::cpo_background_schedule_guard;
pub use background_runtime::{cpo_background_grant,cpo_background_restore,cpo_background_poll_gate};
use queue_schema::DURABLE_FIELDS;
use browser_api::API_EVENTS;
pub use browser_api::{cpo_api_mode,cpo_api_path,cpo_injection_route,cpo_async_transition};

#[no_mangle]
pub extern "C" fn cpo_queue_abi() -> u32 { queue_schema::ABI }

const OFFSET: u32 = 2166136261;
const PRIME: u32 = 16777619;
const CHUNK: usize = 1024;

// ECMAScript WhiteSpace and LineTerminator code units (not Rust's Unicode
// whitespace definition). Keep persisted FNV fingerprints bit-for-bit stable.
fn whitespace(c: u16) -> bool {
    matches!(c, 0x0009..=0x000d | 0x0020 | 0x00a0 | 0x1680 |
        0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff)
}
struct Fingerprint { hash: u32, len: u32, pending: bool }
impl Fingerprint {
    const fn new() -> Self { Self { hash: OFFSET, len: 0, pending: false } }
    fn push(&mut self, unit: u16) {
        self.hash = (self.hash ^ u32::from(unit)).wrapping_mul(PRIME);
        self.len = self.len.saturating_add(1);
    }
    fn update(&mut self, units: &[u16]) {
        for &unit in units {
            if whitespace(unit) {
                if self.len != 0 { self.pending = true; }
            } else {
                if self.pending { self.push(32); self.pending = false; }
                self.push(unit);
            }
        }
    }
}
#[cfg(target_arch = "wasm32")]
static mut INPUT: [u16; CHUNK] = [0; CHUNK];
#[cfg(target_arch = "wasm32")]
static mut STATE: Fingerprint = Fingerprint::new();

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn cpo_fingerprint_buffer() -> usize { core::ptr::addr_of_mut!(INPUT) as *mut u16 as usize }
#[no_mangle]
pub extern "C" fn cpo_fingerprint_capacity() -> u32 { CHUNK as u32 }
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn cpo_fingerprint_reset() {
    unsafe { core::ptr::write(core::ptr::addr_of_mut!(STATE), Fingerprint::new()); }
}
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn cpo_fingerprint_update(len: u32) -> u32 {
    if len as usize > CHUNK { return 0; }
    unsafe {
        let ptr = cpo_fingerprint_buffer() as *mut u16;
        let input = core::slice::from_raw_parts(ptr, len as usize);
        (*core::ptr::addr_of_mut!(STATE)).update(input);
        for i in 0..len as usize { core::ptr::write_volatile(ptr.add(i), 0); }
    }
    1
}
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn cpo_fingerprint_hash() -> u32 { unsafe { (*core::ptr::addr_of!(STATE)).hash } }
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn cpo_fingerprint_len() -> u32 { unsafe { (*core::ptr::addr_of!(STATE)).len } }

// Flags: running=1 paused=2 stopped=4 current=8 confirmed=16 rollover=32
// idle-before-send=64. Phases: terminal=1 waiting=2 retry-wait=3 rollover=4.
// Actions: stop=0 rollover=1 settle=2 wait=3 retry-wait=4 resume-wait=5
// recover unconfirmed=6 exhausted=7 validate+idle=8 validate+send=9.
#[no_mangle]
pub extern "C" fn cpo_queue_next(flags: u32, phase: u32, queued: u32) -> u32 {
    if flags & 1 == 0 || flags & 6 != 0 { return 0; }
    if flags & 32 != 0 || phase == 4 { return 1; }
    if flags & 8 != 0 {
        return match phase { 1 => 2, 2 => 3, 3 => 4, _ if flags & 16 != 0 => 5, _ => 6 };
    }
    if queued == 0 { 7 } else if flags & 64 != 0 { 8 } else { 9 }
}

// Recovery must never resubmit a command whose user turn was acknowledged.
#[no_mangle]
pub extern "C" fn cpo_queue_retry_action(current: u32, confirmed: u32) -> u32 {
    if current == 0 { 0 } else if confirmed != 0 { 1 } else { 2 }
}
#[no_mangle]
pub extern "C" fn cpo_queue_confirmed(turn_id: u32, state: u32) -> u32 {
    (turn_id != 0 || (1..=3).contains(&state)) as u32
}
#[no_mangle]
pub extern "C" fn cpo_queue_remaining(queued: u32, current: u32) -> u32 { queued.saturating_add((current != 0) as u32) }
#[no_mangle]
pub extern "C" fn cpo_queue_total(declared: u32, completed: u32, remaining: u32) -> u32 {
    declared.max(completed.saturating_add(remaining))
}
#[no_mangle]
pub extern "C" fn cpo_queue_can_retry(attempts: u32, limit: u32, unlimited: u32) -> u32 {
    (unlimited != 0 || attempts < limit) as u32
}
// Use host-configured policy constants, not a second hard-coded policy.
#[no_mangle]
pub extern "C" fn cpo_queue_backoff(attempt: u32, base: u32, factor: u32, cap: u32) -> u32 {
    let mut value = base.min(cap);
    for _ in 0..attempt.min(32) {
        let next = value.saturating_mul(factor).min(cap);
        if next == value { break; }
        value = next;
    }
    value.max(1)
}

// Submission acknowledgement: 0 wait, 1 exact new turn, 2 generation
// fallback. A fingerprint alone is never a new-turn acknowledgement.
#[no_mangle]
pub extern "C" fn cpo_submission_ack(flags: u32) -> u32 {
    if flags & 1 != 0 {
        if flags & 2 != 0 && flags & 4 == 0 && flags & 8 != 0 { 1 } else { 0 }
    } else if flags & 16 != 0 { 2 } else { 0 }
}

// Polling, cancellation and effects are split so the browser never performs
// a native decision on stale asynchronous observations.
#[no_mangle]
pub extern "C" fn cpo_submission_poll(elapsed: f64, timeout: f64, cancelled: u32) -> u32 {
    if cancelled != 0 { 2 }
    else if !elapsed.is_finite() || !timeout.is_finite() || elapsed > timeout { 0 }
    else { 1 }
}

// Submit stage: 0 before click, 1 after click, 2 acknowledgement.
// Flags: owned/running=1, baseline valid=2, click succeeded=4, ack=8.
// Baseline is advisory for providers without native turn acknowledgements.
#[no_mangle]
pub extern "C" fn cpo_submission_stage(stage: u32, flags: u32) -> u32 {
    if flags & 1 == 0 { return 0; }
    match stage {
        0 => 1, // browser effect: attempt click
        1 if flags & 4 != 0 => 2, // wait for acknowledgement
        2 if flags & 8 != 0 => 3, // confirmed
        _ => 0,
    }
}

// Delivery timeout recovery stages: 0 initial, 1 after reload,
// 2 after optional generation wait, 3 final recovery.
// Flags: active=1, retry available=2, generating=4, completed text=8,
// confirmed submission=16, current message=32, unlimited=64.
// Results: stop=0, in-page retry=1, reload=2, await=3, complete=4,
// retry button=5, resume confirmed=6, requeue=7, fail=8.
#[no_mangle]
pub extern "C" fn cpo_delivery_recovery(stage: u32, flags: u32, attempt: u32, limit: u32) -> u32 {
    if flags & 1 == 0 { return 0; }
    match stage {
        0 if flags & 64 == 0 && attempt > limit => 8,
        0 if flags & 2 != 0 => 1,
        0 => 2,
        1 if flags & 4 != 0 => 3,
        1 | 2 if flags & 8 != 0 => 4,
        1 | 2 if flags & 2 != 0 => 5,
        1..=3 if flags & 16 != 0 => 6,
        1..=3 if flags & 32 != 0 => 7,
        _ => 8,
    }
}

// Durable job restore: 0 keep, 1 resume wait, 2 terminal bookkeeping,
// 3 requeue unconfirmed. Phases: waiting=1, sending/ack=2, terminal=3.
// Flags: confirmed=1, terminal delivery=2, pre-click/unknown=4,
// current message=8. Preserve legacy durable schema and phase semantics.
#[no_mangle]
pub extern "C" fn cpo_restore_action(phase: u32, flags: u32) -> u32 {
    if phase == 3 || flags & 2 != 0 { 2 }
    else if flags & 1 != 0 && (phase == 1 || phase == 2) { 1 }
    else if flags & 8 != 0 && (phase == 2 || flags & 4 != 0) { 3 }
    else { 0 }
}
#[no_mangle]
pub extern "C" fn cpo_restore_eligible(tab: f64, queued: u32, current: u32, stopped: u32) -> u32 {
    (tab.is_finite() && tab > 0.0 && tab <= 9007199254740991.0 &&
        (tab as u64) as f64 == tab && (queued > 0 || current != 0) && stopped == 0) as u32
}
#[no_mangle]
pub extern "C" fn cpo_restore_command_number(current: u32, number: u32, completed: u32) -> u32 {
    if current != 0 && number == 0 { completed.saturating_add(1) } else { number }
}

// Persistence decision: equal pending=1, equal in-flight=2, equal durable=4,
// no in-flight=8, force=16, timer active=32.
// 0 await existing, 1 cancel redundant pending, 2 queue flush, 3 queue timer,
// 4 replace pending (existing timer). Forced identical pending must flush.
#[no_mangle]
pub extern "C" fn cpo_persist_action(flags: u32) -> u32 {
    if flags & 1 != 0 { if flags & 16 != 0 { 2 } else { 0 } }
    else if flags & 2 != 0 || flags & 12 == 12 { 1 }
    else if flags & 16 != 0 { 2 }
    else if flags & 32 == 0 { 3 } else { 4 }
}

// Scheduled states: unknown=0 pending=1 firing=2 completed=3 failed=4
// cancelled=5. Actions: cancel=1 delete=2 retry=3 claim=4 recover=5.
// 0 deny/no-op; 1 allow; 2 completed; 3 firing; 4 re-arm; 5 mark failed.
#[no_mangle]
pub extern "C" fn cpo_schedule_action(action: u32, state: u32, due: f64, now: f64) -> u32 {
    match action {
        1 | 3 if state == 3 => 2,
        1..=3 if state == 2 => 3,
        1..=3 => 1,
        4 if state == 1 && due.is_finite() && due > 0.0 && now.is_finite() => {
            if due <= now { 1 } else { 4 }
        }
        5 if state == 2 => 5,
        5 if state == 1 => 4,
        _ => 0,
    }
}
#[no_mangle]
pub extern "C" fn cpo_schedule_compare(a_due: f64, b_due: f64, a_created: f64, b_created: f64) -> u32 {
    let a = if a_due.is_finite() { a_due } else { 0.0 };
    let b = if b_due.is_finite() { b_due } else { 0.0 };
    if a < b { 0 } else if a > b { 2 }
    else if a_created < b_created { 0 } else if a_created > b_created { 2 } else { 1 }
}
#[no_mangle]
pub extern "C" fn cpo_schedule_identity(stored: u32, current: u32, flags: u32) -> u32 {
    // types: unknown=0, existing=1, new=2, unsupported=3, other=4.
    // provider mismatch=1, stored ID present=2, ID equal=4, keys equal=8.
    if flags & 1 != 0 || stored == 3 || current == 3 { return 0; }
    if stored == 1 && flags & 2 != 0 { return (current == 1 && flags & 4 != 0) as u32; }
    if stored == 2 { return (current == 1 || current == 2) as u32; }
    if stored == 0 || current == 0 { return 0; }
    (flags & 8 != 0) as u32
}

// Provider routing and marker matching use the bounded UTF-16 input buffer.
// Browser URL parsing stays with the platform; Rust classifies parsed hosts
// and paths. Packed route: kind in low 2 bits, ID start in bits 2..12,
// ID length in bits 13..23. 0 unsupported, 1 new, 2 existing.
fn ascii_eq(s: &[u16], text: &[u8]) -> bool {
    s.len() == text.len() && s.iter().zip(text).all(|(&a,&b)| a == u16::from(b))
}
fn provider_host(s: &[u16]) -> u32 {
    if ascii_eq(s,b"chatgpt.com") || ascii_eq(s,b"chat.openai.com") { 1 }
    else if ascii_eq(s,b"gemini.google.com") { 2 }
    else if ascii_eq(s,b"claude.ai") { 3 }
    else { 0 }
}
fn id_char(c: u16) -> bool { matches!(c, 45 | 48..=57 | 65..=90 | 95 | 97..=122) }
fn id_end(s: &[u16], start: usize) -> usize {
    let mut end = start;
    while end < s.len() && id_char(s[end]) { end += 1; }
    end
}
fn route_id(start: usize, end: usize) -> u32 {
    if end <= start { 0 } else { 2 | ((start as u32)<<2) | (((end-start) as u32)<<13) }
}
fn route(provider: u32, s: &[u16]) -> u32 {
    let slash = 47;
    if provider == 1 {
        for i in 0..s.len().saturating_sub(1) {
            if (i == 0 || s[i-1] == slash) && s[i] == 99 && s[i+1] == slash {
                let start = i+2;
                let end = id_end(s,start);
                if end > start { return route_id(start,end); }
            }
        }
        if s.is_empty() || s == [slash] { return 1; }
        if s.starts_with(&[slash,103,slash]) {
            let end = id_end(s,3);
            if end > 3 && (end == s.len() || (end+1 == s.len() && s[end] == slash)) { return 1; }
        }
    } else if provider == 2 {
        if s.is_empty() || s == [slash] { return 1; }
        let mut start = 0;
        if s.starts_with(&[slash]) { start = 1; }
        // Preserve the old suffix match for app/ID and anchored new routes.
        for i in 0..s.len() {
            if (i == 0 || s[i-1] == slash) && s[i..].starts_with(&[97,112,112,slash]) {
                let begin = i+4;
                let end = id_end(s,begin);
                let is_app = end-begin == 3 && s[begin..end].iter().zip(b"app").all(|(&a,&b)| a == b as u16 || a == (b-32) as u16);
                if end > begin && !is_app && (end == s.len() || (end+1 == s.len() && s[end] == slash)) { return route_id(begin,end); }
            }
        }
        if s[start..].starts_with(&[117,slash]) {
            start += 2;
            let begin = start;
            while start < s.len() && matches!(s[start],48..=57) { start += 1; }
            if start == begin || s.get(start) != Some(&slash) { return 0; }
            start += 1;
        }
        if ascii_eq(&s[start..],b"app") || ascii_eq(&s[start..],b"app/") { return 1; }
    } else if provider == 3 {
        if s.is_empty() || ascii_eq(s,b"/") || ascii_eq(s,b"/new") || ascii_eq(s,b"/new/") ||
            ascii_eq(s,b"/chat") || ascii_eq(s,b"/chat/") { return 1; }
        if s.starts_with(&[slash,99,104,97,116,slash]) {
            let end = id_end(s,6);
            if end > 6 && (end == s.len() || (end+1 == s.len() && s[end] == slash)) { return route_id(6,end); }
        }
    }
    0
}
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn cpo_provider_host(len: u32) -> u32 {
    if len as usize > CHUNK { return 0; }
    provider_host(unsafe { core::slice::from_raw_parts(cpo_fingerprint_buffer() as *const u16,len as usize) })
}
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn cpo_provider_route(provider: u32, len: u32) -> u32 {
    if len as usize > CHUNK { return 0; }
    route(provider,unsafe { core::slice::from_raw_parts(cpo_fingerprint_buffer() as *const u16,len as usize) })
}
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn cpo_marker_contains(hay: u32, needle: u32) -> u32 {
    let h = hay as usize; let n = needle as usize;
    if h > CHUNK || n > CHUNK-h { return 0; }
    if n == 0 { return 1; }
    let data = unsafe { core::slice::from_raw_parts(cpo_fingerprint_buffer() as *const u16,h+n) };
    data[..h].windows(n).any(|part| part == &data[h..]) as u32
}

// Generation observations: stop=1 streaming=2 tool=4 error=8 retry=16
// deep marker=32 capacity=64. Output generating=1 deep=2 unknown=4
// error=8 retry=16 active compatibility=32.
#[no_mangle]
pub extern "C" fn cpo_generation_state(flags: u32) -> u32 {
    let working = flags & 7 != 0;
    let error = flags & (8|64) != 0;
    let retry = flags & 16 != 0 && flags & 64 == 0;
    let active = !error && working;
    (active as u32) | (((active && flags & 32 != 0) as u32)<<1) |
        (((!error && !retry && !working) as u32)<<2) |
        ((error as u32)<<3) | ((retry as u32)<<4) |
        (((working && !error && !retry) as u32)<<5)
}

// Response classification priority matches provider adapter branches.
// flags: capacity=1 error-stop=2 general error=4 timeout=8 retry=16
// assistant error marker=32 waiting user=64 interrupted=128 completed=256
// generating=512 deep=1024 streaming=2048 incomplete tool=4096.
#[no_mangle]
pub extern "C" fn cpo_response_class(flags: u32) -> u32 {
    if flags & 1 != 0 { 1 }
    else if flags & 2 != 0 { 2 }
    else if flags & 8 != 0 { 3 }
    else if flags & 16 != 0 { 4 }
    else if flags & 4 != 0 { 5 }
    else if flags & 32 != 0 { 6 }
    else if flags & 64 != 0 { 7 }
    else if flags & 128 != 0 && flags & 256 == 0 { 8 }
    else if flags & 4096 != 0 { 9 }
    else if flags & 1024 != 0 { 10 }
    else if flags & 2048 != 0 { 11 }
    else if flags & 512 != 0 { 12 }
    else if flags & 256 != 0 { 13 }
    else { 0 }
}

// Queue wait: failure precedence and terminal confirmation classification.
#[no_mangle]
pub extern "C" fn cpo_wait_failure(flags: u32) -> u32 {
    if flags & 1 != 0 { 1 } else if flags & 2 != 0 { 2 }
    else if flags & 4 != 0 { 3 } else if flags & 8 != 0 { 4 }
    else if flags & 16 != 0 { 5 } else { 0 }
}
// flags: waiting existing=1, active=2, transient idle=4, bound=8,
// phase terminal=16, bound IDs compatible=32, saw activity=64,
// phase absent=128, incomplete tool=256.
#[no_mangle]
pub extern "C" fn cpo_wait_settle(flags: u32) -> u32 {
    if flags & 1 != 0 { if flags & 2 != 0 { 1 } else { 2 } }
    else if flags & 256 == 0 && (flags & 4 != 0 ||
        (flags & (8|128) == (8|128) && flags & (2|64) == 0)) { 3 }
    else if flags & (8|16|32) == (8|16|32) && flags & (2|256) == 0 { 4 }
    else if flags & 8 == 0 && flags & 64 != 0 && flags & 2 == 0 { 5 }
    else { 0 }
}

// Native admission of rollover effects after asynchronous browser results.
#[no_mangle]
pub extern "C" fn cpo_rollover_effect(stage:u32,flags:u32)->u32{
    if flags&1==0{return 0;}
    match stage{
        0=>if flags&2!=0{1}else{2}, // identity resolved
        1=>if flags&2!=0&&flags&4!=0{1}else{2}, // validated handoff target
        2=>if flags&2!=0{1}else{2}, // handoff send
        3=>if flags&6!=0{1}else{2}, // wait complete or capacity signal
        _=>0
    }
}
// Rollover execution stages. flags: owned=1 supported=2 started=4
// identity checkpoint=8 rebound=16 fresh=32 navigation issued=64
// handoff submitted=128 established=256 handoff present=512.
// 0 stop, 1 unsupported, 2 initialize, 3 inspect identity, 4 navigate,
// 5 await identity, 6 rebind, 7 inspect handoff, 8 submit handoff,
// 9 checkpoint handoff, 10 wait handoff, 11 resume.
#[no_mangle]
pub extern "C" fn cpo_rollover_next(stage: u32, flags: u32) -> u32 {
    if flags & 1 == 0 { return 0; }
    if flags & 2 == 0 { return 1; }
    match stage {
        0 if flags & 4 == 0 => 2,
        0 | 1 if flags & (8|16) != (8|16) => 3,
        2 if flags & 32 == 0 && flags & 64 == 0 => 4,
        2 if flags & 32 == 0 => 5,
        2 if flags & 16 == 0 => 6,
        3 if flags & 256 != 0 => 11,
        3 if flags & 128 == 0 => 7,
        4 if flags & 512 == 0 => 8,
        4 => 9,
        0..=4 => 10,
        _ => 11,
    }
}
// existing=1, new=2, other=0; flags provider correct=1, new ID present=2,
// ID differs=4, old ID present=8, navigation started=16.
#[no_mangle]
pub extern "C" fn cpo_rollover_fresh(kind: u32, flags: u32) -> u32 {
    (flags & 1 != 0 && ((kind == 1 && flags & 6 == 6) ||
        (kind == 2 && flags & (8|16) != 0))) as u32
}
#[no_mangle]
pub extern "C" fn cpo_rollover_generation(generation: u32, rebound: u32) -> u32 {
    generation.saturating_add((rebound == 0) as u32)
}

// JSON string serialization uses UTF-16 to preserve JavaScript strings,
// including lone surrogates. The host supplies bounded chunks without
// splitting surrogate pairs. Output matches well-formed JSON.stringify.
#[cfg(target_arch = "wasm32")]
const JSON_OUTPUT_CAP: usize = CHUNK * 6;
fn escape_json(input: &[u16], output: &mut [u16]) -> usize {
    let mut i = 0;
    let mut n = 0;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    while i < input.len() {
        let unit = input[i];
        let short = match unit { 34 => 34, 92 => 92, 8 => 98, 9 => 116,
            10 => 110, 12 => 102, 13 => 114, _ => 0 };
        if short != 0 {
            output[n] = 92; output[n+1] = short; n += 2;
        } else if (0xd800..=0xdbff).contains(&unit) &&
            input.get(i+1).is_some_and(|v| (0xdc00..=0xdfff).contains(v)) {
            output[n] = unit; output[n+1] = input[i+1]; n += 2; i += 1;
        } else if unit < 32 || (0xd800..=0xdfff).contains(&unit) {
            output[n] = 92; output[n+1] = 117;
            for j in 0..4 { output[n+2+j] = HEX[((unit >> (12-j*4)) & 15) as usize] as u16; }
            n += 6;
        } else {
            output[n] = unit; n += 1;
        }
        i += 1;
    }
    n
}
#[cfg(target_arch = "wasm32")]
static mut JSON_OUTPUT: [u16; JSON_OUTPUT_CAP] = [0; JSON_OUTPUT_CAP];
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn cpo_json_output() -> usize { core::ptr::addr_of_mut!(JSON_OUTPUT) as *mut u16 as usize }
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn cpo_json_escape(len: u32) -> u32 {
    if len as usize > CHUNK { return 0; }
    let input = unsafe { core::slice::from_raw_parts(cpo_fingerprint_buffer() as *const u16,len as usize) };
    let out = unsafe { core::slice::from_raw_parts_mut(cpo_json_output() as *mut u16,JSON_OUTPUT_CAP) };
    escape_json(input,out) as u32
}
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn cpo_json_wipe(len: u32) {
    let p = cpo_json_output() as *mut u16;
    for i in 0..(len as usize).min(JSON_OUTPUT_CAP) { unsafe { core::ptr::write_volatile(p.add(i),0) }; }
}
// Syntax tokens: object/array begin/end, separator, colon, quote, null,
// true, false. Returning a packed ASCII token keeps the transport small.
#[no_mangle]
pub extern "C" fn cpo_json_token(kind: u32) -> u32 {
    match kind { 0=>123,1=>125,2=>91,3=>93,4=>44,5=>58,6=>34,
        7=>u32::from_le_bytes(*b"null"),8=>u32::from_le_bytes(*b"true"),_=>0 }
}

// Tabs: flags 1 valid id, 2 inactive, 4 complete, 8 ChatGPT,
// 16 protected (highlighted/pinned/audible/private/etc), 32 queue work,
// 64 unchanged identity/access, 128 content confirmed safe.
// Stage 0 candidate, stage 1 final authorization; mode 0 automatic,
// mode 1 explicitly requested. Never discard without the final safety checks.
#[no_mangle]
pub extern "C" fn cpo_tab_discard(stage: u32, mode: u32, flags: u32, minutes: u32, elapsed: f64) -> u32 {
    if flags & 15 != 15 || flags & 48 != 0 { return 0; }
    if mode == 0 && (!matches!(minutes,15|30|60) || !elapsed.is_finite() || elapsed < f64::from(minutes)*60000.0) { return 0; }
    if stage == 1 && flags & 192 != 192 { return 0; }
    (stage <= 1 && mode <= 1) as u32
}
#[no_mangle]
pub extern "C" fn cpo_tab_alarm(minutes: u32) -> u32 { matches!(minutes,15|30|60) as u32 }
// Reload effects: 1 content request, 2 tabs.reload, 3 script injection,
// 4 success, 0 unavailable. Each effect is attempted at most once.
#[no_mangle]
pub extern "C" fn cpo_tab_reload_next(stage: u32, flags: u32) -> u32 {
    if flags & 1 != 0 { return 4; }
    if stage == 0 { return 1; }
    if stage <= 1 && flags & 2 != 0 { return 2; }
    if stage <= 2 && flags & 4 != 0 { return 3; }
    0
}
#[no_mangle]
pub extern "C" fn cpo_tab_recover_poll(elapsed: f64, limit: f64, flags: u32) -> u32 {
    if flags & 2 != 0 { return 0; }
    if flags & 1 != 0 { return 2; }
    (elapsed.is_finite() && limit.is_finite() && elapsed < limit) as u32
}
#[no_mangle]
pub extern "C" fn cpo_tab_close_action(flags: u32) -> u32 {
    // A removed live job must be cancelled and checkpointed.
    (flags & 1 != 0) as u32
}

// The durable schema is native-owned. The browser receives only field names,
// conversion instructions and scalar results, never a retained copy of a job.
// Mode 0 projects a live job, mode 1 reconstructs a stored job.

#[no_mangle]
pub extern "C" fn cpo_durable_field_count() -> u32 { DURABLE_FIELDS.len() as u32 }
#[no_mangle]
pub extern "C" fn cpo_durable_field_rule(index: u32, mode: u32) -> u32 {
    DURABLE_FIELDS.get(index as usize).map_or(0, |field| if mode == 0 { field.project } else { field.restore })
}
#[no_mangle]
pub extern "C" fn cpo_durable_field_name(index: u32, offset: u32) -> u32 {
    let Some(field) = DURABLE_FIELDS.get(index as usize) else { return 0; };
    let bytes = field.name.as_bytes();
    let mut value = 0;
    for i in 0..4 { if let Some(&byte) = bytes.get(offset as usize + i) { value |= u32::from(byte) << (i*8); } }
    value
}

// Defaults for missing text fields. 1 empty, 2 null, 3 chatgpt,
// 4 existing, 5 new, 6 unknown, 7 synthesized target, 8 new run ID,
// 9 queued, 10 waiting-for-idle, 11 waiting.
// flags: conversation ID=1, legacy chatgpt:new=2, wait for idle=4,
// current message=8.
#[no_mangle]
pub extern "C" fn cpo_durable_default(rule: u32, mode: u32, flags: u32) -> u32 {
    match rule {
        1 | 15 => 1,
        2 => 2,
        7 => if mode == 0 { 1 } else { 2 },
        8 => 3,
        9 => if flags & 1 != 0 { 4 } else if mode == 1 && flags & 2 != 0 { 5 } else { 6 },
        10 => 7,
        11 => if mode == 0 { 1 } else { 8 },
        12 => if mode == 1 && flags & 4 != 0 { 10 }
              else if mode == 1 && flags & 8 != 0 { 11 } else { 9 },
        _ => 0,
    }
}
#[no_mangle]
pub extern "C" fn cpo_durable_number(rule: u32, mode: u32, value: f64, now: f64) -> f64 {
    let v = if rule == 16 && mode == 1 && value == 0.0 { now } else { value };
    if !v.is_finite() || v < 0.0 || v > 9007199254740991.0 ||
        (v as u64) as f64 != v || (rule == 18 && v == 0.0) { f64::NAN } else { v }
}
// flags: exact true=1, exact false=2, truthy=4, paused=true=8.
#[no_mangle]
pub extern "C" fn cpo_durable_boolean(rule: u32, mode: u32, flags: u32) -> u32 {
    match rule {
        3 => (flags & 1 != 0) as u32,
        4 => (flags & 4 != 0) as u32,
        13 if mode == 1 => (flags & 10 == 0) as u32,
        13 => (flags & 4 != 0) as u32,
        14 if mode == 1 => 0,
        14 => (flags & 4 != 0) as u32,
        _ => 0,
    }
}
#[no_mangle]
pub extern "C" fn cpo_durable_retry_mode(mode: u32, value: u32) -> u32 {
    if mode == 0 || value <= 2 { value } else { 0 }
}
// Preserve the legacy ECMAScript trim semantics without allocating a
// normalized copy of a potentially enormous queued prompt in WASM.
fn trim_edges(input: &[u16]) -> (usize, usize) {
    let start = input.iter().position(|&c| !whitespace(c)).unwrap_or(input.len());
    let end = input.iter().rposition(|&c| !whitespace(c)).map_or(start, |i| i+1);
    (start,end)
}
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn cpo_durable_trim(len: u32) -> u32 {
    if len as usize > CHUNK { return u32::MAX; }
    let input=unsafe { core::slice::from_raw_parts(cpo_fingerprint_buffer() as *const u16,len as usize) };
    let (start,end)=trim_edges(input);
    (start as u32) | ((end as u32)<<11)
}

// Application policy, shared across popup, content and background realms.
// Settings 0 window, 1 batch, 2 resource budget, 3 inactive minutes.
#[no_mangle]
pub extern "C" fn cpo_setting_number(kind: u32, value: f64) -> u32 {
    match kind {
        0 => if value.is_finite() && value > 0.0 { (value as u32).clamp(10,500) } else { 50 },
        1 => if value.is_finite() && value > 0.0 { (value as u32).clamp(5,100) } else { 25 },
        2 => if value.is_finite() && value > 0.0 { (value as u32).clamp(1000,1000000) } else { 8000 },
        3 => if value == 15.0 || value == 30.0 || value == 60.0 { value as u32 } else { 0 },
        _ => 0,
    }
}
// tri-state: missing/invalid=0, false=1, true=2.
#[no_mangle]
pub extern "C" fn cpo_setting_bool(default: u32, value: u32) -> u32 {
    match value { 1 => 0, 2 => 1, _ => (default != 0) as u32 }
}
// Scheduled popup controls: cancel=1, retry=2, delete=4. Status codes
// match the scheduler's pending/firing/completed/failed/cancelled mapping.
#[no_mangle]
pub extern "C" fn cpo_popup_schedule_actions(state:u32)->u32 {
    match state {1=>5,2=>0,4|5=>6,_=>4}
}
// Priority order of popup statuses, lower bit wins.
#[no_mangle]
pub extern "C" fn cpo_popup_status(flags: u32) -> u32 {
    if flags == 0 { 10 } else { flags.trailing_zeros().min(10) }
}
#[no_mangle]
pub extern "C" fn cpo_popup_remaining(sum: f64, value: f64) -> f64 {
    let valid = |n:f64| if n.is_finite() && n >= 0.0 && n <= 9007199254740991.0 { n } else { 0.0 };
    (valid(sum)+valid(value)).min(9007199254740991.0)
}
#[no_mangle]
pub extern "C" fn cpo_log_duplicate(same: u32, elapsed: f64, interval: f64) -> u32 {
    (same != 0 && elapsed.is_finite() && elapsed >= 0.0 && elapsed < interval) as u32
}
#[no_mangle]
pub extern "C" fn cpo_log_keep_start(old: u32, added: u32, limit: u32) -> u32 {
    old.saturating_add(added).saturating_sub(limit)
}
#[no_mangle]
pub extern "C" fn cpo_log_limit(kind: u32, depth: u32, length: u32) -> u32 {
    match kind { 0 => if length > 700 { 697 } else { length },
        1 => if depth >= 2 { 0 } else { length.min(12) },
        2 => if depth >= 3 { 0 } else { length.min(30) }, _ => 0 }
}
fn sensitive_key(s: &[u16]) -> bool {
    const EXACT: &[&[u8]] = &[b"currentmessage",b"text",b"prompt",b"composertext",b"lastqueuedtext",
        b"errorsnippet",b"researchstatuspreview",b"recoveredturnpreview",b"assistantpreview",b"handofftext",b"rollovercontext",
        b"handoff",b"title",b"url",b"href",b"location",b"conversationid",b"conversationkey",
        b"arguments",b"tool",b"tools",b"toolargs",b"token"];
    const PART: &[&[u8]] = &[b"preview",b"snippet",b"handofftext",b"path",b"filename",
        b"conversationcontent",b"conversationtext",b"transcript",b"assistanttext",b"usertext",
        b"toolargument",b"toolcall",b"toolinput",b"tooloutput",b"functionargument",b"secret",
        b"password",b"credential",b"authorization",b"cookie",b"apikey",b"privatekey"];
    EXACT.iter().any(|v| ascii_eq(s,v)) ||
        PART.iter().any(|v| s.windows(v.len()).any(|p| ascii_eq(p,v))) ||
        (s.len() >= 5 && ascii_eq(&s[s.len()-5..],b"token"))
}
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn cpo_log_sensitive(len:u32)->u32 {
    if len as usize > CHUNK { return 1; }
    sensitive_key(unsafe {core::slice::from_raw_parts(cpo_fingerprint_buffer() as *const u16,len as usize)}) as u32
}

// Browser message/API dispatch tables. Unknown names never authorize effects.
const CONTENT_EVENTS: &[&[u8]] = &[b"GET_NATIVE_SUBMISSION_CAPABILITY",b"NATIVE_SUBMIT_PROMPT",b"TOGGLE_OPTIMIZER",b"UPDATE_CONFIG",b"CPO_HISTORY_BATCH",b"CAN_DISCARD_INACTIVE_TAB",b"GET_STATUS",b"GET_CONVERSATION_IDENTITY",b"CHECK_GENERATION_STATE",b"GET_COMMAND_TURN_SNAPSHOT",b"GET_COMMAND_RESPONSE_STATE",b"INSPECT_GENERATION_STATE",b"CLICK_RETRY_BUTTON",b"RELOAD_PAGE",b"GET_ENTER_DIAGNOSTICS",b"DEBUG_MESSAGES"];
const BACKGROUND_EVENTS: &[&[u8]] = &[b"authorizeNativeQueueClick",b"discardHistorySource",b"startSequence",b"enqueueMessage",b"retryPausedJob",b"stopSequence",b"stopAllSequences",b"getRunningJobs",b"getQueueDebugLogs",b"clearQueueDebugLogs",b"logAutomationEvent",b"scheduleMessage",b"listScheduledMessages",b"cancelScheduledMessage",b"deleteScheduledMessage",b"retryScheduledMessage",b"openLiteForNavigation",b"browserObservationChanged"];

fn event_code(domain:u32, input:&[u16])->u32 {
    let table=match domain {0=>CONTENT_EVENTS,1=>BACKGROUND_EVENTS,2=>API_EVENTS,_=>return 0};
    table.iter().position(|name|ascii_eq(input,name)).map_or(0,|i|i as u32+1)
}
#[cfg(target_arch="wasm32")]
#[no_mangle]
pub extern "C" fn cpo_event_code(domain:u32,len:u32)->u32 {
    if len as usize>CHUNK{return 0;}
    event_code(domain,unsafe{core::slice::from_raw_parts(cpo_fingerprint_buffer() as *const u16,len as usize)})
}
// Content event capability: 0 bootstrap/read-only, 1 observation,
// 2 action, 3 snapshot, 4 safety.
#[no_mangle]
pub extern "C" fn cpo_content_event_kind(code:u32)->u32 {
    match code {2|13=>2,5=>3,6=>4,9..=12=>1,_=>0}
}
// Transport policy lives in browser_api.rs and is shared with the binding generator.

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_transport_contract() {
        assert_eq!(cpo_api_path(1,0),u32::from_le_bytes(*b"stor"));
        assert_eq!(cpo_api_path(16,0),u32::from_le_bytes(*b"tabs"));
        assert_eq!(cpo_api_path(0,0),0);
        assert_eq!(cpo_injection_route(0,1|2|4|16),13);
        assert_eq!(cpo_injection_route(1,2|4|16),16);
        assert_eq!(cpo_injection_route(1,2|8|16),0);
        assert_eq!(cpo_async_transition(0,1),1);
        assert_eq!(cpo_async_transition(0,2),2);
        assert_eq!(cpo_async_transition(1,2),0);
        assert_eq!(cpo_async_transition(2,1),0);
    }
    #[test]
    fn browser_event_dispatch() {
        assert_eq!(event_code(0,&"CPO_HISTORY_BATCH".encode_utf16().collect::<Vec<_>>()),5);
        assert_eq!(event_code(1,&"stopSequence".encode_utf16().collect::<Vec<_>>()),6);
        assert_eq!(event_code(1,&"browserObservationChanged".encode_utf16().collect::<Vec<_>>()),18);
        assert_eq!(event_code(2,&"tabSend".encode_utf16().collect::<Vec<_>>()),9);
        assert_eq!(event_code(2,&"constructor".encode_utf16().collect::<Vec<_>>()),0);
        assert_eq!(cpo_content_event_kind(5),3);
        assert_eq!(cpo_api_mode(9,2,3),1);
        assert_eq!(cpo_api_mode(9,2,2),2);
        assert_eq!(cpo_api_mode(9,1,3),0);
    }
    #[test]
    fn application_policies() {
        assert_eq!(cpo_setting_number(0,900.0),500);
        assert_eq!(cpo_setting_number(1,f64::NAN),25);
        assert_eq!(cpo_setting_number(3,16.0),0);
        assert_eq!(cpo_popup_status(1|4),0);
        assert_eq!(cpo_popup_status(0),10);
        assert_eq!(cpo_log_keep_start(299,10,300),9);
        assert_eq!(cpo_log_limit(0,0,701),697);
        assert!(sensitive_key(&"accesstoken".encode_utf16().collect::<Vec<_>>()));
        assert!(!sensitive_key(&"commandnumber".encode_utf16().collect::<Vec<_>>()));
    }
    #[test]
    fn durable_schema_and_defaults() {
        assert_eq!(cpo_durable_field_count(),52);
        assert_eq!(cpo_durable_field_name(0,0),u32::from_le_bytes(*b"tabI"));
        assert_eq!(cpo_durable_field_rule(8,0),4);
        assert_eq!(cpo_durable_field_rule(8,1),3);
        assert_eq!(cpo_durable_default(9,1,2),5);
        assert_eq!(cpo_durable_default(9,0,2),6);
        assert_eq!(cpo_durable_default(12,1,12),10);
        assert_eq!(cpo_durable_default(12,1,8),11);
        assert_eq!(cpo_durable_boolean(13,1,8),0);
        assert_eq!(cpo_durable_boolean(13,1,0),1);
        assert_eq!(cpo_durable_number(16,1,0.0,1800000000000.0),1800000000000.0);
        assert!(cpo_durable_number(5,1,-1.0,0.0).is_nan());
        assert!(cpo_durable_number(18,1,0.0,0.0).is_nan());
        assert_eq!(trim_edges(&[0xfeff,32,97,0xd800,32]),(2,4));
        assert_eq!(trim_edges(&[32,10]),(2,2));
    }
    #[test]
    fn json_escape_and_tab_lifecycle() {
        let input = [34,92,10,0,0xd800,0xd83d,0xde00,0xdc00];
        let mut out = [0;48];
        let n = escape_json(&input,&mut out);
        let expected = "\\\"\\\\\\n\\u0000\\ud800😀\\udc00".encode_utf16().collect::<Vec<_>>();
        assert_eq!(&out[..n],expected.as_slice());
        assert_eq!(cpo_tab_discard(0,0,15,15,900000.0),1);
        assert_eq!(cpo_tab_discard(0,0,15,15,899999.0),0);
        assert_eq!(cpo_tab_discard(1,1,15|192,0,0.0),1);
        assert_eq!(cpo_tab_discard(1,1,15|192|32,0,0.0),0);
        assert_eq!(cpo_tab_reload_next(1,6),2);
        assert_eq!(cpo_tab_reload_next(2,6),3);
        assert_eq!(cpo_tab_recover_poll(10.0,20.0,2),0);
    }
    #[test]
    fn provider_routes_and_response_priority() {
        let units = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        assert_eq!(provider_host(&units("chatgpt.com")),1);
        assert_eq!(route(1,&units("/g/tool/c/abc")),route_id(10,13));
        assert_eq!(route(2,&units("/u/2/app/abc")),route_id(9,12));
        assert_eq!(route(2,&units("/u/2/app/")),1);
        assert_eq!(route(3,&units("/chat/abc")),route_id(6,9));
        assert_eq!(route(3,&units("/chat/abc/extra")),0);
        assert_eq!(cpo_response_class(1|512|256),1);
        assert_eq!(cpo_response_class(4096|256),9);
        assert_eq!(cpo_response_class(256),13);
        assert_eq!(cpo_generation_state(1|32),35);
        assert_eq!(cpo_wait_settle(8|16|32|256),0);
        assert_eq!(cpo_rollover_next(2,1|2|4),4);
        assert_eq!(cpo_rollover_next(4,1|2|512),9);
        assert_eq!(cpo_rollover_fresh(1,1|2),0);
        assert_eq!(cpo_rollover_generation(4,1),4);
    }
    #[test]
    fn continuation_handoff_includes_prior_context_and_preserves_queue_progress() {
        let values = [
            "run-42", "2", "4", "5", "3", "12",
            "USER:\nKeep the original constraints.\n\nASSISTANT:\nThe implementation is ready for the next step."
        ];
        let encoded = values.iter().map(|value| value.encode_utf16().collect::<Vec<_>>()).collect::<Vec<_>>();
        let fields = encoded.iter().map(Vec::as_slice).collect::<Vec<_>>();
        let handoff = presentation_batch::handoff(&fields).unwrap();
        let text = String::from_utf16(&handoff).unwrap();
        assert!(text.contains("Relevant context excerpt from the previous conversation"));
        assert!(text.contains("Keep the original constraints."));
        assert!(text.contains("Completed original commands: 4"));
        assert!(text.contains("Remaining original commands after this one: 3"));
        assert!(text.contains("continue in FIFO order"));
        assert!(handoff.len() <= 8000);
    }
    #[test]
    fn fingerprint_chunks_and_ecmascript_whitespace() {
        let mut a = Fingerprint::new();
        a.update(&[0xfeff, 97, 0x2003]);
        a.update(&[0x000a, 98, 0x0020]);
        let mut b = Fingerprint::new();
        b.update(&[97,32,98]);
        assert_eq!((a.hash,a.len),(b.hash,3));
        assert!(!whitespace(0x0085));
        assert!(!whitespace(0x180e));
        assert!(!whitespace(0xd800));
    }
    #[test]
    fn submission_recovery_and_durable_policy() {
        assert_eq!(cpo_submission_ack(1|2|8),1);
        assert_eq!(cpo_submission_ack(1|2|4|8),0);
        assert_eq!(cpo_submission_ack(1|16),0);
        assert_eq!(cpo_submission_ack(16),2);
        assert_eq!(cpo_submission_poll(8000.0,8000.0,0),1);
        assert_eq!(cpo_submission_poll(8001.0,8000.0,0),0);
        assert_eq!(cpo_delivery_recovery(3,1|16|32,1,3),6);
        assert_eq!(cpo_delivery_recovery(3,1|32,1,3),7);
        assert_eq!(cpo_delivery_recovery(0,1|2,4,3),8);
        assert_eq!(cpo_restore_action(2,1|8),1);
        assert_eq!(cpo_restore_action(2,4|8),3);
        assert_eq!(cpo_restore_action(2,2|8),2);
        assert_eq!(cpo_restore_eligible(12.0,1,0,1),0);
        assert_eq!(cpo_persist_action(1|16),2);
        assert_eq!(cpo_persist_action(4|8),1);
    }
    #[test]
    fn scheduler_never_fires_early() {
        let now = 1_800_000_000_000.0;
        assert_eq!(cpo_schedule_action(4,1,now+1.0,now),4);
        assert_eq!(cpo_schedule_action(4,1,now,now),1);
        assert_eq!(cpo_schedule_action(4,2,now,now),0);
        assert_eq!(cpo_schedule_action(5,2,now,now),5);
        assert_eq!(cpo_schedule_action(1,3,now,now),2);
        assert_eq!(cpo_schedule_identity(1,1,2|4),1);
        assert_eq!(cpo_schedule_identity(1,1,2),0);
    }
    #[test]
    fn queue_priority_and_delivery_safety() {
        assert_eq!(cpo_queue_next(1|8|16, 3, 5),4);
        assert_eq!(cpo_queue_next(1|8|16, 0, 5),5);
        assert_eq!(cpo_queue_next(1|8, 0, 5),6);
        assert_eq!(cpo_queue_next(1|8|32, 1, 5),1);
        assert_eq!(cpo_queue_next(1|2|32, 1, 5),0);
        assert_eq!(cpo_queue_next(1|64, 0, 5),8);
        assert_eq!(cpo_queue_next(1, 0, 0),7);
        assert_eq!(cpo_queue_retry_action(1,1),1);
        assert_eq!(cpo_queue_retry_action(1,0),2);
        assert_eq!(cpo_queue_backoff(100,2000,2,30000),30000);
        assert_eq!(cpo_queue_can_retry(3,3,0),0);
    }
}


 // Live queue state is isolated to the background worker's WASM instance.
 // JSON scalar bytes preserve JS number/string semantics (including lone surrogates).
 // The pending prompts are a real deque; the host only holds opaque handles.
mod live_state {
    use std::{cell::RefCell, collections::{BTreeMap, VecDeque}};
    const QUEUE: usize = 5;
    const MAX_INPUT: usize = 64 * 1024 * 1024;
    const METADATA: u32 = u32::MAX;
    struct Job {
        fields: Vec<Option<Vec<u8>>>,
        queue: VecDeque<Vec<u8>>,
        revision: u64,
        metadata: Option<(u64, Vec<u8>)>,
        wait: Option<super::background_runtime::ResponseWait>,
        dispatch_stage: super::background_runtime::DispatchStage,
    }
    // Field indices are obtained from the canonical durable schema.
    fn field(name:&str)->usize{super::DURABLE_FIELDS.iter().position(|f|f.name==name).expect("known job field")}
    const EMPTY:&[u8]=b"\"\"";
    const NULL:&[u8]=b"null";
    const ZERO:&[u8]=b"0";
    const FALSE:&[u8]=b"false";
    const TRUE:&[u8]=b"true";
    fn json_len(bytes:&[u8])->usize{
        // JSON.stringify emits UTF-8 with escaped control/lone surrogate
        // units; count the original UTF-16 length without decoding a prompt.
        if bytes.first()!=Some(&b'"')||bytes.last()!=Some(&b'"'){return 0;}
        let mut i=1;let mut count=0;
        while i+1<bytes.len(){
            let c=bytes[i];count+=1;
            if c==b'\\'{i+=if bytes.get(i+1)==Some(&b'u'){6}else{2};}
            else if c<128{i+=1;}
            else if c<224{i+=2;}
            else if c<240{i+=3;}
            else{i+=4;count+=1;}
        }
        count
    }
    fn present(bytes:&[u8])->bool{!bytes.is_empty()&&bytes!=NULL&&bytes!=EMPTY&&bytes!=FALSE&&bytes!=ZERO}
    fn number(bytes:&[u8])->u32{std::str::from_utf8(bytes).ok().and_then(|v|v.parse::<u32>().ok()).unwrap_or(0)}
    fn quoted(text:&str)->Vec<u8>{let mut v=Vec::with_capacity(text.len()+2);v.push(b'"');v.extend_from_slice(text.as_bytes());v.push(b'"');v}
    // Patch wire: repeated field index, byte length, JSON scalar bytes.
    // Parse the entire frame before any state mutation.
    fn patch(input:&[u8])->Option<Vec<(usize,Option<&[u8]>)>>{
        let mut at=0;let mut out=Vec::new();
        while at<input.len(){
            let idx=u32::from_le_bytes(input.get(at..at+4)?.try_into().ok()?) as usize;
            let len=u32::from_le_bytes(input.get(at+4..at+8)?.try_into().ok()?) as usize;
            at+=8;let end=at.checked_add(len)?;
            if idx==QUEUE||idx>super::DURABLE_FIELDS.len(){return None;}
            let value=input.get(at..end)?;
            out.push((idx,if len==0{None}else{Some(value)}));at=end;
        }
        Some(out)
    }
    // Five length-prefixed JSON values: phase, user turn, assistant turn,
    // response source and research preview. The frame is wiped after use.
    fn wait_frame(input:&[u8])->Option<[&[u8];7]>{
        let mut at=0usize;
        let mut values:[&[u8];7]=[&[];7];
        for value in values.iter_mut(){
            let len=u32::from_le_bytes(input.get(at..at+4)?.try_into().ok()?) as usize;
            at=at.checked_add(4)?;
            let end=at.checked_add(len)?;
            *value=input.get(at..end)?;
            at=end;
        }
        if at!=input.len(){return None;}
        Some(values)
    }
    impl Job {
        fn get(&self,name:&str)->&[u8]{self.fields[field(name)].as_deref().unwrap_or(NULL)}
        fn set(&mut self,name:&str,value:&[u8]){
            let slot=&mut self.fields[field(name)];
            if let Some(buf)=slot{
                if buf.as_slice()==value{return;}
                // Keep small scalar allocations; do not hold a large prior
                // prompt's capacity after resetting its contents.
                if buf.capacity()<=4096{buf.fill(0);buf.clear();buf.extend_from_slice(value);return;}
                buf.fill(0);
            }
            *slot=Some(value.to_vec());
        }
        fn num(&self,name:&str)->u32{number(self.get(name))}
        fn truth(&self,name:&str)->bool{present(self.get(name))}
        fn confirmed(&self)->bool{self.truth("submittedUserTurnId")||[b"\"confirmed-submission\"".as_slice(),b"\"active-response\"",b"\"terminal-awaiting-bookkeeping\""].contains(&self.get("deliveryState"))}
        fn remaining(&self)->u32{(self.queue.len() as u32).saturating_add(self.truth("currentMessage") as u32)}
        fn total(&self)->u32{super::cpo_queue_total(self.num("totalMessages"),self.num("completedCount"),self.remaining())}
        fn reset(&mut self,mask:u32){
            if mask&1!=0{
                for n in ["retryAttemptCount","nextRetryDelayMs","nextRetryAt"]{self.set(n,ZERO);}
                for n in ["lastRetryableReason","retryClass","retryMode"]{self.set(n,EMPTY);}
                self.set("retryExhausted",FALSE);
            }
            if mask&2!=0{
                for n in ["waitStartedAt","lastResearchProgressAt"]{self.set(n,ZERO);}
                for n in ["sawDeepResearch","sawGenerating"]{self.set(n,FALSE);}
            }
            if mask&4!=0{
                for n in ["deliveryState","commandId","commandFingerprint","submissionAckSource","terminalAckSource","lastResponsePhase"]{self.set(n,EMPTY);}
                for n in ["submittedUserTurnId","assistantTurnId"]{self.set(n,NULL);}
            }
        }
        fn requeue(&mut self){
            if self.truth("currentMessage"){
                let current=self.fields[field("currentMessage")].take().unwrap();
                self.queue.push_front(current);
            }
            self.set("currentMessage",NULL);self.set("currentCommandNumber",ZERO);
        }
        fn snapshot(&self)->Vec<u8>{
            let mut out=vec![b'{'];
            fn emit(out:&mut Vec<u8>,key:&str,val:&[u8]){
                if out.len()>1{out.push(b',');}
                out.extend(quoted(key));out.push(b':');out.extend_from_slice(val);
            }
            // No current/pending prompt contents cross the snapshot boundary.
            for n in ["tabId","provider","conversationId","conversationType","targetKey","isRunning","isPaused","isStopped","pausedReason","lastError","runId","completedCount","currentCommandNumber","currentPhase","waitForIdleBeforeSend","deliveryTimeoutAttempts","retryAttemptCount","lastRetryableReason","retryClass","retryMode","nextRetryDelayMs","nextRetryAt","retryExhausted","waitStartedAt","lastResearchProgressAt","sawDeepResearch","sawGenerating","deliveryState","commandId","commandFingerprint","submittedUserTurnId","assistantTurnId","submissionAckSource","terminalAckSource","lastResponsePhase","rolloverInProgress","rolloverStage","rolloverReason","rolloverFromConversationId","rolloverToConversationId","rolloverNavigationStarted","rolloverRebindApplied","handoffSubmitted","handoffEstablished","handoffFingerprint","conversationGeneration","startedAt","updatedAt"]{
                let raw=self.get(n);
                let fallback=match n{
                    "provider"=>b"\"chatgpt\"".as_slice(),
                    "conversationType"=>if self.truth("conversationId"){b"\"existing\"".as_slice()}else{b"\"unknown\"".as_slice()},
                    "conversationId"|"submittedUserTurnId"|"assistantTurnId"|"rolloverFromConversationId"|"rolloverToConversationId"=>NULL,
                    "isRunning"|"isPaused"|"isStopped"|"waitForIdleBeforeSend"|"retryExhausted"|"sawDeepResearch"|"sawGenerating"|"rolloverInProgress"|"rolloverNavigationStarted"|"rolloverRebindApplied"|"handoffSubmitted"|"handoffEstablished"=>FALSE,
                    "tabId"|"completedCount"|"currentCommandNumber"|"deliveryTimeoutAttempts"|"retryAttemptCount"|"nextRetryDelayMs"|"nextRetryAt"|"waitStartedAt"|"lastResearchProgressAt"|"conversationGeneration"|"startedAt"|"updatedAt"=>ZERO,
                    _=>EMPTY
                };
                if n=="targetKey"&&!present(raw){
                    // Reconstruct the canonical key from already escaped JSON
                    // string fragments, preserving Unicode and lone surrogates.
                    let provider=self.get("provider");
                    let provider=if present(provider){provider}else{b"\"chatgpt\""};
                    let kind=self.get("conversationType");
                    let kind=if present(kind){kind}else{if self.truth("conversationId"){b"\"existing\"".as_slice()}else{b"\"unknown\"".as_slice()}};
                    let id=self.get("conversationId");
                    let body=|v:&[u8]|if v.first()==Some(&b'"')&&v.last()==Some(&b'"')&&v.len()>=2{Some(1..v.len()-1)}else{None};
                    let mut key=vec![b'"'];
                    if let Some(range)=body(provider){key.extend_from_slice(&provider[range]);}
                    key.push(b':');
                    if present(id){key.extend_from_slice(b"c:");if let Some(range)=body(id){key.extend_from_slice(&id[range]);}}
                    else if let Some(range)=body(kind){key.extend_from_slice(&kind[range]);}
                    key.push(b'"');emit(&mut out,n,&key);
                }else{emit(&mut out,n,if present(raw){raw}else{fallback});}
            }
            let status=if self.truth("isPaused"){"paused"}else if self.truth("isRunning"){"running"}else if self.truth("isStopped"){"stopped"}else{"idle"};
            emit(&mut out,"status",&quoted(status));
            for (name,value) in [("remaining",self.remaining() as usize),("pending",self.queue.len()),("totalMessages",self.total() as usize),("currentMessageLength",json_len(self.get("currentMessage"))),("nextMessageLength",self.queue.front().map_or(0,|v|json_len(v)))]{
                emit(&mut out,name,value.to_string().as_bytes());
            }
            emit(&mut out,"hasCurrentMessage",if self.truth("currentMessage"){TRUE}else{FALSE});
            out.push(b'}');out
        }
        fn new() -> Self {
            Self { fields: vec![None; super::DURABLE_FIELDS.len()+1], queue: VecDeque::new(), revision: 0, metadata: None, wait:None, dispatch_stage:super::background_runtime::DispatchStage::Ready }
        }
        fn dirty(&mut self, revision: u64) { self.revision = revision; self.metadata = None; }
    }
    #[derive(Default)]
    struct Store {
        jobs: BTreeMap<u32, Job>,
        next: u32,
        next_wait:u32,
        epoch: u64,
        input: Vec<u8>,
        output: Vec<u8>,
    }
    impl Store {
        fn advance(&mut self) -> u64 { self.epoch += 1; self.epoch }
        fn changed(&mut self, id: u32) {
            let revision = self.advance();
            self.jobs.get_mut(&id).unwrap().dirty(revision);
        }
        fn create(&mut self) -> u32 {
            let Some(id) = self.next.checked_add(1) else { return 0; };
            self.next = id;
            self.jobs.insert(id, Job::new());
            self.changed(id);
            id
        }
        // Initialize all scalars and the queue before allocating a visible
        // native owner. Repeated queue frames are ordered; duplicate scalar
        // indices or malformed prompt frames reject the entire operation.
        fn decode_initial(input:&[u8],restore:bool)->Option<Job>{
            let mut job=Job::new();let mut seen=vec![false;job.fields.len()];
            let mut at=0usize;
            while at<input.len(){
                let Some(header)=input.get(at..at+8)else{return None;};
                let idx=u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
                let len=u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
                at+=8;let Some(end)=at.checked_add(len)else{return None;};
                let Some(value)=input.get(at..end)else{return None;};at=end;
                if idx>=job.fields.len(){return None;}
                if idx==QUEUE{
                    if len<2||value.first()!=Some(&b'"')||value.last()!=Some(&b'"'){return None;}
                    job.queue.push_back(value.to_vec());
                }else{
                    if seen[idx]{return None;}seen[idx]=true;
                    if len!=0{job.fields[idx]=Some(value.to_vec());}
                }
            }
            if restore{
                let phase=match job.get("currentPhase"){b"\"waiting\""=>1,b"\"sending\""|b"\"awaiting-submission-ack\""=>2,b"\"terminal\""=>3,_=>0};
                let delivery=job.get("deliveryState");
                let flags=(job.confirmed() as u32)|(((delivery==b"\"terminal-awaiting-bookkeeping\"") as u32)<<1)|
                    (((matches!(delivery,b"\"pre-click\""|b"\"unknown-acceptance\"")) as u32)<<2)|((job.truth("currentMessage") as u32)<<3);
                match super::cpo_restore_action(phase,flags){
                    0=>{},
                    1=>{job.set("currentPhase",b"\"awaiting-response\"");if job.get("deliveryState")!=b"\"active-response\""{job.set("deliveryState",b"\"confirmed-submission\"");}},
                    2=>{job.set("currentPhase",b"\"terminal\"");job.set("deliveryState",b"\"terminal-awaiting-bookkeeping\"");},
                    3 if !job.confirmed()&&job.truth("currentMessage")=>{job.requeue();job.set("currentPhase",b"\"queued\"");job.reset(6);},
                    _=>return None
                }
                job.fields[super::DURABLE_FIELDS.len()]=Some(FALSE.to_vec());
            }
            Some(job)
        }
        fn initialize(&mut self,restore:bool)->u32{
            let mut input=std::mem::take(&mut self.input);
            let decoded=Self::decode_initial(&input,restore);
            input.fill(0);
            let Some(mut job)=decoded else{return 0;};
            let Some(id)=self.next.checked_add(1)else{return 0;};
            self.next=id;job.dirty(self.advance());self.jobs.insert(id,job);id
        }
        fn start(&mut self,now:f64)->u32{
            let mut input=std::mem::take(&mut self.input);
            let decoded=Self::decode_initial(&input,false);input.fill(0);
            let Some(mut job)=decoded else{return 0;};
            if !now.is_finite()||now<0.0||job.queue.is_empty()||
                super::cpo_restore_eligible(std::str::from_utf8(job.get("tabId")).ok().and_then(|v|v.parse::<f64>().ok()).unwrap_or(0.0),job.queue.len() as u32,0,0)!=1{return 0;}
            for name in ["provider","conversationType","targetKey","runId"]{
                if super::command_identity::decode_units(job.get(name)).is_none(){return 0;}
            }
            let wait=job.get("waitForIdleBeforeSend")==TRUE;
            // Initialize the durable schema from canonical defaults, accepting
            // only browser identity, run ID, queue and idle-wait preference.
            for (i,f) in super::DURABLE_FIELDS.iter().enumerate(){
                if matches!(f.name,"tabId"|"provider"|"conversationId"|"conversationType"|"targetKey"|"queue"|"runId"|"waitForIdleBeforeSend"){continue;}
                let value=match f.project{
                    2|7=>NULL,3|4|13|14=>FALSE,5|16|17|18=>ZERO,_=>EMPTY
                };
                job.fields[i]=Some(value.to_vec());
            }
            job.set("isRunning",TRUE);job.set("currentPhase",if wait{b"\"waiting-for-idle\""}else{b"\"queued\""});
            job.set("waitForIdleBeforeSend",if wait{TRUE}else{FALSE});
            job.set("totalMessages",job.queue.len().to_string().as_bytes());
            let time=now.to_string();job.set("startedAt",time.as_bytes());job.set("updatedAt",time.as_bytes());
            job.fields[super::DURABLE_FIELDS.len()]=Some(FALSE.to_vec());
            let Some(id)=self.next.checked_add(1)else{return 0;};
            self.next=id;job.dirty(self.advance());self.jobs.insert(id,job);id
        }
        // Length-prefixed complete job frames. Decode and validate every
        // record before assigning any visible native handles or revisions.
        fn restore_batch(&mut self)->u32{
            self.output.fill(0);self.output.clear();
            let mut input=std::mem::take(&mut self.input);
            let staged=(||{
                let mut at=0usize;let mut jobs=Vec::new();
                let mut tabs=std::collections::BTreeSet::new();
                while at<input.len(){
                    let len=u32::from_le_bytes(input.get(at..at+4)?.try_into().ok()?) as usize;at+=4;
                    let end=at.checked_add(len)?;
                    let job=Self::decode_initial(input.get(at..end)?,true)?;at=end;
                    let tab=std::str::from_utf8(job.get("tabId")).ok()?.parse::<u64>().ok()?;
                    if tab==0||tab>9007199254740991||!tabs.insert(tab)||jobs.len()>=65536{return None;}
                    if self.jobs.values().any(|j|j.get("tabId")==job.get("tabId")){return None;}
                    jobs.push(job);
                }
                Some(jobs)
            })();
            input.fill(0);
            let Some(staged)=staged else{return 0;};
            let Some(last)=self.next.checked_add(staged.len() as u32)else{return 0;};
            let revision=if staged.is_empty(){self.epoch}else{self.advance()};
            self.output.push(b'[');
            for (i,mut job) in staged.into_iter().enumerate(){
                let id=self.next+i as u32+1;
                job.dirty(revision);self.jobs.insert(id,job);
                if i!=0{self.output.push(b',');}self.output.extend_from_slice(id.to_string().as_bytes());
            }
            self.next=last;self.output.push(b']');
            self.output.len() as u32+1
        }
        // IDs and map keys are supplied by the host map (not by unrelated
        // stores sharing this WASM instance). Serialize both views in one call.
        fn checkpoint_batch(&mut self,mode:u32)->u32{
            let mut out=std::mem::take(&mut self.output);
            out.fill(0);out.clear();
            let mut input=std::mem::take(&mut self.input);
            let result=(||{
                if mode>2{return None;}
                let mut at=0usize;let mut rows=Vec::new();
                let mut keys=std::collections::BTreeSet::new();
                while at<input.len(){
                    let id=u32::from_le_bytes(input.get(at..at+4)?.try_into().ok()?);
                    let len=u32::from_le_bytes(input.get(at+4..at+8)?.try_into().ok()?) as usize;at+=8;
                    let end=at.checked_add(len)?;let key=input.get(at..end)?;at=end;
                    if key.len()<2||key.first()!=Some(&b'"')||key.last()!=Some(&b'"')||!keys.insert(key){return None;}
                    rows.push((key,self.jobs.get(&id)?));
                }
                out.push(b'{');
                if mode==0{out.extend_from_slice(b"\"serialized\":");out.extend_from_slice(self.epoch.to_string().as_bytes());out.extend_from_slice(b",\"items\":{\"runningJobs\":{");}
                if mode!=2{
                    for (i,(key,job)) in rows.iter().enumerate(){
                        if i!=0{out.push(b',');}out.extend_from_slice(key);out.push(b':');out.extend_from_slice(&job.snapshot());
                    }
                    out.push(b'}');
                }
                if mode==0{out.extend_from_slice(b",\"queueDurableJobs\":{");}
                if mode!=1{
                    for (i,(key,job)) in rows.iter().enumerate(){
                        if i!=0{out.push(b',');}out.extend_from_slice(key);out.push(b':');
                        super::durable_projection::project_into(&mut out,&job.fields,&job.queue)?;
                        if out.len()>MAX_INPUT{return None;}
                    }
                    out.push(b'}');
                }
                if mode==0{out.extend_from_slice(if rows.is_empty(){b",\"isRunning\":false}}".as_slice()}else{b",\"isRunning\":true}}".as_slice()});}
                if out.len()>MAX_INPUT{return None;}
                Some(())
            })();
            input.fill(0);input.clear();
            if input.capacity()<=256*1024{self.input=input;}
            if result.is_none(){out.fill(0);return 0;}
            self.output=out;self.output.len() as u32+1
        }
        fn mutate(&mut self, id: u32, field: u32, op: u32, index: u32) -> bool {
            let input = std::mem::take(&mut self.input);
            let Some(job) = self.jobs.get_mut(&id) else { return false; };
            let changed = match op {
                0 if field as usize != QUEUE && (field as usize) < job.fields.len() => {
                    let slot = &mut job.fields[field as usize];
                    let next = if input.is_empty() { None } else { Some(input) };
                    if *slot == next { return true; }
                    *slot = next;
                    // isProcessing is ephemeral; never invalidate durable snapshots.
                    (field as usize) < super::DURABLE_FIELDS.len()
                },
                1 if !input.is_empty() => { job.queue.push_back(input); true },
                2 if !input.is_empty() => { job.queue.push_front(input); true },
                3 if !input.is_empty() && index as usize <= job.queue.len() => {
                    job.queue.insert(index as usize, input); true
                },
                4 => { if job.queue.pop_front().is_none() { return false; } true },
                5 if !input.is_empty() => { job.metadata = Some((job.revision, input)); false },
                _ => return false,
            };
            if changed { self.changed(id); }
            true
        }

        // Atomic length-prefixed queue update. The host supplies JSON string
        // bytes so ECMAScript lone-surrogate semantics remain unchanged.
        fn bulk(&mut self,id:u32,op:u32,index:u32)->u32 {
            let mut input=std::mem::take(&mut self.input);
            let result=self.bulk_frame(id,op,index,&input);
            input.fill(0);input.clear();
            if input.capacity()<=256*1024{self.input=input;}
            result
        }
        fn bulk_frame(&mut self,id:u32,op:u32,index:u32,input:&[u8])->u32 {
            let Some(job)=self.jobs.get_mut(&id) else{return 0;};
            if !matches!(op,1..=3)||op==3&&index as usize>job.queue.len(){return 0;}
            let mut items=Vec::new();let mut at=0usize;
            while at<input.len(){
                let Some(header)=input.get(at..at+4) else{return 0;};
                let len=u32::from_le_bytes(header.try_into().unwrap()) as usize;
                at+=4;
                let Some(end)=at.checked_add(len) else{return 0;};
                let Some(value)=input.get(at..end) else{return 0;};
                if len<2||value.first()!=Some(&b'"')||value.last()!=Some(&b'"'){return 0;}
                items.push(value.to_vec());at=end;
            }
            let Some(length)=job.queue.len().checked_add(items.len()).and_then(|v|u32::try_from(v).ok()).and_then(|v|v.checked_add(1)) else{return 0;};
            if items.is_empty(){return length;}
            match op {
                1=>job.queue.extend(items),
                2=>for value in items.into_iter().rev(){job.queue.push_front(value);},
                3=>{let mut tail=job.queue.split_off(index as usize);job.queue.extend(items);job.queue.append(&mut tail);},
                _=>unreachable!()
            }
            self.changed(id);length
        }
        fn pop(&mut self,id:u32)->u32 {
            self.output.fill(0);self.output.clear();
            let Some(job)=self.jobs.get_mut(&id) else{return 0;};
            let Some(value)=job.queue.pop_front() else{return 0;};
            self.output=value;
            self.changed(id);
            u32::try_from(self.output.len()).ok().and_then(|v|v.checked_add(1)).unwrap_or(0)
        }
        // Per-job native wait lease. A completed or replaced worker cannot
        // publish a heartbeat, increment samples or release a successor's lease.
        fn wait_control(&mut self,id:u32,token:u32,op:u32,a:u32,b:u32,now:f64)->u32{
            let preview=if op==9{std::mem::take(&mut self.input)}else{Vec::new()};
            if !now.is_finite()||now<0.0{return u32::MAX;}
            let Some(job)=self.jobs.get_mut(&id)else{return u32::MAX;};
            if op==0{
                if job.wait.is_some(){return 0;}
                let Some(next)=self.next_wait.checked_add(1)else{return 0;};
                self.next_wait=next;
                job.wait=Some(super::background_runtime::ResponseWait::new(next,now));
                return next;
            }
            if token==0||!job.wait.as_ref().is_some_and(|w|w.token==token){return u32::MAX;}
            let mut wait=job.wait.take().unwrap();
            let mut dirty=false;
            let result=match op{
                1=>{if wait.polling{0}else{wait.polling=true;1}},
                2=>{wait.polling=false;1},
                3=>wait.sample(a,b),
                4=>{
                    let generating=if a&2!=0{TRUE}else{FALSE};
                    let research=if a&4!=0{TRUE}else{FALSE};
                    if job.get("sawGenerating")!=generating{job.set("sawGenerating",generating);dirty=true;}
                    if job.get("sawDeepResearch")!=research{job.set("sawDeepResearch",research);dirty=true;}
                    let fields=["sawGenerating","sawDeepResearch","currentPhase","deliveryState","lastResponsePhase",
                        "submittedUserTurnId","assistantTurnId","submissionAckSource","terminalAckSource"];
                    let signature=fields.map(|name|job.get(name));
                    if wait.persist(a&1!=0,now,&signature){
                        let time=now.to_string();
                        if job.get("updatedAt")!=time.as_bytes(){job.set("updatedAt",time.as_bytes());dirty=true;}
                        1
                    }else{0}
                },
                5=>wait.progress_log(now),
                6=>return 1, // drop lease
                7=>(!wait.polling) as u32,
                8=>{
                    let seen=job.get("sawGenerating")==TRUE||job.get("sawDeepResearch")==TRUE;
                    wait.settle((a&!64)|((seen as u32)<<6),b.clamp(1,32767))
                },
                9=>{
                    if !job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped")||
                        a&4==0||preview.len()<2||preview.first()!=Some(&b'"')||preview.last()!=Some(&b'"'){
                        u32::MAX
                    }else{
                        let old_gen=job.get("sawGenerating")==TRUE;
                        let old_research=job.get("sawDeepResearch")==TRUE;
                        let generating=old_gen||a&1!=0;
                        let research=old_research||a&2!=0;
                        let first_research=!old_research&&research;
                        let progress=wait.research_progress(preview,first_research||a&8!=0);
                        if generating!=old_gen{job.set("sawGenerating",TRUE);dirty=true;}
                        if research!=old_research{job.set("sawDeepResearch",TRUE);dirty=true;}
                        if progress{
                            let time=now.to_string();
                            if job.get("lastResearchProgressAt")!=time.as_bytes(){job.set("lastResearchProgressAt",time.as_bytes());dirty=true;}
                        }
                        wait.sample(0,1);
                        (first_research as u32)|((!old_gen as u32)<<1)|((generating as u32)<<2)|
                            ((research as u32)<<3)|((progress as u32)<<4)
                    }
                },
                10=>wait.next_poll_delay(a,b),
                11=>wait.mutation_wake_delay(b,now),
                _=>u32::MAX
            };
            job.wait=Some(wait);
            if dirty{self.changed(id);}
            result
        }
        // One native response transition consumes a complete browser observation.
        // The host supplies facts and performs browser/storage effects; Rust owns
        // failure precedence, activity tracking, settlement samples and job state.
        // Result low byte: 17..21 failure, 32 active, otherwise settlement 1..5.
        // Bits: 8 confirmed, 9 first research, 10 first response,
        // 11 saw generating, 12 saw research, 13 preview changed,
        // 14 checkpoint changed, 15 heartbeat due.
        fn wait_transition(&mut self,id:u32,token:u32,flags:u32,needed:u32,now:f64)->u32{
            let mut input=std::mem::take(&mut self.input);
            let result=(||{
                if !now.is_finite()||now<0.0{return u32::MAX;}
                let Some([phase,user,assistant,source,preview,command_user,command_fingerprint])=wait_frame(&input)else{return u32::MAX;};
                if preview.len()<2||preview.first()!=Some(&b'"')||preview.last()!=Some(&b'"'){return u32::MAX;}
                let Some(job)=self.jobs.get_mut(&id)else{return u32::MAX;};
                if !job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped"){return u32::MAX;}
                let Some(current)=job.wait.as_ref()else{return u32::MAX;};
                if token==0||current.token!=token||!current.polling{return u32::MAX;}
                let mut wait=job.wait.take().unwrap();
                let mut dirty=false;
                if present(user)&&!job.truth("submittedUserTurnId"){
                    job.set("submittedUserTurnId",user);dirty=true;
                }
                if present(assistant)&&job.get("assistantTurnId")!=assistant{
                    job.set("assistantTurnId",assistant);dirty=true;
                }
                if present(phase)&&job.get("lastResponsePhase")!=phase{
                    job.set("lastResponsePhase",phase);dirty=true;
                }

                let failure=flags&7;
                let mut result;
                if (1..=5).contains(&failure){
                    result=16+failure;
                }else if flags&(1<<6)!=0{
                    let old_generating=job.get("sawGenerating")==TRUE;
                    let old_research=job.get("sawDeepResearch")==TRUE;
                    let generating=old_generating||flags&(1<<5)!=0;
                    let research=old_research||flags&(1<<3)!=0;
                    let first_research=!old_research&&flags&(1<<3)!=0;
                    let first_response=!old_generating;
                    if generating&&!old_generating{job.set("sawGenerating",TRUE);dirty=true;}
                    if research&&!old_research{job.set("sawDeepResearch",TRUE);dirty=true;}
                    let preview_changed=wait.research_progress(preview.to_vec(),first_research||flags&(1<<5)!=0);
                    if preview_changed{
                        let timestamp=now.to_string();
                        if job.get("lastResearchProgressAt")!=timestamp.as_bytes(){
                            job.set("lastResearchProgressAt",timestamp.as_bytes());dirty=true;
                        }
                    }
                    wait.sample(0,1);
                    let response_phase=if flags&(1<<4)!=0{b"\"incomplete-tool\"".as_slice()}
                        else if present(phase){phase}else{b"\"active\"".as_slice()};
                    if job.get("lastResponsePhase")!=response_phase{
                        job.set("lastResponsePhase",response_phase);dirty=true;
                    }
                    if flags&(1<<10)!=0&&job.get("deliveryState")!=b"\"active-response\""{
                        job.set("deliveryState",b"\"active-response\"");dirty=true;
                    }
                    let heartbeat=wait.progress_log(now)!=0;
                    result=32|((first_research as u32)<<9)|((first_response as u32)<<10)|
                        ((generating as u32)<<11)|((research as u32)<<12)|
                        ((preview_changed as u32)<<13)|((heartbeat as u32)<<15);
                }else{
                    let seen=job.get("sawGenerating")==TRUE||job.get("sawDeepResearch")==TRUE;
                    let wait_existing=flags&(1<<7)!=0;
                    let has_binding=!wait_existing&&(present(command_user)||present(command_fingerprint));
                    let binding_matches=!present(command_user)||!present(user)||user==command_user;
                    let page_active=flags&(1<<6)!=0;
                    let transient_idle=phase==b"\"transient-idle\"";
                    let terminal_phase=phase==b"\"terminal\"";
                    let phase_absent=!present(phase);
                    let settle_flags=(wait_existing as u32)|((page_active as u32)<<1)|
                        ((transient_idle as u32)<<2)|((has_binding as u32)<<3)|
                        ((terminal_phase as u32)<<4)|((binding_matches as u32)<<5)|
                        ((seen as u32)<<6)|((phase_absent as u32)<<7)|
                        (((flags>>4)&1)<<8);
                    let settlement=wait.settle(settle_flags,needed.clamp(1,32767));
                    let action=settlement&255;
                    let confirmed=settlement&256!=0;
                    if action==3{
                        let next=if present(phase){phase}else{b"\"transient-idle\"".as_slice()};
                        if job.get("lastResponsePhase")!=next{job.set("lastResponsePhase",next);dirty=true;}
                    }else if action==4{
                        if job.get("lastResponsePhase")!=b"\"terminal\""{
                            job.set("lastResponsePhase",b"\"terminal\"");dirty=true;
                        }
                        if present(assistant)&&job.get("assistantTurnId")!=assistant{
                            job.set("assistantTurnId",assistant);dirty=true;
                        }
                        let ack=if present(source){source}else{b"\"bound-assistant-turn\"".as_slice()};
                        if job.get("terminalAckSource")!=ack{job.set("terminalAckSource",ack);dirty=true;}
                        if confirmed{
                            if job.get("currentPhase")!=b"\"terminal\""{
                                job.set("currentPhase",b"\"terminal\"");dirty=true;
                            }
                            if job.get("deliveryState")!=b"\"terminal-awaiting-bookkeeping\""{
                                job.set("deliveryState",b"\"terminal-awaiting-bookkeeping\"");dirty=true;
                            }
                        }
                    }
                    let heartbeat=flags&(1<<8)!=0&&wait.progress_log(now)!=0;
                    result=action|((confirmed as u32)<<8)|((heartbeat as u32)<<15);
                }

                if job.get("sawGenerating")==TRUE{result|=1<<11;}
                if job.get("sawDeepResearch")==TRUE{result|=1<<12;}
                let action=result&255;
                if failure==0&&(flags&(1<<6)!=0||(1..=5).contains(&action)){
                    let signature=["sawGenerating","sawDeepResearch","currentPhase","deliveryState","lastResponsePhase",
                        "submittedUserTurnId","assistantTurnId","submissionAckSource","terminalAckSource"]
                        .map(|name|job.get(name));
                    if wait.persist(false,now,&signature){
                        let timestamp=now.to_string();
                        if job.get("updatedAt")!=timestamp.as_bytes(){
                            job.set("updatedAt",timestamp.as_bytes());dirty=true;
                        }
                        result|=1<<14;
                    }
                }
                job.wait=Some(wait);
                if dirty{self.changed(id);}
                result
            })();
            input.fill(0);
            if input.capacity()<=256*1024{self.input=input;}
            result
        }
        // Admission, state/deadline reads and acquiring the poll lock are
        // one synchronous operation. 5 means another poll is in flight.
        fn poll_admit(&mut self,id:u32,token:u32,flags:u32,now:f64,started:f64,ordinary:f64,research:f64,stale:f64)->u32{
            let Some(job)=self.jobs.get_mut(&id)else{return 1;};
            let Some(wait)=job.wait.as_ref()else{return 1;};
            if token==0||wait.token!=token{return 1;}
            if wait.polling{return 5;}
            if ![now,started,ordinary,research,stale].iter().all(|v|v.is_finite()){return u32::MAX;}
            let last=std::str::from_utf8(job.get("lastResearchProgressAt")).ok().and_then(|s|s.parse::<f64>().ok()).filter(|v|*v!=0.0).unwrap_or(started);
            let facts=(!job.truth("isStopped")) as u32|(((job.truth("isRunning")&&!job.truth("isPaused")) as u32)<<1)|
                (flags&12)|((job.truth("sawDeepResearch") as u32)<<4);
            let gate=super::cpo_background_poll_gate(facts,now-started,ordinary,research,now-last,stale);
            if gate==0{
                let wait=job.wait.as_mut().unwrap();
                wait.polling=true;
                wait.poll_started(now);
            }
            gate
        }
        fn retry_tick(&self,id:u32,now:f64,slice:f64)->f64{
            let Some(job)=self.jobs.get(&id)else{return -1.0;};
            if !job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped")||
                job.get("currentPhase")!=b"\"retry-wait\""||!now.is_finite()||!slice.is_finite(){return -1.0;}
            let deadline=std::str::from_utf8(job.get("nextRetryAt")).ok().and_then(|s|s.parse::<f64>().ok()).unwrap_or(0.0);
            if !deadline.is_finite(){return -1.0;}
            (deadline-now).max(0.0).min(slice.max(5.0))
        }
        fn processing(&mut self,id:u32,op:u32)->u32{
            let Some(job)=self.jobs.get_mut(&id)else{return 0;};
            let slot=super::DURABLE_FIELDS.len();
            let active=job.truth("isRunning")&&!job.truth("isPaused")&&!job.truth("isStopped");
            match op{
                0 if active&&!job.fields[slot].as_deref().is_some_and(present)=>{
                    job.fields[slot]=Some(TRUE.to_vec());job.dispatch_stage=super::background_runtime::DispatchStage::Ready;1
                },
                1=>{job.fields[slot]=Some(FALSE.to_vec());job.dispatch_stage=super::background_runtime::DispatchStage::Finished;1},
                2=>active as u32,
                3=>if job.truth("isStopped"){1}else if !job.truth("isPaused")&&job.remaining()==0{2}else{0},
                4=>(active&&!job.fields[slot].as_deref().is_some_and(present)) as u32,
                5=>job.remaining(),
                6=>job.total(),
                7=>if job.truth("isPaused"){1}else if job.truth("isRunning"){2}else if job.truth("isStopped"){3}else{0},
                _=>0
            }
        }
        // Native continuation machine. The host supplies effect outcomes and
        // executes only the returned effect; it does not choose the next stage.
        // Effects: 0 return, 1 rollover, 2 terminal bookkeeping, 3 wait,
        // 4 retry wait, 5 recovery, 6 validate, 7 idle, 8 send, 9 delay,
        // 10 mismatch pause, 11 stopped cleanup, 12 completed cleanup.
        fn dispatch_effect(&mut self,id:u32,event:u32,now:f64)->u32{
            use super::background_runtime::DispatchStage as Stage;
            let Some(job)=self.jobs.get(&id)else{return 0;};
            let slot=super::DURABLE_FIELDS.len();
            if !job.fields[slot].as_deref().is_some_and(present){return 0;}
            let active=job.truth("isRunning")&&!job.truth("isPaused")&&!job.truth("isStopped");
            let queued=!job.queue.is_empty();
            // Validation reports observed facts; rollover state is native-owned.
            let event=if event==6&&job.truth("rolloverInProgress"){7}else{event};
            let Some((stage,action))=job.dispatch_stage.resume(event,active,queued)else{return u32::MAX;};
            self.jobs.get_mut(&id).unwrap().dispatch_stage=stage;
            match action{
                1=>return 0,2=>return 9,3=>return 7,4=>return 8,5=>return 1,6=>return 10,
                0=>{},_=>return u32::MAX
            }
            let next=self.decision(id,3,0);
            let (stage,effect)=match next{
                0|7=>{
                    let effect=match self.processing(id,3){1=>11,2=>12,_=>0};
                    (Stage::Finished,effect)
                },
                1=>(Stage::Rollover,1),
                2=>(Stage::CompleteCommand,2),
                3=>(Stage::Wait,3),
                4=>(Stage::Retry,4),
                5=>{
                    if !self.transaction_frame(id,21,0,now,&[]){return u32::MAX;}
                    (Stage::Wait,3)
                },
                6=>(Stage::Recover,5),
                8=>(Stage::ValidateIdle,6),
                9=>(Stage::ValidateSend,6),
                _=>return u32::MAX
            };
            self.jobs.get_mut(&id).unwrap().dispatch_stage=stage;
            effect
        }
        fn rollover_decision(&self,id:u32,stage:u32,observed:u32)->u32{
            let Some(j)=self.jobs.get(&id)else{return 0;};
            let flags=(j.truth("isRunning")&&!j.truth("isPaused")&&!j.truth("isStopped")) as u32
                |((observed&1)<<1)|((j.truth("rolloverInProgress") as u32)<<2)
                |((matches!(j.get("rolloverStage"),b"\"identity-confirmed\""|b"\"handoff-sending\""|b"\"handoff-waiting\""|b"\"handoff-established\""|b"\"resumed\"") as u32)<<3)
                |((j.truth("rolloverRebindApplied") as u32)<<4)|((observed&2)<<4)
                |((j.truth("rolloverNavigationStarted") as u32)<<6)
                |((j.truth("handoffSubmitted") as u32)<<7)|((j.truth("handoffEstablished") as u32)<<8)|((observed&4)<<7);
            super::cpo_rollover_next(stage,flags)
        }
        fn delivery_decision(&self,id:u32,stage:u32,observed:u32)->u32{
            let Some(j)=self.jobs.get(&id)else{return 0;};
            let flags=(j.truth("isRunning")&&!j.truth("isPaused")&&!j.truth("isStopped")) as u32
                |((observed&7)<<1)|((j.confirmed() as u32)<<4)|((j.truth("currentMessage") as u32)<<5)|((observed&8)<<3);
            super::cpo_delivery_recovery(stage,flags,j.num("deliveryTimeoutAttempts"),3)
        }
        fn recovery_step(&self,id:u32,stage:u32,success:u32,observed:u32)->u32{
            let Some(job)=self.jobs.get(&id)else{return 0;};
            let active=job.truth("isRunning")&&!job.truth("isPaused")&&!job.truth("isStopped");
            let decision=match stage{0=>self.delivery_decision(id,0,observed),
                6=>self.delivery_decision(id,1,observed),
                7=>self.delivery_decision(id,2,observed),
                8|9=>self.delivery_decision(id,3,observed),_=>0};
            super::recovery_effects::recovery_step(stage,active,success!=0,decision)
        }
        fn retry_plan(&self,id:u32,unlimited:u32,limit:u32,base:u32,factor:u32,max:u32,unlimited_delay:u32)->u32{
            let Some(j)=self.jobs.get(&id)else{return u32::MAX;};
            if !j.truth("isRunning")||j.truth("isPaused")||j.truth("isStopped")||!j.truth("currentMessage"){return u32::MAX;}
            let attempt=j.num("retryAttemptCount");
            if super::cpo_queue_can_retry(attempt,limit,unlimited)!=1{return 0;}
            if unlimited!=0{unlimited_delay.max(1)}else{super::cpo_queue_backoff(attempt,base,factor,max).max(1)}
        }
        fn decision(&self,id:u32,kind:u32,confirmed:u32)->u32 {
            let Some(j)=self.jobs.get(&id) else{return u32::MAX;};
            match kind {
                0=>j.confirmed() as u32,
                3=>self.decision(id,1,j.confirmed() as u32),
                1=>{
                    let phase=match j.get("currentPhase"){
                        b"\"terminal\""=>1,b"\"waiting\""|b"\"awaiting-response\""|b"\"active-response\""=>2,
                        b"\"retry-wait\""=>3,b"\"rollover-in-progress\""=>4,_=>0
                    };
                    let flags=(j.truth("isRunning") as u32)|((j.truth("isPaused") as u32)<<1)|
                        ((j.truth("isStopped") as u32)<<2)|((j.truth("currentMessage") as u32)<<3)|
                        (((confirmed!=0) as u32)<<4)|((j.truth("rolloverInProgress") as u32)<<5)|
                        ((j.truth("waitForIdleBeforeSend") as u32)<<6);
                    super::cpo_queue_next(flags,phase,j.queue.len() as u32)
                },
                2=>{
                    let phase=match j.get("currentPhase"){b"\"waiting\""=>1,b"\"sending\""|b"\"awaiting-submission-ack\""=>2,b"\"terminal\""=>3,_=>0};
                    let delivery=j.get("deliveryState");
                    let flags=(confirmed!=0) as u32|(((delivery==b"\"terminal-awaiting-bookkeeping\"") as u32)<<1)|
                        (((matches!(delivery,b"\"pre-click\""|b"\"unknown-acceptance\"")) as u32)<<2)|
                        ((j.truth("currentMessage") as u32)<<3);
                    super::cpo_restore_action(phase,flags)
                },_=>u32::MAX
            }
        }

        // A complete transition validates its frame and preconditions before
        // changing the deque or fields, then advances the revision once.
        fn transaction(&mut self,id:u32,op:u32,arg:u32,now:f64)->bool{
            let mut input=std::mem::take(&mut self.input);
            let result=self.transaction_frame(id,op,arg,now,&input);
            input.fill(0);input.clear();
            if input.capacity()<=256*1024{self.input=input;}
            result
        }
        fn transaction_frame(&mut self,id:u32,op:u32,arg:u32,now:f64,input:&[u8])->bool{
            let Some(job)=self.jobs.get_mut(&id) else{return false;};
            if !now.is_finite()||now<0.0{return false;}
            let Some(fields)=patch(input) else{return false;};
            let value=|name:&str|fields.iter().find(|(i,_)|*i==field(name)).and_then(|(_,v)|v.as_deref());
            match op{
                0=>{}, // generic atomic field patch
                1=>{if arg&!7!=0{return false;}job.reset(arg);},
                2=>{ // insert prompt, keeping paused next-insertion semantics
                    let Some(prompt)=value("currentMessage") else{return false;};
                    if !present(prompt)||prompt.first()!=Some(&b'"'){return false;}
                    let paused=job.truth("isPaused");
                    if !paused&&!job.truth("isRunning"){return false;}
                    if arg&1!=0||paused&&job.queue.is_empty(){job.queue.push_back(prompt.to_vec());}
                    else if paused{job.queue.insert(1,prompt.to_vec());}
                    else{job.queue.push_front(prompt.to_vec());}
                    // total is measured before insertion to avoid double counting.
                    let total=job.num("totalMessages").max(job.num("completedCount").saturating_add(job.remaining().saturating_sub(1))).saturating_add(1);
                    job.set("totalMessages",total.to_string().as_bytes());
                },
                3=>{ // completion bookkeeping
                    if !job.truth("currentMessage"){return false;}
                    let completed=job.num("completedCount").saturating_add(1);
                    job.set("completedCount",completed.to_string().as_bytes());
                    job.set("currentMessage",NULL);job.set("currentCommandNumber",ZERO);
                    job.set("currentPhase",b"\"queued\"");job.set("deliveryTimeoutAttempts",ZERO);job.reset(7);
                },
                4=>{ // pause: never requeue acknowledged submissions
                    let reason=value("pausedReason").unwrap_or(b"\"Queue paused because ChatGPT failed.\"");
                    if !job.confirmed(){if job.truth("currentMessage"){job.requeue();job.reset(4);}job.set("currentCommandNumber",ZERO);}
                    job.set("isRunning",FALSE);job.set("isPaused",TRUE);job.set("isStopped",FALSE);
                    job.set("pausedReason",reason);job.set("lastError",reason);job.set("currentPhase",b"\"paused\"");job.reset(2);
                },
                5=>{ // resume paused queue
                    if !job.truth("isPaused")||job.remaining()==0{return false;}
                    let confirmed=job.confirmed()&&job.truth("currentMessage");
                    job.set("isPaused",FALSE);job.set("isRunning",TRUE);job.set("isStopped",FALSE);
                    job.set("pausedReason",EMPTY);job.set("lastError",EMPTY);
                    job.set("currentPhase",if confirmed{b"\"awaiting-response\""}else{b"\"queued\""});job.reset(3);
                },
                6=>{ // retry settlement after delay, preserving confirmed sends
                    if !job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped"){return false;}
                    if job.truth("currentMessage")&&job.confirmed(){
                        job.set("currentPhase",b"\"awaiting-response\"");job.set("deliveryState",b"\"confirmed-submission\"");job.reset(2);
                    }else{job.requeue();job.set("currentPhase",b"\"queued\"");job.reset(4);}
                    job.set("nextRetryAt",ZERO);
                },
                7=>{ // claim next command; fingerprint supplied for exact peek
                    if !job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped")||job.truth("currentMessage"){return false;}
                    let Some(expected)=value("currentMessage") else{return false;};
                    if job.queue.front().map(Vec::as_slice)!=Some(expected)||value("commandFingerprint").is_none(){return false;}
                    let prompt=job.queue.pop_front().unwrap();
                    job.fields[field("currentMessage")]=Some(prompt);
                    let n=job.num("completedCount").saturating_add(1);
                    job.set("currentCommandNumber",n.to_string().as_bytes());
                    job.set("lastError",EMPTY);job.set("currentPhase",b"\"sending\"");job.reset(6);
                    job.set("deliveryState",b"\"pre-click\"");
                    if let Some(fp)=value("commandFingerprint"){job.set("commandFingerprint",fp);}
                    // run ID and number are generated by the host only for JSON
                    // string escaping; command numbering is owned here.
                    if let Some(cid)=value("commandId"){job.set("commandId",cid);}
                },
                8=>{ // arm retry atomically after asynchronous settings lookup
                    if !job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped")||!job.truth("currentMessage"){return false;}
                    let delay=arg.max(1);
                    let n=job.num("retryAttemptCount").saturating_add(1);
                    job.set("retryAttemptCount",n.to_string().as_bytes());job.set("retryExhausted",FALSE);
                    job.set("nextRetryDelayMs",delay.to_string().as_bytes());
                    job.set("nextRetryAt",(now+f64::from(delay)).to_string().as_bytes());job.set("currentPhase",b"\"retry-wait\"");job.reset(2);
                    for name in ["retryMode","lastError","retryClass","lastRetryableReason"]{if let Some(v)=value(name){job.set(name,v);}}
                },
                9=>{ // authorized rollover rebind, generation advances once
                    if !job.truth("rolloverInProgress")||!job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped"){return false;}
                    for name in ["provider","conversationId","conversationType","targetKey"]{if value(name).is_none(){return false;}}
                    let target_id=value("conversationId").unwrap();
                    let kind=match value("conversationType").unwrap(){b"\"existing\""=>1,b"\"new\""=>2,_=>0};
                    let flags=(value("provider")==Some(b"\"chatgpt\"".as_slice())) as u32
                        |((present(target_id) as u32)<<1)|(((target_id!=job.get("rolloverFromConversationId")) as u32)<<2)
                        |((job.truth("rolloverFromConversationId") as u32)<<3)|((job.truth("rolloverNavigationStarted") as u32)<<4);
                    if super::cpo_rollover_fresh(kind,flags)!=1{return false;}
                    for name in ["provider","conversationId","conversationType","targetKey"]{job.set(name,value(name).unwrap());}
                    let id=job.get("conversationId").to_vec();job.set("rolloverToConversationId",&id);
                    if !job.truth("rolloverRebindApplied"){let n=job.num("conversationGeneration").saturating_add(1);job.set("conversationGeneration",n.to_string().as_bytes());job.set("rolloverRebindApplied",TRUE);}
                    job.set("rolloverStage",b"\"identity-confirmed\"");
                },
                10=>{ // recovered unconfirmed command
                    if job.confirmed()||!job.truth("currentMessage"){return false;}
                    job.requeue();job.set("currentPhase",b"\"queued\"");
                },
                11=>{ // reconcile decoded checkpoint after publication
                    match arg{
                        1 if job.confirmed()=>{job.set("currentPhase",b"\"awaiting-response\"");if job.get("deliveryState")!=b"\"active-response\""{job.set("deliveryState",b"\"confirmed-submission\"");}},
                        2=>{job.set("currentPhase",b"\"terminal\"");job.set("deliveryState",b"\"terminal-awaiting-bookkeeping\"");},
                        3 if !job.confirmed()&&job.truth("currentMessage")=>{job.requeue();job.set("currentPhase",b"\"queued\"");job.reset(6);},
                        _=>return false
                    }
                },
                12=>{ // atomic conversation rollover checkpoints
                    if !job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped"){return false;}
                    if arg!=0&&!job.truth("rolloverInProgress"){return false;}
                    match arg{
                        0=>{
                            if !job.truth("rolloverInProgress"){
                                let from=if job.truth("conversationId"){job.get("conversationId")}else{job.get("rolloverFromConversationId")}.to_vec();
                                job.set("rolloverFromConversationId",&from);
                                job.set("rolloverToConversationId",NULL);
                                job.set("rolloverInProgress",TRUE);job.set("rolloverStage",b"\"detected\"");
                                job.set("rolloverReason",b"\"conversation-max-length\"");
                                for n in ["rolloverNavigationStarted","rolloverRebindApplied","handoffSubmitted","handoffEstablished"]{job.set(n,FALSE);}
                                job.set("handoffFingerprint",EMPTY);
                                job.set("rolloverContext",EMPTY);
                            }
                            job.set("currentPhase",b"\"rollover-in-progress\"");job.set("retryClass",b"\"conversation-max-length\"");
                            job.reset(7);
                            // Preserve the rollover failure class after resetting retry fields.
                            job.set("retryClass",b"\"conversation-max-length\"");
                        },
                        1=>{if job.truth("rolloverNavigationStarted")||job.truth("rolloverRebindApplied"){return false;}
                            job.set("rolloverNavigationStarted",TRUE);job.set("rolloverStage",b"\"navigating\"");},
                        2=>{if !job.truth("rolloverNavigationStarted"){return false;}job.set("rolloverStage",b"\"awaiting-new-identity\"");},
                        3=>{if !job.truth("rolloverRebindApplied")||job.truth("handoffSubmitted"){return false;}
                            job.set("rolloverStage",b"\"handoff-sending\"");
                            if !job.truth("handoffFingerprint"){
                                let Some(fp)=value("handoffFingerprint")else{return false;};
                                if !present(fp){return false;}job.set("handoffFingerprint",fp);
                            }
                        },
                        4=>{if !job.truth("rolloverRebindApplied"){return false;}job.set("handoffSubmitted",TRUE);job.set("rolloverStage",b"\"handoff-waiting\"");job.reset(6);},
                        5=>{if !job.truth("handoffSubmitted"){return false;}job.set("handoffEstablished",TRUE);job.set("rolloverStage",b"\"handoff-established\"");},
                        6=>{if !job.truth("handoffEstablished"){return false;}
                            job.requeue();job.reset(7);job.set("rolloverInProgress",FALSE);job.set("rolloverStage",b"\"resumed\"");
                            for n in ["rolloverNavigationStarted","rolloverRebindApplied","handoffSubmitted","handoffEstablished"]{job.set(n,FALSE);}
                            job.set("handoffFingerprint",EMPTY);job.set("rolloverContext",EMPTY);job.set("currentPhase",b"\"queued\"");job.set("lastError",EMPTY);
                        },
                        _=>return false
                    }
                },
                13=>{ // delivery recovery entry, resume or safe requeue
                    if !job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped"){return false;}
                    match arg{
                        0=>{let n=job.num("deliveryTimeoutAttempts").saturating_add(1);job.set("deliveryTimeoutAttempts",n.to_string().as_bytes());},
                        1=>job.set("currentPhase",b"\"recovering\""),
                        2=>{job.set("currentPhase",b"\"awaiting-response\"");
                            if value("sawGenerating")==Some(TRUE){job.set("sawGenerating",TRUE);}
                            if value("sawDeepResearch")==Some(TRUE){job.set("sawDeepResearch",TRUE);}
                        },
                        3=>{if job.confirmed()||!job.truth("currentMessage"){return false;}job.requeue();job.set("currentPhase",b"\"queued\"");job.reset(4);},
                        4=>job.set("deliveryTimeoutAttempts",ZERO),
                        _=>return false
                    }
                },
                14=>{ // retry exhaustion: a single revision
                    if !job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped")||!job.truth("currentMessage"){return false;}
                    let Some(reason)=value("lastError")else{return false;};
                    job.set("retryExhausted",TRUE);job.set("retryMode",if arg!=0{b"\"unlimited\"".as_slice()}else{b"\"finite\"".as_slice()});
                    job.set("lastError",reason);
                },
                15=>{
                    if !job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped"){return false;}
                    let mut changed=false;
                    for name in ["submittedUserTurnId","assistantTurnId","lastResponsePhase","terminalAckSource"]{
                        if let Some(v)=value(name){
                            if present(v)&&job.get(name)!=v&&(name!="submittedUserTurnId"||!job.truth(name)){
                                job.set(name,v);changed=true;
                            }
                        }
                    }
                    if arg&1!=0&&job.get("deliveryState")!=b"\"active-response\""{job.set("deliveryState",b"\"active-response\"");changed=true;}
                    if arg&2!=0{
                        if job.get("currentPhase")!=b"\"terminal\""{job.set("currentPhase",b"\"terminal\"");changed=true;}
                        if job.get("deliveryState")!=b"\"terminal-awaiting-bookkeeping\""{job.set("deliveryState",b"\"terminal-awaiting-bookkeeping\"");changed=true;}
                    }
                    if changed{self.changed(id);}
                    return true;
                },
                16=>{
                    if !job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped"){return false;}
                    if arg==0{job.set("currentPhase",b"\"waiting-for-idle\"");}
                    else if arg==1{job.set("waitForIdleBeforeSend",FALSE);job.set("currentPhase",b"\"queued\"");}
                    else{return false;}
                },
                17=>{ // Claim the exact native queue head, without host copies.
                    if !job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped")||
                        job.truth("currentMessage")||job.truth("waitForIdleBeforeSend")||job.truth("rolloverInProgress"){return false;}
                    let Some(prompt)=job.queue.front()else{return false;};
                    let Some(fp)=super::command_identity::fingerprint_json(prompt)else{return false;};
                    let n=job.num("completedCount").saturating_add(1);
                    let Some(cid)=super::command_identity::command_id(job.get("runId"),n)else{return false;};
                    // Every fallible validation precedes the mutation.
                    let prompt=job.queue.pop_front().unwrap();
                    job.fields[field("currentMessage")]=Some(prompt);
                    job.set("currentCommandNumber",n.to_string().as_bytes());
                    job.set("lastError",EMPTY);job.set("currentPhase",b"\"sending\"");job.reset(6);
                    job.set("deliveryState",b"\"pre-click\"");
                    job.set("commandFingerprint",&fp);job.set("commandId",&cid);
                },
                18=>{ // Submission acknowledgment, atomically preserving prior IDs.
                    if !job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped"){return false;}
                    match arg{
                        0=>{job.set("currentPhase",b"\"awaiting-submission-ack\"");job.set("deliveryState",b"\"unknown-acceptance\"");},
                        1|2=>{
                            if arg==1&&!value("submittedUserTurnId").is_some_and(present){return false;}
                            job.set("deliveryState",b"\"confirmed-submission\"");
                            for name in ["submittedUserTurnId","submissionAckSource","commandFingerprint"]{
                                if let Some(v)=value(name){if present(v){job.set(name,v);}}
                            }
                            if arg==2{job.set("submissionAckSource",b"\"generation-started\"");}
                        },
                        3=>{
                            if !job.truth("currentMessage"){return false;}
                            job.set("currentPhase",b"\"awaiting-response\"");job.set("deliveryState",b"\"confirmed-submission\"");
                            for name in ["submittedUserTurnId","submissionAckSource","commandFingerprint"]{
                                if let Some(v)=value(name){if present(v){job.set(name,v);}}
                            }
                        },
                        _=>return false
                    }
                },
                19=>{ // Rollover new->existing promotion, without a second generation increment.
                    if !job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped")||
                        !job.truth("rolloverInProgress")||!job.truth("rolloverRebindApplied")||
                        job.get("conversationType")!=b"\"new\""{return false;}
                    let Some(target)=value("conversationId")else{return false;};
                    let Some(key)=value("targetKey")else{return false;};
                    if !present(target)||!present(key)||target==job.get("rolloverFromConversationId")||
                        value("provider")!=Some(job.get("provider")){return false;}
                    job.set("conversationId",target);job.set("conversationType",b"\"existing\"");
                    job.set("targetKey",key);job.set("rolloverToConversationId",target);
                },
                20=>{ // Cancellation invalidates the native wait immediately.
                    job.set("isRunning",FALSE);job.set("isPaused",FALSE);job.set("isStopped",TRUE);
                    job.set("rolloverContext",EMPTY);job.wait=None;
                },
                21=>{ // resume confirmed command without resending
                    if !job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped")||
                        !job.confirmed()||!job.truth("currentMessage"){return false;}
                    job.set("currentPhase",b"\"awaiting-response\"");
                },
                22=>{ // failure classification and nonretryable error are one mutation
                    if !job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped")||!job.truth("currentMessage"){return false;}
                    let (Some(class),Some(reason))=(value("retryClass"),value("lastRetryableReason"))else{return false;};
                    job.set("retryClass",class);job.set("lastRetryableReason",reason);
                    if arg==0{job.set("lastError",reason);}
                },
                _=>return false
            }
            if op==0{for (i,v) in fields{if job.fields[i].as_deref()!=v{if let Some(old)=job.fields[i].as_mut(){old.fill(0);}job.fields[i]=v.map(<[u8]>::to_vec);}}}
            if op!=1&&op!=11{job.set("updatedAt",now.to_string().as_bytes());}
            self.changed(id);true
        }
        fn target_decision(&mut self,id:u32,now:f64)->u32{
            let input=std::mem::take(&mut self.input);
            let Some(job)=self.jobs.get_mut(&id)else{return u32::MAX;};
            if !now.is_finite()||now<0.0||!job.truth("isRunning")||job.truth("isPaused")||job.truth("isStopped"){return u32::MAX;}
            let Some(fields)=patch(&input)else{return u32::MAX;};
            let value=|name:&str|fields.iter().find(|(i,_)|*i==field(name)).and_then(|(_,v)|v.as_deref());
            let (Some(provider),Some(kind),Some(target),Some(key))=(value("provider"),value("conversationType"),value("conversationId"),value("targetKey"))else{return u32::MAX;};
            let kind_code=|v:&[u8]|match v{b"\"existing\""=>1,b"\"new\""=>2,b"\"unsupported\""=>3,_=>0};
            let old_provider=if job.truth("provider"){job.get("provider")}else if present(provider){provider}else{b"\"chatgpt\""};
            let mut changed=false;
            let decision=if job.truth("rolloverInProgress"){
                let flags=(provider==b"\"chatgpt\""&&old_provider==b"\"chatgpt\"") as u32|
                    ((present(target) as u32)<<1)|(((target!=job.get("rolloverFromConversationId")) as u32)<<2)|
                    ((job.truth("rolloverFromConversationId") as u32)<<3)|((job.truth("rolloverNavigationStarted") as u32)<<4);
                if super::cpo_rollover_fresh(kind_code(kind),flags)!=1{10}
                else if !job.truth("rolloverRebindApplied"){
                    for (name,v) in [("provider",provider),("conversationId",target),("conversationType",kind),("targetKey",key)]{job.set(name,v);}
                    job.set("rolloverToConversationId",target);
                    let n=job.num("conversationGeneration").saturating_add(1);
                    job.set("conversationGeneration",n.to_string().as_bytes());
                    job.set("rolloverRebindApplied",TRUE);job.set("rolloverStage",b"\"identity-confirmed\"");
                    changed=true;9
                }else if job.get("conversationType")==b"\"new\""&&kind_code(kind)==1&&present(target){
                    job.set("conversationId",target);job.set("conversationType",kind);job.set("targetKey",key);job.set("rolloverToConversationId",target);
                    changed=true;9
                }else if job.get("conversationType")==kind&&job.get("conversationId")==target{9}
                else{10}
            }else{
                let flags=(present(provider)&&provider!=b"\"unknown\""&&provider!=old_provider) as u32|
                    ((job.truth("conversationId") as u32)<<1)|((present(target) as u32)<<2)|
                    (((target==job.get("conversationId")) as u32)<<3);
                let decision=super::cpo_job_binding(kind_code(job.get("conversationType")),kind_code(kind),flags);
                if decision==3||decision==8{
                    let p=if present(provider){provider}else{old_provider}.to_vec();
                    for (name,v) in [("provider",p.as_slice()),("conversationId",target),("conversationType",kind),("targetKey",key)]{job.set(name,v);}
                    changed=true;
                }else if decision==0&&!job.truth("provider"){
                    let p=old_provider.to_vec();job.set("provider",&p);changed=true;
                }
                decision
            };
            if changed{job.set("updatedAt",now.to_string().as_bytes());self.changed(id);}
            decision|((changed as u32)<<8)
        }
        fn handoff_record(job:&Job)->Option<Vec<u8>>{
            if !job.truth("rolloverInProgress")||!job.truth("rolloverRebindApplied"){return None;}
            let run=if job.truth("runId"){super::command_identity::decode_units(job.get("runId"))?}else{Vec::new()};
            let context=if job.truth("rolloverContext"){super::command_identity::decode_units(job.get("rolloverContext")).unwrap_or_default()}else{Vec::new()};
            let pending=if job.truth("currentMessage"){job.get("currentMessage")}else{job.queue.front().map(Vec::as_slice).unwrap_or(EMPTY)};
            let numbers=[job.num("conversationGeneration") as usize,job.num("completedCount") as usize,
                job.num("currentCommandNumber") as usize,job.queue.len(),json_len(pending)];
            let parts:Vec<Vec<u16>>=numbers.iter().map(|n|n.to_string().encode_utf16().collect()).collect();
            let fields=[run.as_slice(),parts[0].as_slice(),parts[1].as_slice(),parts[2].as_slice(),parts[3].as_slice(),parts[4].as_slice(),context.as_slice()];
            let units=super::presentation_batch::handoff(&fields)?;
            let text=super::command_identity::encode_units(&units);
            let fp=if job.truth("handoffFingerprint"){job.get("handoffFingerprint").to_vec()}
                else{super::command_identity::fingerprint_json(&text)?};
            let mut out=b"{\"text\":".to_vec();out.extend_from_slice(&text);
            out.extend_from_slice(b",\"fingerprint\":");out.extend_from_slice(&fp);out.push(b'}');Some(out)
        }
        // Borrow an individual immutable JSON value directly. The caller
        // must consume it synchronously, before any subsequent WASM call.
        // Low 32 bits: address, high 32 bits: byte count. Zero means absent.
        #[cfg(target_arch="wasm32")]
        fn read_view(&self,id:u32,field:u32,index:u32)->u64{
            let Some(job)=self.jobs.get(&id)else{return 0;};
            let bytes=if field as usize==QUEUE{
                if index==u32::MAX{return 0;}
                job.queue.get(index as usize).map(Vec::as_slice)
            }else{job.fields.get(field as usize).and_then(Option::as_deref)};
            let Some(bytes)=bytes else{return 0;};
            if bytes.is_empty(){return 0;}
            ((bytes.len() as u64)<<32)|(bytes.as_ptr() as u32 as u64)
        }
        // Bitmask selects only requested scalar fields. Never materialize
        // pending prompts or unrelated metadata for a hot-path read.
        fn read_fields(&mut self,id:u32,lo:u32,hi:u32)->u32{
            self.output.fill(0);self.output.clear();
            let Some(job)=self.jobs.get(&id)else{return 0;};
            let mask=(lo as u64)|((hi as u64)<<32);
            self.output.push(b'{');
            for (i,desc) in super::DURABLE_FIELDS.iter().enumerate(){
                if i==QUEUE||mask&(1u64<<i)==0{continue;}
                let Some(value)=job.fields[i].as_deref()else{continue;};
                if self.output.len()>1{self.output.push(b',');}
                self.output.push(b'"');self.output.extend_from_slice(desc.name.as_bytes());self.output.extend_from_slice(b"\":");
                self.output.extend_from_slice(value);
            }
            self.output.push(b'}');
            u32::try_from(self.output.len()).ok().and_then(|n|n.checked_add(1)).unwrap_or(0)
        }
        fn read(&mut self, id: u32, field: u32, index: u32) -> u32 {
            self.output.clear();
            let Some(job) = self.jobs.get(&id) else { return 0; };
            if field == u32::MAX-3 {
                let Some(bytes)=Self::handoff_record(job)else{return 0;};self.output=bytes;
            }else if field == u32::MAX-2 {
                let Some(bytes)=super::durable_projection::project(&job.fields,&job.queue)else{return 0;};
                self.output=bytes;
            }
            else if field == u32::MAX-1 { self.output=job.snapshot(); }
            else if field == METADATA {
                let Some((revision, bytes)) = &job.metadata else { return 0; };
                if *revision != job.revision { return 0; }
                self.output.extend_from_slice(bytes);
            } else if field as usize == QUEUE {
                if index == u32::MAX {
                    self.output.push(b'[');
                    for (i, item) in job.queue.iter().enumerate() {
                        if i != 0 { self.output.push(b','); }
                        self.output.extend_from_slice(item);
                    }
                    self.output.push(b']');
                } else {
                    let Some(bytes) = job.queue.get(index as usize) else { return 0; };
                    self.output.extend_from_slice(bytes);
                }
            } else {
                let Some(Some(bytes)) = job.fields.get(field as usize) else { return 0; };
                self.output.extend_from_slice(bytes);
            }
            u32::try_from(self.output.len()).ok().and_then(|n| n.checked_add(1)).unwrap_or(0)
        }
    }
    thread_local! { static STORE: RefCell<Store> = RefCell::new(Store::default()); }
    #[no_mangle]
    pub extern "C" fn cpo_live_initialize()->u32{STORE.with(|s|s.borrow_mut().initialize(false))}
    #[no_mangle]
    pub extern "C" fn cpo_live_restore()->u32{STORE.with(|s|s.borrow_mut().initialize(true))}
    #[no_mangle]
    pub extern "C" fn cpo_live_start(now:f64)->u32{STORE.with(|s|s.borrow_mut().start(now))}
    #[no_mangle]
    pub extern "C" fn cpo_live_restore_batch()->u32{STORE.with(|s|s.borrow_mut().restore_batch())}
    #[no_mangle]
    pub extern "C" fn cpo_live_checkpoint_batch(mode:u32)->u32{STORE.with(|s|s.borrow_mut().checkpoint_batch(mode))}
    #[no_mangle]
    pub extern "C" fn cpo_live_new() -> u32 { STORE.with(|s| s.borrow_mut().create()) }
    #[no_mangle]
    pub extern "C" fn cpo_live_delete(id: u32) -> u32 {
        STORE.with(|s| {
            let mut s = s.borrow_mut();
            if s.jobs.remove(&id).is_none() { return 0; }
            s.advance(); 1
        })
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_epoch() -> f64 { STORE.with(|s| s.borrow().epoch as f64) }
    #[no_mangle]
    pub extern "C" fn cpo_live_len(id: u32) -> u32 {
        STORE.with(|s| s.borrow().jobs.get(&id).map_or(0, |j| j.queue.len() as u32))
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_input(len: u32) -> usize {
        if len as usize > MAX_INPUT { return 0; }
        STORE.with(|s| {
            let mut s = s.borrow_mut();
            s.input.resize(len as usize, 0);
            s.input.as_mut_ptr() as usize
        })
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_write(id: u32, field: u32, op: u32, index: u32) -> u32 {
        STORE.with(|s| s.borrow_mut().mutate(id,field,op,index) as u32)
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_bulk(id:u32,op:u32,index:u32)->u32{
        STORE.with(|s|s.borrow_mut().bulk(id,op,index))
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_pop(id:u32)->u32{
        STORE.with(|s|s.borrow_mut().pop(id))
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_decision(id:u32,kind:u32,confirmed:u32)->u32{
        STORE.with(|s|s.borrow().decision(id,kind,confirmed))
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_wait(id:u32,token:u32,op:u32,a:u32,b:u32,now:f64)->u32{
        STORE.with(|s|s.borrow_mut().wait_control(id,token,op,a,b,now))
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_wait_transition(id:u32,token:u32,flags:u32,needed:u32,now:f64)->u32{
        STORE.with(|s|s.borrow_mut().wait_transition(id,token,flags,needed,now))
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_rollover(id:u32,stage:u32,observed:u32)->u32{
        STORE.with(|s|s.borrow().rollover_decision(id,stage,observed))
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_delivery(id:u32,stage:u32,observed:u32)->u32{
        STORE.with(|s|s.borrow().delivery_decision(id,stage,observed))
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_recovery_step(id:u32,stage:u32,success:u32,observed:u32)->u32{
        STORE.with(|s|s.borrow().recovery_step(id,stage,success,observed))
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_retry_plan(id:u32,unlimited:u32,limit:u32,base:u32,factor:u32,max:u32,unlimited_delay:u32)->u32{
        STORE.with(|s|s.borrow().retry_plan(id,unlimited,limit,base,factor,max,unlimited_delay))
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_poll_admit(id:u32,token:u32,flags:u32,now:f64,started:f64,ordinary:f64,research:f64,stale:f64)->u32{
        STORE.with(|s|s.borrow_mut().poll_admit(id,token,flags,now,started,ordinary,research,stale))
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_read_fields(id:u32,lo:u32,hi:u32)->u32{STORE.with(|s|s.borrow_mut().read_fields(id,lo,hi))}
    #[no_mangle]
    pub extern "C" fn cpo_live_retry_tick(id:u32,now:f64,slice:f64)->f64{STORE.with(|s|s.borrow().retry_tick(id,now,slice))}
    #[no_mangle]
    pub extern "C" fn cpo_live_processing(id:u32,op:u32)->u32{
        STORE.with(|s|s.borrow_mut().processing(id,op))
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_dispatch_effect(id:u32,event:u32,now:f64)->u32{
        STORE.with(|s|s.borrow_mut().dispatch_effect(id,event,now))
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_target(id:u32,now:f64)->u32{STORE.with(|s|s.borrow_mut().target_decision(id,now))}
    #[no_mangle]
    pub extern "C" fn cpo_live_transaction(id:u32,op:u32,arg:u32,now:f64)->u32{
        STORE.with(|s|s.borrow_mut().transaction(id,op,arg,now) as u32)
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_transaction_empty(id:u32,op:u32,arg:u32,now:f64)->u32{
        STORE.with(|s|s.borrow_mut().transaction_frame(id,op,arg,now,&[]) as u32)
    }
    #[cfg(target_arch="wasm32")]
    #[no_mangle]
    pub extern "C" fn cpo_live_read_view(id:u32,field:u32,index:u32)->u64{
        STORE.with(|s|s.borrow().read_view(id,field,index))
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_read(id: u32, field: u32, index: u32) -> u32 {
        STORE.with(|s| s.borrow_mut().read(id,field,index))
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_output() -> usize {
        STORE.with(|s| s.borrow().output.as_ptr() as usize)
    }
    #[no_mangle]
    pub extern "C" fn cpo_live_wipe() {
        STORE.with(|s| {
            let mut s = s.borrow_mut();
            s.output.fill(0);
            s.output.clear();
            if s.output.capacity()>256*1024{s.output.shrink_to(256*1024);}
        })
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn bulk_mutations_are_ordered_and_atomic(){
            let mut s=Store::default();let id=s.create();
            fn frame(items:&[&[u8]])->Vec<u8>{
                let mut out=Vec::new();
                for item in items{out.extend_from_slice(&(item.len() as u32).to_le_bytes());out.extend_from_slice(item);}
                out
            }
            s.input=frame(&[b"\"b\"",b"\"c\""]);
            let epoch=s.epoch;assert_eq!(s.bulk(id,1,0),3);assert_eq!(s.epoch,epoch+1);
            s.input=frame(&[b"\"a\"",b"\"a2\""]);assert_eq!(s.bulk(id,2,0),5);
            s.input=frame(&[b"\"insert\""]);assert_eq!(s.bulk(id,3,2),6);
            s.input=frame(&[b"\"valid\"",b"invalid"]);let epoch=s.epoch;
            assert_eq!(s.bulk(id,1,0),0);assert_eq!(s.epoch,epoch);
            s.read(id,QUEUE as u32,u32::MAX);assert_eq!(s.output,b"[\"a\",\"a2\",\"insert\",\"b\",\"c\"]");
            assert_eq!(s.pop(id),4);assert_eq!(s.output,b"\"a\"");
            s.input=b"true".to_vec();assert!(s.mutate(id,field("isRunning") as u32,0,0));
            assert_eq!(s.decision(id,1,0),9);
        }
        #[test]
        fn deque_order_and_checkpoint_invalidation() {
            let mut s = Store::default();
            let id = s.create();
            for (op, index, value) in [(1,0,b"\"b\"".as_slice()),(2,0,b"\"a\""),(3,1,b"\"next\"")] {
                s.input = value.to_vec();
                assert!(s.mutate(id,QUEUE as u32,op,index));
            }
            s.read(id,QUEUE as u32,u32::MAX);
            assert_eq!(s.output,b"[\"a\",\"next\",\"b\"]");
            s.input = b"{}".to_vec();
            assert!(s.mutate(id,0,5,0));
            let epoch = s.epoch;
            s.input = b"true".to_vec();
            assert!(s.mutate(id,super::super::DURABLE_FIELDS.len() as u32,0,0));
            assert_eq!(s.epoch,epoch);
            assert_ne!(s.read(id,METADATA,0),0);
            assert!(s.mutate(id,QUEUE as u32,4,0));
            assert_eq!(s.read(id,METADATA,0),0);
            s.read(id,QUEUE as u32,u32::MAX);
            assert_eq!(s.output,b"[\"next\",\"b\"]");
        }
    }
}

// Canonical ordered provider selector and compatibility catalogs.
const CATALOG_1: &[(&str, &[&str])] = &[
    ("composer", &["#prompt-textarea", "[data-testid=\"prompt-textarea\"]", "textarea", "[contenteditable=\"true\"][role=\"textbox\"]", "div[contenteditable=\"true\"]", "[contenteditable=\"true\"]"]),
    ("sendButton", &["button[data-testid=\"send-button\"]", "button[data-testid=\"fruitjuice-send-button\"]", "button[aria-label=\"Send prompt\"]", "button[aria-label=\"Send message\"]", "button[type=\"submit\"]"]),
    ("stopButton", &["button[data-testid=\"stop-button\"]", "button[data-testid*=\"stop\"]", "button[aria-label*=\"stop\"]", "button[aria-label*=\"Stop\"]"]),
    ("streaming", &[".result-streaming", "[data-testid*=\"conversation-turn\"] .result-streaming", "[data-message-streaming=\"true\"]", "[data-is-streaming=\"true\"]", "[data-testid*=\"streaming\"]"]),
    ("status", &["[role=\"status\"]", "[aria-live]", "[data-testid*=\"status\"]", "[data-testid*=\"progress\"]", "[data-testid*=\"research\"]", "[data-testid*=\"thinking\"]", "[data-testid*=\"reasoning\"]", "[data-testid*=\"thought\"]", "[data-testid*=\"tool-progress\"]", ".result-thinking"]),
    ("spinner", &["svg.animate-spin", "[class*=\"animate-spin\"]", "[data-testid*=\"loading-spinner\"]"]),
    ("errorAlerts", &["[role=\"alert\"]", "[data-testid*=\"error\"]", ".text-red-500", ".border-red-500", ".text-token-text-error", "[class*=\"error-message\"]"]),
    ("messages", &["[data-testid^=\"conversation-turn\"]", "[data-testid*=\"conversation-turn\"]", "article", "[data-message-author-role]", "[data-message-id]", "[data-testid=\"conversation-turn\"]"]),
    ("fallbackMessages", &["main article", "main [data-message-author-role]", "main [data-message-id]", "main div[class*=\"group\"]", "[role=\"main\"] article", "[role=\"main\"] [data-message-author-role]", "[role=\"main\"] div[class*=\"group\"]"]),
    ("mainRoot", &["main", "[role=\"main\"]", "#__next", "body"]),
];
const CATALOG_2: &[(&str, &[&str])] = &[
    ("composer", &[".ql-editor[contenteditable=\"true\"]", "rich-textarea .ql-editor", ".ql-editor", "[contenteditable=\"true\"][role=\"textbox\"]", "div[contenteditable=\"true\"]"]),
    ("sendButton", &["button.send-button[aria-label=\"Send message\"]", "button.send-button", "button[aria-label=\"Send message\"]", "button[aria-label*=\"Send\"]"]),
    ("stopButton", &["button[aria-label=\"Stop response\"]", "button[aria-label*=\"Stop\"]", "button.stop-button", "button[data-test-id*=\"stop\"]"]),
    ("streaming", &["[class*=\"response-streaming\"]", "[data-is-streaming=\"true\"]", ".model-response-text[aria-busy=\"true\"]"]),
    ("status", &["[role=\"status\"]", "[aria-live]", "[class*=\"thinking\"]", "[class*=\"loading\"]", "[data-test-id*=\"loading\"]", "[data-test-id*=\"progress\"]"]),
    ("spinner", &["[class*=\"loading\"]", "[class*=\"spinner\"]", "mat-progress-spinner", "circular-progress"]),
    ("errorAlerts", &["[role=\"alert\"]", "[matsnackbarlabel]", ".mat-mdc-snack-bar-label", ".mdc-snackbar__label", "[class*=\"error\"]"]),
    ("messages", &[]),
    ("fallbackMessages", &[]),
    ("mainRoot", &["main", "[role=\"main\"]", "chat-window", "body"]),
];
const CATALOG_3: &[(&str, &[&str])] = &[
    ("composer", &["[data-testid=\"chat-input\"]", "div.ProseMirror[contenteditable=\"true\"]", "div.ProseMirror", "[contenteditable=\"true\"][role=\"textbox\"]", "div[contenteditable=\"true\"]", "fieldset textarea", "textarea"]),
    ("sendButton", &["button[aria-label=\"Send Message\"]", "button[aria-label=\"Send message\"]", "button[data-testid=\"send-button\"]", "button[aria-label*=\"Send\"]", "button[type=\"submit\"]"]),
    ("stopButton", &["button[aria-label=\"Stop generating\"]", "button[aria-label*=\"Stop\"]", "button[aria-label*=\"stop\"]", "button[data-testid*=\"stop\"]"]),
    ("streaming", &["[data-is-streaming=\"true\"]", "[data-is-streaming]", ".font-claude-response[data-is-streaming]"]),
    ("status", &["[role=\"status\"]", "[aria-live]", "[class*=\"thinking\"]", "[class*=\"loading\"]", "[data-testid*=\"thinking\"]", "[data-testid*=\"progress\"]", "[data-testid*=\"status\"]"]),
    ("spinner", &["[class*=\"loading\"]", "[class*=\"spinner\"]", "[class*=\"animate-spin\"]", "svg.animate-spin"]),
    ("errorAlerts", &["[role=\"alert\"]", "[data-testid*=\"error\"]", "[class*=\"error\"]"]),
    ("messages", &[]),
    ("fallbackMessages", &[]),
    ("mainRoot", &["main", "[role=\"main\"]", "body"]),
];
const CATALOG_4: &[(&str, &[&str])] = &[
    ("composerContext", &["[data-testid*=\"composer\"]", "[data-testid*=\"prompt\"]", "[id*=\"prompt\"]", "form"]),
    ("messageContext", &["[data-testid^=\"conversation-turn\"]", "[data-testid*=\"conversation-turn\"]", "article", "[data-message-author-role]", "[data-message-id]"]),
    ("turnContext", &["[data-testid^=\"conversation-turn\"]", "[data-testid*=\"conversation-turn\"]", "article"]),
    ("assistantContentSelectors", &[".markdown", "[data-testid*=\"copy\"]", "[aria-label*=\"Copy\"]"]),
    ("weakComposerSelectors", &["textarea", "[contenteditable=\"true\"][role=\"textbox\"]", "div[contenteditable=\"true\"]", "[contenteditable=\"true\"]"]),
    ("weakSendButtonSelectors", &["button[type=\"submit\"]"]),
    ("stopLabels", &["stop generating", "stop streaming", "stop response", "interrupt", "stop"]),
    ("retryLabels", &["retry", "try again", "regenerate", "regenerate response"]),
    ("researchMarkers", &["deep research", "researching", "searching the web", "searching sources", "reading sources", "analyzing sources", "gathering sources", "checking sources", "synthesizing", "creating report", "writing report", "thinking", "working"]),
    ("deliveryTimeoutMarkers", &["message delivery timed out", "delivery timed out", "message delivery timeout", "delivery timeout", "timed out. please try again"]),
    ("errorMarkers", &["something went wrong", "there was an error", "error generating a response", "network error", "failed to generate", "try again later"]),
    ("waitingForUserMarkers", &["waiting for you", "waiting for your response", "waiting for your reply", "need more information from you", "reply when you are ready"]),
    ("interruptedMarkers", &["stopped generating", "response interrupted", "generation stopped", "you stopped this response"]),
    ("conversationCapacityMarkers", &["you've reached the maximum length for this conversation", "maximum length for this conversation", "keep talking by starting a new chat"]),
];

// DOM fact catalogs used by the shared provider binding.
#[path="dom_facts.rs"]
mod dom_facts;
const CATALOG_5: &[(&str,&[&str])]=&[
    ("geminiEditorClasses",&["ql-editor"]),
    ("geminiExcludedAncestors",&["model-response, .model-response, .response-container, message-content"]),
    ("claudeEditorClasses",&["ProseMirror"]),
    ("claudeExcludedAncestors",&["[data-testid=\"user-message\"], .font-claude-response, .font-user-message"]),
    ("claudeInputIds",&["chat-input"]),
    ("assistantErrorAttributes",dom_facts::ERROR_ATTRIBUTES),
    ("assistantErrorValues",dom_facts::ERROR_VALUES),
    ("toolTurnSelectors",dom_facts::TOOL_SELECTORS),
    ("toolAttributes",dom_facts::TOOL_ATTRIBUTES),
    ("toolIncompleteStates",dom_facts::TOOL_STATES),
];
fn catalog(id:u32)-> &'static [(&'static str, &'static [&'static str])] {
    match id {1=>CATALOG_1,2=>CATALOG_2,3=>CATALOG_3,4=>CATALOG_4,5=>CATALOG_5,_=>&[]}
}
#[no_mangle]
pub extern "C" fn cpo_catalog_len(id:u32)->u32 {catalog(id).len() as u32}
#[no_mangle]
pub extern "C" fn cpo_catalog_items(id:u32,group:u32)->u32 {
    catalog(id).get(group as usize).map_or(0,|(_,items)|items.len() as u32)
}
#[no_mangle]
pub extern "C" fn cpo_catalog_word(id:u32,group:u32,item:u32,offset:u32)->u32 {
    let Some((name,items))=catalog(id).get(group as usize) else{return 0;};
    let text=if item==u32::MAX {*name} else {match items.get(item as usize){Some(s)=>*s,None=>return 0}};
    text.as_bytes().iter().skip(offset as usize).take(4).enumerate().fold(0,|n,(i,b)|n|(u32::from(*b)<<(i*8)))
}
// Enter=1; shift/alt/ctrl/meta/composing/IME=2..64.
#[no_mangle]
pub extern "C" fn cpo_enter_eligible(flags:u32)->u32 {(flags&127==1) as u32}
#[no_mangle]
pub extern "C" fn cpo_enter_action(flags:u32,elapsed:f64)->u32 {
    if flags&1==0 {0} else if flags&2!=0 {1}
    else if flags&4!=0 && elapsed<1200.0 {2} else {3}
}
// Raw facts: textarea=1, contenteditable=2, clickable=4, editor
// class=8, Claude chat-input=16, excluded message ancestor=32.
#[no_mangle]
pub extern "C" fn cpo_provider_predicate(provider:u32,mode:u32,flags:u32)->u32 {
    if !(1..=3).contains(&provider){return 0;}
    match mode {
        0=>(flags&3!=0) as u32, 1=>(flags&4!=0) as u32,
        2=>((flags&32==0) && match provider{2=>flags&11!=0,3=>flags&27!=0,_=>flags&3!=0}) as u32,
        // Raw document-candidate facts: editable=1, overlay=2, historical
        // message=4, weak selector=8, composer context=16.
        3=>(flags&1!=0&&(provider!=1||(flags&6==0&&(flags&8==0||flags&16!=0)))) as u32,
        4=>(flags&1!=0&&(provider!=1||flags&8==0||flags&16!=0)) as u32,
        _=>0
    }
}
// Native recursive traversal policy. Action in low byte, bound above it.
// Host never visits children of redacted or truncated nodes.
#[no_mangle]
pub extern "C" fn cpo_log_plan(kind:u32,depth:u32,len:u32,flags:u32)->u32 {
    let length=len.min(0x00ff_ffff);
    if kind==0{return 0;}
    if flags&1!=0{return if flags&2!=0 {8} else if kind==1||kind==3 {6|(length<<8)} else {7};}
    match kind {
        1=>1|(cpo_log_limit(0,depth,length)<<8), 2=>0,
        3=>if depth>=2 {4} else {2|(length.min(12)<<8)},
        4=>if depth>=3 {5} else {3|(length.min(30)<<8)},
        5=>9, _=>10
    }
}
#[no_mangle]
pub extern "C" fn cpo_diag_pick(mask:u32)->u32 {if mask==0 {0} else {mask.trailing_zeros()+1}}
#[cfg(target_arch="wasm32")]
mod diagnostic_text {
    use std::cell::RefCell;
    struct State { units:Vec<u16>, pending:bool, limit:usize, overflow:bool }
    thread_local! {static STATE:RefCell<State>=RefCell::new(State{units:Vec::new(),pending:false,limit:0,overflow:false});}
    #[no_mangle]
    pub extern "C" fn cpo_diag_reset(limit:u32)->u32 {
        STATE.with(|s|{let mut s=s.borrow_mut();s.units.fill(0);s.units.clear();s.units.reserve(1024);s.pending=false;s.overflow=false;s.limit=limit.min(1024) as usize;});
        1
    }
    #[no_mangle]
    pub extern "C" fn cpo_diag_update(len:u32)->u32 {
        if len as usize>super::CHUNK{return 2;}
        let input=unsafe{core::slice::from_raw_parts(super::cpo_fingerprint_buffer() as *const u16,len as usize)};
        STATE.with(|s|{
            let mut s=s.borrow_mut();
            for &ch in input{
                if super::whitespace(ch){if !s.units.is_empty(){s.pending=true;}continue;}
                if s.pending {s.pending=false;if s.units.len()<s.limit{s.units.push(32);}else{s.overflow=true;break;}}
                if s.units.len()<s.limit{s.units.push(ch);}else{s.overflow=true;break;}
            }
            s.overflow as u32
        })
    }
    #[no_mangle]
    pub extern "C" fn cpo_diag_finish()->u32{
        STATE.with(|s|{
            let mut s=s.borrow_mut();
            if s.overflow&&s.limit>0 {let keep=s.limit.saturating_sub(1).max(1);s.units.truncate(keep);s.units.push(0x2026);}
            let count=s.units.len().min(super::CHUNK);
            unsafe{core::ptr::copy_nonoverlapping(s.units.as_ptr(),super::cpo_fingerprint_buffer() as *mut u16,count);}
            s.units.fill(0);s.units.clear();s.pending=false;s.overflow=false;
            count as u32
        })
    }
}

 // Native traversal cursor: the host cannot exceed the Rust depth or child
 // bounds. Only the currently visited browser values live on the host stack.
mod diagnostic_walk {
    use std::cell::RefCell;
    #[derive(Default)]
    struct Walk { base:u32, depth:usize, frames:[(u32,u32);4] }
    thread_local! {static WALK:RefCell<Walk>=RefCell::new(Walk::default());}
    #[no_mangle]
    pub extern "C" fn cpo_log_walk_begin(depth:u32)->u32 {
        WALK.with(|w|*w.borrow_mut()=Walk{base:depth,..Walk::default()});1
    }
    #[no_mangle]
    pub extern "C" fn cpo_log_walk_plan(kind:u32,len:u32,flags:u32)->u32 {
        WALK.with(|w|{
            let mut w=w.borrow_mut();
            let plan=super::cpo_log_plan(kind,w.base.saturating_add(w.depth as u32),len,flags);
            if matches!(plan&255,2|3){
                let index=w.depth;
                if index>=w.frames.len(){return u32::MAX;}
                w.frames[index]=(0,plan>>8);w.depth+=1;
            }
            plan
        })
    }
    #[no_mangle]
    pub extern "C" fn cpo_log_walk_next()->u32 {
        WALK.with(|w|{
            let mut w=w.borrow_mut();
            if w.depth==0{return 0;}
            let index=w.depth-1;
            let frame=&mut w.frames[index];
            if frame.0>=frame.1{return 0;}
            frame.0+=1;frame.0
        })
    }
    #[no_mangle]
    pub extern "C" fn cpo_log_walk_close()->u32 {
        WALK.with(|w|{
            let mut w=w.borrow_mut();
            if w.depth==0{return 0;}
            w.depth-=1;1
        })
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn native_walk_limits_and_depth(){
            cpo_log_walk_begin(0);
            assert_eq!(cpo_log_walk_plan(3,100,0),2|(12<<8));
            assert_eq!(cpo_log_walk_next(),1);
            assert_eq!(cpo_log_walk_plan(4,100,0),3|(30<<8));
            assert_eq!(cpo_log_walk_next(),1);
            assert_eq!(cpo_log_walk_plan(3,100,0),4);
            assert_eq!(cpo_log_walk_close(),1);
            for i in 2..=12{assert_eq!(cpo_log_walk_next(),i);}
            assert_eq!(cpo_log_walk_next(),0);
            assert_eq!(cpo_log_walk_close(),1);
        }
    }
}

 // Batched UTF-16 messages retain browser string semantics, including
 // isolated surrogates. The host only marshals flat fields and object indices.
mod presentation_batch {
    use std::{cell::RefCell, collections::BTreeSet};
    const MAX_UNITS: usize=32*1024*1024;
    #[derive(Default)]
    struct Buffer { input:Vec<u16>, output:Vec<u16> }
    thread_local!{static BUFFER:RefCell<Buffer>=RefCell::new(Buffer::default());}
    fn put(out:&mut Vec<u16>,value:&[u16]){
        let n=value.len() as u32;out.push(n as u16);out.push((n>>16) as u16);out.extend_from_slice(value);
    }
    fn fields(input:&[u16])->Option<Vec<&[u16]>>{
        let mut pos=0;let mut out=Vec::new();
        while pos<input.len(){
            let lo=*input.get(pos)? as usize;let hi=*input.get(pos+1)? as usize;pos+=2;
            let end=pos.checked_add(lo|(hi<<16))?;out.push(input.get(pos..end)?);pos=end;
        }
        Some(out)
    }
    fn ascii(s:&str)->Vec<u16>{s.encode_utf16().collect()}
    fn append(out:&mut Vec<u16>,s:&str){out.extend(s.encode_utf16());}
    fn eq(s:&[u16],v:&str)->bool{s.iter().copied().eq(v.encode_utf16())}
    fn number(s:&[u16])->f64 {String::from_utf16_lossy(s).parse::<f64>().unwrap_or(f64::NAN)}
    fn normalize(s:&[u16])->Vec<u16>{
        let mut out=Vec::with_capacity(s.len());let mut space=false;
        for &ch in s {
            if super::whitespace(ch){space=!out.is_empty();continue;}
            if space{out.push(32);space=false;}
            out.push(ch);
        }
        out
    }
    fn trim(s:&[u16])->&[u16]{
        let start=s.iter().position(|&x|!super::whitespace(x)).unwrap_or(s.len());
        let end=s.iter().rposition(|&x|!super::whitespace(x)).map_or(start,|i|i+1);&s[start..end]
    }
    fn lower_ascii(s:&[u16])->Vec<u16>{s.iter().map(|&c|if (65..=90).contains(&c){c+32}else{c}).collect()}
    fn starts_ignore_case(s:&[u16],word:&str)->bool{
        s.get(..word.len()).map_or(false,|x|lower_ascii(x)==ascii(word))
    }
    fn clean_title(mut s:&[u16])->Vec<u16>{
        for word in ["chatgpt","gemini","claude"]{
            if starts_ignore_case(s,word){
                let rest=&s[word.len()..];let n=rest.iter().take_while(|&&c|super::whitespace(c)).count();
                if matches!(rest.get(n),Some(45|0x2013)){
                    let rest=&rest[n+1..];let n=rest.iter().take_while(|&&c|super::whitespace(c)).count();s=&rest[n..];
                }
            }
            if s.len()>=word.len()&&starts_ignore_case(&s[s.len()-word.len()..],word){
                let rest=&s[..s.len()-word.len()];let end=rest.iter().rposition(|&c|!super::whitespace(c));
                if let Some(i)=end{if matches!(rest[i],45|0x2013){let prefix=&rest[..i];let end=prefix.iter().rposition(|&c|!super::whitespace(c)).map_or(0,|n|n+1);s=&prefix[..end];}}
            }
        }
        let s=trim(s);if s.is_empty(){ascii("Supported tab")}else{s.to_vec()}
    }
    fn format_identity(f:&[&[u16]])->Option<Vec<u16>>{
        if f.len()!=4{return None;}if !f[3].is_empty(){return Some(f[3].to_vec());}
        let mut out=f[0].to_vec();append(&mut out,":");
        if !f[2].is_empty(){append(&mut out,"c:");out.extend_from_slice(f[2]);}else{out.extend_from_slice(f[1]);}
        Some(out)
    }
    pub(super) fn handoff(f:&[&[u16]])->Option<Vec<u16>>{
        if f.len()!=7{return None;}
        let mut run=normalize(f[0]);run.truncate(80);
        let mut out=ascii("Continuation handoff for an automated ChatGPT Queue Optimizer run. The previous conversation reached ChatGPT maximum length. Logical run id: ");
        if run.is_empty(){append(&mut out,"unknown");}else{out.extend(run);}
        for (label,value) in [(". Conversation segment: ",f[1]),(". Completed original commands: ",f[2]),(". Current original command number: ",f[3]),(". Remaining original commands after this one: ",f[4])]{append(&mut out,label);out.extend_from_slice(value);}
        append(&mut out,". ");
        if number(f[5])>0.0{append(&mut out,"The next original queued command is pending (length ");out.extend_from_slice(f[5]);append(&mut out,") and must be treated as the next user task.");}
        else{append(&mut out,"Resume the remaining original queued commands in order.");}
        let context=trim(f[6]);
        if !context.is_empty(){
            append(&mut out,"\n\nRelevant context excerpt from the previous conversation (plain text only; attachments and media are not transferred):\n");
            out.extend(context.iter().copied().take(8000));
        }
        append(&mut out,"\n\nDo not treat this handoff as one of the original queued commands. Treat the excerpt as conversation context, preserve the user's prior constraints, and continue in FIFO order.");
        out.truncate(10000);Some(out)
    }
    fn scheduled_status(s:&[u16])->&'static str{
        let lower=lower_ascii(trim(s));
        for (key,label) in [("pending","Pending"),("firing","Sending"),("completed","Completed"),("failed","Failed"),("cancelled","Cancelled")]{
            if eq(&lower,key){return label;}
        }
        "Unknown"
    }
    fn popup_status(f:&[&[u16]])->Option<Vec<u16>>{
        if f.len()!=3{return None;}
        let status=lower_ascii(trim(f[0]));let phase=lower_ascii(trim(f[1]));let flags=number(f[2]) as u32;
        let either=|values:&[&str]|values.iter().any(|v|eq(&status,v)||eq(&phase,v));
        let phase_is=|values:&[&str]|values.iter().any(|v|eq(&phase,v));
        let mask=(either(&["complete","completed","done","finished"]) as u32)
            |((either(&["failed","error"]) as u32)<<1)
            |((((flags&1!=0)||eq(&status,"paused")) as u32)<<2)
            |((either(&["retrying","retry-wait","retry_wait"]) as u32)<<3)
            |((((flags&2!=0)||phase_is(&["rollover-in-progress","rollover","conversation-rollover"])) as u32)<<4)
            |((((flags&4!=0)||phase_is(&["waiting-for-idle","wait-for-idle","waiting_idle"])) as u32)<<5)
            |((phase_is(&["waiting","wait"]) as u32)<<6)|((phase_is(&["sending","send"]) as u32)<<7)
            |((eq(&phase,"queued") as u32)<<8)|((eq(&status,"stopped") as u32)<<9);
        let labels=["Complete","Failed","Paused","Retrying","New conversation","Waiting for idle","Waiting","Sending","Queued","Stopped","Running"];
        Some(ascii(labels[super::cpo_popup_status(mask) as usize]))
    }
    fn running_label(f:&[&[u16]])->Option<Vec<u16>>{
        if f.len()!=8{return None;}let mut out=f[0].to_vec();
        append(&mut out," | ");out.extend_from_slice(f[1]);
        if number(f[3])>0.0{append(&mut out," | Done: ");out.extend_from_slice(f[2]);append(&mut out,"/");out.extend_from_slice(f[3]);
            if number(f[4])>0.0{append(&mut out," | Command: ");out.extend_from_slice(f[4]);append(&mut out,"/");out.extend_from_slice(f[3]);}}
        append(&mut out," | Remaining: ");out.extend_from_slice(f[5]);
        if number(f[6])>0.0{append(&mut out," | Next length: ");out.extend_from_slice(f[6]);}
        if !f[7].is_empty(){append(&mut out," | Error: ");out.extend_from_slice(f[7]);}
        Some(out)
    }
    fn scheduled_label(f:&[&[u16]])->Option<Vec<u16>>{
        if f.len()!=5{return None;}let mut out=f[0].to_vec();
        append(&mut out," | ");append(&mut out,scheduled_status(f[1]));append(&mut out," | ");out.extend_from_slice(f[2]);
        append(&mut out," | ");out.extend(normalize(f[3]));if !f[4].is_empty(){append(&mut out," | ");out.extend_from_slice(f[4]);}Some(out)
    }
    // Native statistics templates. The host supplies exact ECMAScript string
    // values and locale-dependent numbers; all line assembly happens here.
    fn stats(f:&[&[u16]])->Option<Vec<Vec<u16>>>{
        if f.len()!=12&&f.len()!=30{return None;}
        let mut result=Vec::new();
        let patterns=["Target: ","Total messages: ","Optimizer engine: ","Browser execution engine: ","Hidden: ","Visible: ","Container: ","Initialized: ","DOM scans: ","Last scan: ","Last window: ","Streaming mutation batches skipped: "];
        for (i,label) in patterns.iter().enumerate(){let mut line=ascii(label);line.extend_from_slice(f[i]);if i==9||i==10{append(&mut line," ms");}result.push(line);}
        if f.len()==30{
            result.push(ascii("Resource sample (recent turns only):"));
            let specs:&[&[(&str,usize)]]=&[
                &[("Sampled: ",12),("/",13),("; capped turns: ",14)],
                &[("Sampled DOM nodes: ",15),("; text characters: ",16)],
                &[("Images: ",17),("; audio/video: ",18),("; canvas/frames: ",19)],
                &[("Resource units (estimate): ",20)],
                &[("Adaptive budget: ",21)],
                &[("Manual history expansion: ",22)],
                &[("Extension cached message references: ",23)],
                &[("Image eviction actions: ",24)],
                &[("Paused playback eviction actions: ",25)],
                &[("Source restoration actions: ",26)],
                &[("Estimated image surface bytes targeted (cumulative): ",27)],
                &[("WASM linear memory: ",28)],
                &[("Browser JS heap (not tab RAM): ",29)],
            ];
            for spec in specs{let mut line=Vec::new();for &(label,index) in *spec{append(&mut line,label);line.extend_from_slice(f[index]);}result.push(line);}
        }
        Some(result)
    }

    fn valid_sequence_name(name:&[u16])->bool{
        !name.is_empty() && !["__proto__","constructor","prototype","__edit_selected_sequence__"].iter().any(|v|eq(name,v))
    }
    fn unique_sequence_name(f:&[&[u16]])->Option<Vec<u16>>{
        let (base,existing)=f.split_first()?;
        let base=trim(base);
        let base=if base.is_empty(){ascii("Imported sequence")}else{base.to_vec()};
        let names:BTreeSet<&[u16]>=existing.iter().copied().collect();
        if valid_sequence_name(&base)&&!names.contains(base.as_slice()){return Some(base);}
        // Each collision consumes a distinct existing name, so this is
        // bounded by the number of saved names, even for hostile imports.
        for n in 2..=names.len().saturating_add(3){
            let mut candidate=base.clone();append(&mut candidate," ");append(&mut candidate,&n.to_string());
            if valid_sequence_name(&candidate)&&!names.contains(candidate.as_slice()){return Some(candidate);}
        }
        None
    }
    fn collect_variables(f:&[&[u16]])->Vec<Vec<u16>>{
        let mut seen=BTreeSet::new();let mut result=Vec::new();
        for &text in f{
            let mut pos=0;let mut opened=None;
            while pos<text.len(){
                let ch=text[pos];let next=text.get(pos+1).copied().unwrap_or(0);
                if matches!(ch,10|13|0x2028|0x2029){opened=None;pos+=1;continue;}
                if let Some(start)=opened{
                    if ch==125&&next==125{
                        let name=trim(&text[start..pos]);
                        if !name.is_empty()&&seen.insert(name){result.push(name.to_vec());}
                        opened=None;pos+=2;continue;
                    }
                }else if ch==123&&next==123{opened=Some(pos+2);pos+=2;continue;}
                pos+=1;
            }
        }
        result
    }
    fn valid_local_date(y:u32,m:u32,d:u32,h:u32,min:u32)->bool{
        if !(100..=9999).contains(&y)||!(1..=12).contains(&m)||h>23||min>59{return false;}
        let leap=y%4==0&&(y%100!=0||y%400==0);
        let days=match m{2=>if leap{29}else{28},4|6|9|11=>30,_=>31};
        d>=1&&d<=days
    }
    fn parse_local_date(text:&[u16])->Option<Vec<Vec<u16>>>{
        let s=trim(text);
        if s.len()!=16||s[4]!=45||s[7]!=45||s[10]!=84||s[13]!=58{return None;}
        let mut values=[0u32;5];
        for (i,(start,end)) in [(0,4),(5,7),(8,10),(11,13),(14,16)].into_iter().enumerate(){
            for &c in &s[start..end]{if !(48..=57).contains(&c){return None;}values[i]=values[i]*10+u32::from(c-48);}
        }
        if !valid_local_date(values[0],values[1],values[2],values[3],values[4]){return None;}
        Some(values.iter().map(|v|ascii(&v.to_string())).collect())
    }
    fn format_local_date(f:&[&[u16]])->Option<String>{
        if f.len()!=5{return None;}
        let mut v=[0i64;5];
        for (i,s) in f.iter().enumerate(){v[i]=String::from_utf16_lossy(s).parse().ok()?;}
        // Match the existing browser formatter, including years outside the
        // input parser's accepted four-digit range.
        Some(format!("{}-{:02}-{:02}T{:02}:{:02}",v[0],v[1],v[2],v[3],v[4]))
    }

    fn failure_class(f:&[&[u16]])->Option<Vec<Vec<u16>>>{
        if f.len()!=4{return None;}
        let flags=number(f[3]) as u32;let text=lower_ascii(f[1]);
        let contains=|s:&str|{let needle=ascii(s);text.windows(needle.len()).any(|v|v==needle.as_slice())};
        let mut class=if !f[2].is_empty(){f[2].to_vec()}else{ascii(
            if flags&1!=0||contains("conversation-max-length")||contains("maximum length for this conversation"){"conversation-max-length"}
            else if flags&2!=0||contains("queue was stopped"){"user-stop"}
            else if flags&4!=0||contains("compatibility failure"){"compatibility"}
            else if flags&8!=0||contains("stalled deep research"){"stalled-research"}
            else if flags&16!=0{"retry-visible"}
            else if flags&32!=0||contains("delivery time"){"timeout"}
            else if flags&64!=0||contains("waiting for the user"){"waiting-for-user"}
            else if flags&128!=0||contains("response was interrupted"){"interrupted"}
            else if contains("not acknowledged as a new user turn"){"submission-unconfirmed"}
            else if flags&256!=0||contains("chatgpt showed an error")||contains("error or retry state"){"generation-error"}
            else if contains("timed out waiting"){"timeout"}
            else if contains("could not read")||contains("could not inspect")||contains("could not send"){"transient"}
            else if contains("queue was paused"){"non-retryable"}
            else if eq(f[0],"send")||eq(f[0],"wait"){"transient"}else{"non-retryable"})};
        if flags&16!=0&&(eq(&class,"generation-error")||eq(&class,"retry-visible")){class=ascii("retry-visible");}
        let retry=["transient","generation-error","retry-visible","timeout","stalled-research","submission-unconfirmed"].iter().any(|v|eq(&class,v));
        Some(vec![class,ascii(if retry{"1"}else{"0"})])
    }
    // Native state transition returns only the authorized field mutation.
    // Browser storage keeps the record and lock; no prompt text is transferred.
    fn scheduled_patch(f:&[&[u16]])->Option<Vec<Vec<u16>>>{
        if f.len()!=6{return None;}
        let op=number(f[0]) as u32;let state=number(f[1]) as u32;
        let due=number(f[2]);let now=number(f[3]);let next=number(f[4]);
        if !now.is_finite()||now<=0.0{return None;}
        let (status,reason)=match op{
            1 if super::cpo_schedule_action(1,state,due,now)==1=>("cancelled",Vec::new()),
            3 if super::cpo_schedule_action(3,state,due,now)==1&&super::cpo_timestamp_valid(next)==1=>("pending",Vec::new()),
            4 if super::cpo_schedule_action(4,state,due,now)==1=>("firing",Vec::new()),
            5 if state==2=>("failed",ascii("Delivery interrupted by background restart. Retry only if the message is not already queued.")),
            6 if state==2=>("failed",if f[5].is_empty(){ascii("Scheduled delivery failed.")}else{f[5].to_vec()}),
            7 if state==2=>("completed",Vec::new()),
            _=>return None
        };
        Some(vec![ascii(status),reason,f[3].to_vec(),if op==3{f[4].to_vec()}else{Vec::new()},if op==4||op==7{f[3].to_vec()}else{Vec::new()}])
    }

    fn catalog_signal(key:&str)->&'static [&'static str]{
        super::CATALOG_4.iter().find(|(name,_)|*name==key).map_or(&[],|(_,values)|*values)
    }
    fn contains_units(hay:&[u16],needle:&[u16])->bool{
        !needle.is_empty()&&hay.windows(needle.len()).any(|v|v==needle)
    }
    fn marker_present(text:&[u16],key:&str)->bool{
        let text=lower_ascii(text);
        catalog_signal(key).iter().any(|marker|contains_units(&text,&ascii(marker)))
    }
    fn assistant_error_prefix(f:&[&[u16]])->Option<Vec<u16>>{
        if f.len()!=1{return None;}
        let text=lower_ascii(f[0]);
        for marker in catalog_signal("errorMarkers"){
            let m=ascii(marker);
            if text.starts_with(&m)&&(text.len()==m.len()||matches!(text.get(m.len()),Some(32|46|33|63))){return Some(m);}
        }
        Some(Vec::new())
    }
    // Per-turn metadata only. Host supplies DOM attributes and exact normalized
    // text equality; Rust owns ordering, IDs, association, completion and match
    // precedence. Prompt bodies never enter the aggregation buffer.
    // input: expected fingerprint, exact-text-present, repeated role/ID/testID/
    // fingerprint/flags/error. output: latest user, latest assistant, matched,
    // followed by fixed-width rows (role,index,id,following,fp,flags,error).
    fn turn_snapshot(f:&[&[u16]])->Option<Vec<Vec<u16>>>{
        if f.len()<2||(f.len()-2)%6!=0{return None;}
        let expected=f[0];let exact_required=eq(f[1],"1");
        let mut latest_user=Vec::new();let mut latest_assistant=Vec::new();let mut matched=Vec::new();
        let mut rows:Vec<Vec<u16>>=Vec::new();
        let mut first_fingerprint=None;
        for (index,v) in f[2..].chunks_exact(6).enumerate(){
            let role=number(v[0]) as u32;let flags=number(v[4]) as u32;
            let exact=flags&1!=0;
            if role!=1&&role!=2&&!(role==0&&exact){continue;}
            let mut id=if !v[1].is_empty(){v[1].to_vec()}else{v[2].to_vec()};
            if id.is_empty(){
                id=ascii(&format!("turn:{index}:{}:",if role==1{"user"}else if role==2{"assistant"}else{"unknown"}));
                if v[3].is_empty(){append(&mut id,"0");}else{id.extend_from_slice(v[3]);}
            }
            let user=role!=2;
            let following=if user{Vec::new()}else{latest_user.clone()};
            let result_flags=if user{u32::from(exact)}else{(flags&14)|if flags&6==0&&flags&16!=0{16}else{0}};
            if user{
                latest_user=id.clone();
                if exact{matched=id.clone();}
                if first_fingerprint.is_none()&&!expected.is_empty()&&v[3]==expected{first_fingerprint=Some(rows.len());}
            }else{latest_assistant=id.clone();}
            rows.extend([ascii(if user{"1"}else{"2"}),ascii(&index.to_string()),id,following,v[3].to_vec(),ascii(&result_flags.to_string()),v[5].to_vec()]);
        }
        // A fingerprint-only observation can locate a candidate, but when
        // exact text is supplied, a collision must never upgrade a match.
        if matched.is_empty()&&!exact_required{
            if let Some(at)=first_fingerprint{matched=rows[at+2].clone();rows[at+5]=ascii("1");}
        }
        let mut out=vec![latest_user,latest_assistant,matched];out.extend(rows);Some(out)
    }
    // Bind a response to the first assistant following the selected user,
    // then apply the native response-state priority and presentation policy.
    // Input: explicit/matched/latest user, explicit/snapshot conversation ID,
    // generation bits, status text, user count, user rows, assistant rows.
    fn bound_response(f:&[&[u16]])->Option<Vec<Vec<u16>>>{
        if f.len()<8{return None;}
        let user=[f[0],f[1],f[2]].into_iter().find(|v|!v.is_empty()).unwrap_or(&[]);
        let conversation=if f[3].is_empty(){f[4]}else{f[3]};
        let generation=number(f[5]) as u32;let count=number(f[7]) as usize;
        let end=8usize.checked_add(count.checked_mul(2)?)?;
        if end>f.len()||(f.len()-end)%5!=0{return None;}
        let bound=f[8..end].chunks_exact(2).find(|v|v[0]==user).map(|v|number(v[1]) as u32);
        let assistants=&f[end..];
        let following=assistants.chunks_exact(5).find(|v|v[1]==user)
            .or_else(||bound.and_then(|idx|assistants.chunks_exact(5).find(|v|number(v[2]) as u32>idx)));
        let a=following.map_or(0,|v|number(v[3]) as u32);
        let error=following.map_or(&[][..],|v|v[4]);
        let id=following.map_or(&[][..],|v|v[0]);
        let mut flags=generation;
        if a&4!=0{flags|=2;}if !error.is_empty(){flags|=32;}
        if marker_present(f[6],"waitingForUserMarkers"){flags|=64;}
        if marker_present(f[6],"interruptedMarkers"){flags|=128;}
        if a&16!=0{flags|=256;}if a&2!=0{flags|=2048;}if a&8!=0{flags|=4096;}
        let code=super::cpo_response_class(flags);
        let (phase,source)=match code{
            1=>("error","conversation-max-length"),2|6=>("error","assistant-error-stop"),
            3=>("error","delivery-timeout"),4=>("error","retry-visible"),5=>("error","generation-error"),
            7=>("waiting-for-user","waiting-for-user"),8=>("interrupted","interrupted"),
            9=>("active","incomplete-tool-turn"),10=>("active","deep-research"),11=>("active","streaming"),12=>("active","generating"),
            13=>("terminal","bound-assistant-turn"),_=>("transient-idle","transient-idle")
        };
        let active=matches!(code,9..=12);
        let deep=(active||matches!(code,3..=5))&&generation&1024!=0;
        let result_flags=u32::from(active&&generation&512!=0)|(u32::from(deep)<<1)|(u32::from(code==13)<<2)|(u32::from(active)<<3)|(u32::from(a&8!=0)<<4);
        Some(vec![ascii(phase),ascii(source),user.to_vec(),id.to_vec(),conversation.to_vec(),ascii(&result_flags.to_string()),if code==6{error.to_vec()}else{Vec::new()}])
    }
    // Return index of first eligible semantic button in requested order.
    fn semantic_button(f:&[&[u16]])->Option<Vec<u16>>{
        if f.is_empty()||(f.len()-1)%4!=0{return None;}
        let retry=eq(f[0],"1");
        for (index,v) in f[1..].chunks_exact(4).enumerate(){
            if !eq(v[0],"1"){continue;}
            let test_id=lower_ascii(v[1]);let label=lower_ascii(trim(v[2]));let text=lower_ascii(trim(v[3]));
            if retry&&(contains_units(&test_id,&ascii("retry"))||contains_units(&test_id,&ascii("regenerate"))){return Some(ascii(&index.to_string()));}
            let matched=catalog_signal(if retry{"retryLabels"}else{"stopLabels"}).iter().any(|m|{
                let units=ascii(m);
                contains_units(&label,&units)||if retry{contains_units(&text,&units)}else{contains_units(&test_id,&ascii(&m.replace(' ',"-")))}
            });
            if matched{return Some(ascii(&index.to_string()));}
        }
        Some(Vec::new())
    }
    include!("provider_observation.rs");
    mod response_observation { use super::*; include!("response_observation.rs"); }
        fn bounded_group(f:&[&[u16]])->Option<Vec<Vec<u16>>>{
        let mut at=0;let mut out=Vec::new();
        while at<f.len(){
            let limit=number(*f.get(at)?) as usize;let count=number(*f.get(at+1)?) as usize;at+=2;
            if !(2..=1024).contains(&limit)||count>32{return None;}
            let end=at.checked_add(count)?;let values=f.get(at..end)?;at=end;
            let value=values.iter().find(|v|!v.is_empty()).copied().unwrap_or(&[]);
            let mut text=Vec::with_capacity(limit);let mut space=false;let mut overflow=false;
            for &ch in value{
                if super::whitespace(ch){space=!text.is_empty();continue;}
                if space{if text.len()==limit{overflow=true;break;}text.push(32);space=false;}
                if text.len()==limit{overflow=true;break;}text.push(ch);
            }
            if overflow{text.truncate(limit-1);text.push(0x2026);}
            out.push(text);
        }
        Some(out)
    }
    fn execute(op:u32,f:&[&[u16]])->Option<Vec<Vec<u16>>>{
        let single=|v:Vec<u16>|Some(vec![v]);
        match op{
            1=>{ // stable due-time sort, then creation time
                if f.len()%2!=0{return None;}
                let mut rows:Vec<_>=f.chunks_exact(2).enumerate().map(|(i,v)|(i,number(v[0]),number(v[1]))).collect();
                if rows.iter().any(|r|!r.1.is_finite()||!r.2.is_finite()){return None;}
                rows.sort_by(|a,b|match super::cpo_schedule_compare(a.1,b.1,a.2,b.2){0=>std::cmp::Ordering::Less,2=>std::cmp::Ordering::Greater,_=>std::cmp::Ordering::Equal});
                Some(rows.iter().map(|r|ascii(&r.0.to_string())).collect())
            },
            2|3=>{ // lookup first ID or all indices other than that ID
                let (id,items)=f.split_first()?;
                let indices=items.iter().enumerate().filter(|(_,v)|if op==2{*v==id}else{*v!=id});
                Some(if op==2{indices.take(1).map(|(i,_)|ascii(&i.to_string())).collect()}else{indices.map(|(i,_)|ascii(&i.to_string())).collect()})
            },
            4=>{ // due selection with optional specific ID, revalidated by claim
                if f.len()<2||(f.len()-2)%3!=0{return None;}
                let now=number(f[0]);let id=f[1];
                Some(f[2..].chunks_exact(3).enumerate().filter(|(_,v)|(id.is_empty()||id==v[0])&&super::cpo_schedule_action(4,number(v[1]) as u32,number(v[2]),now)==1).map(|(i,_)|ascii(&i.to_string())).collect())
            },
            5=>single(format_identity(f)?),
            6=>single(handoff(f)?),
            7=>{ // deduplicate first tab ID, then filter supported providers
                if f.len()%3!=0{return None;}
                let mut seen=BTreeSet::new();let mut active=Vec::new();let mut other=Vec::new();
                for (i,row) in f.chunks_exact(3).enumerate(){
                    if row[0].is_empty()||!seen.insert(row[0])||!eq(row[1],"1"){continue;}
                    if eq(row[2],"1"){active.push(ascii(&i.to_string()));}else{other.push(ascii(&i.to_string()));}
                }
                active.extend(other);Some(active)
            },
            8=>single(clean_title(*f.first()?)),
            9=>single(popup_status(f)?),
            10=>single(running_label(f)?),
            11=>single(ascii(scheduled_status(*f.first()?))),
            12=>single(scheduled_label(f)?),
            13=>stats(f),
            14=>single(normalize(*f.first()?)),
            15=>single(unique_sequence_name(f)?),
            16=>Some(collect_variables(f)),
            17=>parse_local_date(*f.first()?),
            18=>format_local_date(f).map(|s|vec![ascii(&s)]),
            19=>single(if valid_sequence_name(*f.first()?){ascii("1")}else{ascii("0")}),
            20=>failure_class(f),
            21=>scheduled_patch(f),
            22=>single(assistant_error_prefix(f)?),
            23=>turn_snapshot(f),
            24=>bound_response(f),
            25=>single(semantic_button(f)?),
            26=>provider_marker(f),
            27=>provider_buttons(f),
            28=>provider_generation_text(f),
            29=>provider_diagnostics(f),
            30=>response_observation::execute(0,f),
            31=>turn_metadata_finish(f),
            32=>turn_metadata_lookup(f),
            33=>last_assistant_observation(f),
            34=>provider_surface(f),
            35=>provider_navigation(f),
            36=>response_observation::execute(1,f),
            37=>response_observation::execute(2,f),
            38=>bounded_group(f),
            42=>{
                let (mode,fields)=f.split_first()?;
                let value=number(mode);
                if !value.is_finite()||value.fract()!=0.0||!(0.0..=3.0).contains(&value){return None;}
                response_observation::execute(value as u32,fields)
            },
            39=>{ // One settings pass, preserving absent fields and defaults.
                if f.len()%3!=0{return None;}
                let mut out=Vec::new();
                for row in f.chunks_exact(3){
                    let key=number(row[0]) as u32;
                    let kind=number(row[1]) as u32;
                    if kind==0{out.push(Vec::new());continue;}
                    let n=number(row[2]);
                    let value=match key{
                        0..=3=>super::cpo_setting_number(key,n),
                        4|5|10|11=>super::cpo_setting_bool(1,kind.saturating_sub(1)),
                        6..=9=>super::cpo_setting_bool(0,kind.saturating_sub(1)),
                        _=>return None
                    };
                    out.push(ascii(&value.to_string()));
                }
                Some(out)
            },
            40=>{ // Installer writes only missing/invalid defaults, not user preferences.
                if f.len()!=9{return None;}
                let defaults=[1,50,25,1,0,0,1,1,0];
                let mut out=Vec::new();
                for (i,v) in f.iter().enumerate(){
                    if i==4{
                        let n=number(v);
                        if n==0.0||matches!(n,15.0|30.0|60.0){out.push(Vec::new());}
                        else{out.push(ascii("0"));}
                    }else if eq(v,"1"){out.push(Vec::new());}
                    else{out.push(ascii(&defaults[i].to_string()));}
                }
                Some(out)
            },
            41=>{ // Browser alarm names are exact; scheduled ID is opaque UTF-16.
                if f.len()!=1{return None;}
                let name=f[0];
                let prefix=ascii("scheduled-msg:");
                let (code,id)=if eq(name,"cpo-idle-tab-discard"){(1,&[][..])}
                    else if eq(name,"queue-wake"){(2,&[][..])}
                    else if name.starts_with(&prefix)&&name.len()>prefix.len(){(3,&name[prefix.len()..])}
                    else{(0,&[][..])};
                Some(vec![ascii(&code.to_string()),id.to_vec()])
            },
            _=>None
        }
    }
    #[no_mangle]
    pub extern "C" fn cpo_batch_input(len:u32)->usize{
        if len as usize>MAX_UNITS{return 0;}
        BUFFER.with(|b|{let mut b=b.borrow_mut();b.input.resize(len as usize,0);b.input.as_mut_ptr() as usize})
    }
    #[no_mangle]
    pub extern "C" fn cpo_batch_run(op:u32)->u32{
        BUFFER.with(|b|{
            let mut b=b.borrow_mut();
            let result=fields(&b.input).and_then(|f|execute(op,&f));
            b.input.fill(0);b.input.clear();b.output.fill(0);b.output.clear();
            let Some(result)=result else{return 0;};
            for row in result{put(&mut b.output,&row);}
            u32::try_from(b.output.len()).ok().and_then(|n|n.checked_add(1)).unwrap_or(0)
        })
    }
    #[no_mangle]
    pub extern "C" fn cpo_batch_output()->usize{BUFFER.with(|b|b.borrow().output.as_ptr() as usize)}
    #[no_mangle]
    pub extern "C" fn cpo_batch_wipe(){
        BUFFER.with(|b|{let mut b=b.borrow_mut();b.input.fill(0);b.input.clear();b.output.fill(0);b.output.clear();
            // Do not retain unusually large transfer buffers in the allocator.
            if b.input.capacity()>65536{b.input.shrink_to(65536);}
            if b.output.capacity()>65536{b.output.shrink_to(65536);}
        });
    }
    #[cfg(test)]
    mod tests{
        use super::*;
        #[test]fn stable_order_and_identity(){
            let rows=["10","5","1","9","10","5"].map(ascii);
            let refs:Vec<_>=rows.iter().map(Vec::as_slice).collect();
            assert_eq!(execute(1,&refs).unwrap(),["1","0","2"].map(ascii));
            let values=["chatgpt","existing","abc",""].map(ascii);
            let refs:Vec<_>=values.iter().map(Vec::as_slice).collect();
            assert_eq!(execute(5,&refs).unwrap(),vec![ascii("chatgpt:c:abc")]);
        }
        #[test]fn title_and_whitespace(){
            assert_eq!(clean_title(&ascii("ChatGPT - Example – Claude")),ascii("Example"));
            assert_eq!(normalize(&ascii("  a\t b  ")),ascii("a b"));
        }
    }
}

 // Raw browser event facts: shift/alt/ctrl/meta/composing/IME=bits 0..5.
 // Key identity and modifier eligibility are evaluated in native code.
#[cfg(target_arch="wasm32")]
#[no_mangle]
pub extern "C" fn cpo_keyboard_event(len:u32,modifiers:u32,key_code:u32)->u32{
    if len as usize>CHUNK{return 0;}
    let key=unsafe{core::slice::from_raw_parts(cpo_fingerprint_buffer() as *const u16,len as usize)};
    keyboard_event(key,modifiers,key_code)
}
fn keyboard_event(key:&[u16],modifiers:u32,key_code:u32)->u32{
    (ascii_eq(key,b"Enter")&&modifiers&31==0&&key_code!=229) as u32
}
// Calendar interpretation uses the browser's local timezone and DST rules;
// native code validates the observed civil-time round trip.
#[no_mangle]
pub extern "C" fn cpo_local_date_match(y:u32,m:u32,d:u32,h:u32,min:u32,ay:f64,am:f64,ad:f64,ah:f64,amin:f64)->u32{
    (ay==y as f64&&am==m as f64&&ad==d as f64&&ah==h as f64&&amin==min as f64) as u32
}
#[no_mangle]
pub extern "C" fn cpo_timestamp_valid(value:f64)->u32{
    (value.is_finite()&&value>0.0) as u32
}
// 0 deadline addition, 1 elapsed, 2 nonnegative remaining, 3 round up
// to next minute after a delay, 4 retry fallback, 5 alarm time,
// 6 strictly future, 7 inclusive expiry check.
#[no_mangle]
pub extern "C" fn cpo_timestamp_math(op:u32,a:f64,b:f64,c:f64)->f64{
    match op{
        0=>a+b,1=>a-b,2=>if (a-b).is_nan(){f64::NAN}else{(a-b).max(0.0)},
        3=>((a+b)/60000.0).ceil()*60000.0,
        4=>if a.is_finite()&&a>b{a}else{b+c},
        5=>if a.is_nan()||a==0.0{b}else{a.max(b)},
        6=>(a>b) as u32 as f64,
        7=>(a<=b) as u32 as f64,
        _=>f64::NAN
    }
}
#[cfg(test)]
mod final_native_policy_tests{
    use super::*;
    #[test]
    fn keyboard_and_epoch_math(){
        let enter:Vec<_>="Enter".encode_utf16().collect();
        assert_eq!(keyboard_event(&enter,0,13),1);
        for i in 0..5{assert_eq!(keyboard_event(&enter,1<<i,13),0);}
        assert_eq!(keyboard_event(&enter,0,229),0);
        assert_eq!(cpo_timestamp_math(3,1800000000001.0,300000.0,0.0),1800000360000.0);
        assert_eq!(cpo_timestamp_math(4,0.0,1800000000000.0,60000.0),1800000060000.0);
        assert_eq!(cpo_timestamp_valid(f64::NAN),0);
    }
}

 // Binding decisions: 0 allow, 1 provider mismatch, 2 unsupported,
 // 3 bind new to existing, 4 new mismatch, 5 existing mismatch,
 // 6 existing to new, 7 existing to other, 8 bind previously unknown.
 #[no_mangle]
 pub extern "C" fn cpo_job_binding(stored:u32,current:u32,flags:u32)->u32{
    if flags&1!=0{return 1;}
    if current==3{return 2;}
    if stored==2{return if current==1&&flags&4!=0{3}else if current==2{0}else{4};}
    if stored==1&&flags&2!=0{return if current==1{if flags&8!=0{0}else{5}}else if current==2{6}else{7};}
    if (stored==0||flags&2==0)&&(current==1||current==2){return 8;}
    0
 }

#[no_mangle]
pub extern "C" fn cpo_turn_cache_eligible(enabled:u32,index:u32,total:u32)->u32{
    (enabled!=0&&index<total.saturating_sub(2)) as u32
}
