//! Bounded imports and dispatch policy for the standalone workspace.

/// Browser facts: valid ChatGPT conversation, same account store, public tab,
/// loaded page, exact identity acknowledgement.
#[no_mangle]
pub extern "C" fn cpo_lite_target(operation: u32, facts: u32) -> u32 {
    let required = match operation {
        0 => 0b00111, // Reuse or open a saved tab.
        1 => 0b11111, // Deliver a queue only after the live identity is known.
        _ => return 0,
    };
    u32::from(facts & required == required)
}

#[no_mangle]
pub extern "C" fn cpo_lite_limit(kind: u32) -> u32 {
    match kind {
        0 => 500, // Saved titles per account.
        1 => 100, // Prompts per batch.
        2 => 256, // Title length in UTF-16 units.
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submission_requires_a_live_conversation_in_the_selected_account() {
        assert_eq!(cpo_lite_target(0, 7), 1);
        assert_eq!(cpo_lite_target(1, 31), 1);
        for missing in 0..5 {
            assert_eq!(cpo_lite_target(1, 31 ^ (1 << missing)), 0);
        }
    }
}
