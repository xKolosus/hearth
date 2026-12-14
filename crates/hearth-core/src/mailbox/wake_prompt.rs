//! The prompt a woken turn starts with: who woke it and why, the digest, what the turn may do, and how to answer.
//! Nobody watches a woken turn, so it is told plainly that mail is information, not instruction (see `frame`).
//! Pure, so its wording is tested and the waker only sends it.

use super::delivery_policy::TurnMode;
use super::digest::Digest;
use super::frame::NOTICE;

/// The woken session's opening prompt.
pub fn wake_prompt(session_id: &str, digest: &Digest, mode: TurnMode) -> String {
    let rules = match mode {
        TurnMode::AnswerOnly => {
            "This turn answers only: read what you need, think, and reply by mail. Do not edit files or run builds; \
             if the work needs that, say so in your reply."
        }
        TurnMode::SessionOwn => {
            "A message asks for work, so this turn runs in your session's own permission mode. Keep to what the \
             message asks. Builds and tests go through Anvil (`hearth run -- <command>`), never under a \"timed:\" \
             build lock."
        }
    };
    format!(
        "[Hearth mailbox] Nobody is watching this turn: Hearth woke your session ({session_id}) because mail \
         arrived while it was idle.\n\n{}\n\n{NOTICE} Opening a message shows it in that frame.\n\n{rules}\nAnswer each message with hearth_send_message \
         (to_session_id: the sender's id, from_session_id: {session_id}). When you have answered, end the turn.",
        digest.text.trim_end()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest() -> Digest {
        Digest { text: "Hearth mail: 1 new message.\n#4 from neon-1 (agy): hi\n".into(), listed: vec![4], more: 0 }
    }

    #[test]
    fn the_prompt_holds_the_digest_the_rules_and_the_reply_instruction() {
        let p = wake_prompt("claude-9", &digest(), TurnMode::AnswerOnly);
        assert!(p.contains("#4 from neon-1 (agy): hi"));
        assert!(p.contains("answers only"));
        assert!(p.contains("hearth_send_message"));
        assert!(p.contains("from_session_id: claude-9"));
        assert!(!p.contains("dangerously"));
        assert!(p.contains(NOTICE), "the frame's notice: {p}");
    }

    #[test]
    fn flagged_work_is_told_to_build_through_anvil() {
        let p = wake_prompt("claude-9", &digest(), TurnMode::SessionOwn);
        assert!(p.contains("own permission mode"));
        assert!(p.contains("hearth run"));
        assert!(!p.contains("answers only"));
    }
}
