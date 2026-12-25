//! What an agent's own program writes into a conversation as if the person had said it.

use crate::truncate_clean;

/// The one line a harness notice reads as, when a "user" message is wholly one (or several) of the blocks the
/// agent's harness injects into the transcript as user turns: `<task-notification>` (a background task ended) or
/// `<system-reminder>`. `None` for anything else, so a person's own prompt is never touched, even one that
/// quotes such a tag. A session's preview holds only the first letters of one: that still reads as a notice.
pub fn harness_notice(text: &str) -> Option<String> {
    const TAGS: [&str; 2] = ["task-notification", "system-reminder"];
    let t = text.trim();
    let tag = TAGS.iter().find(|tag| t.starts_with(&format!("<{tag}>")))?;
    // Every block must be a harness block, back to back with only whitespace between.
    let cut = t.ends_with('…') && !t.contains(&format!("</{tag}>"));
    let mut rest = if cut { "" } else { t };
    while !rest.is_empty() {
        let tag = TAGS.iter().find(|tag| rest.starts_with(&format!("<{tag}>")))?;
        let close = format!("</{tag}>");
        let end = rest.find(&close)? + close.len();
        rest = rest[end..].trim_start();
    }
    let inner = |name: &str| -> Option<String> {
        let (open, close) = (format!("<{name}>"), format!("</{name}>"));
        let a = t.find(&open)? + open.len();
        let b = a + t[a..].find(&close)?;
        let v = t[a..b].split_whitespace().collect::<Vec<_>>().join(" ");
        (!v.is_empty()).then_some(v)
    };
    let line = if *tag == "task-notification" {
        let what = inner("summary").or_else(|| inner("description")).or_else(|| inner("task-id").filter(|_| !cut)).unwrap_or_else(|| "background task".into());
        let what = what.strip_prefix("Agent ").map(str::to_string).unwrap_or(what);
        match inner("status") {
            Some(status) => format!("Task finished: {what} · {status}"),
            None => format!("Task finished: {what}"),
        }
    } else {
        let body = t.trim_start_matches("<system-reminder>");
        let body = body.split("</system-reminder>").next().unwrap_or("");
        let first = body.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("reminder");
        format!("System reminder: {first}")
    };
    Some(truncate_clean(&line, 160))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_harness_notice_reads_as_one_line_and_a_real_prompt_is_left_alone() {
        let note = "<task-notification>\n<task-id>bq1x</task-id>\n<status>completed</status>\n<summary>Claude-plan quota report and pick rule</summary>\n<usage>total_tokens: 41230</usage>\n<output-file>C:\\Temp\\out.txt</output-file>\n</task-notification>";
        assert_eq!(harness_notice(note).as_deref(), Some("Task finished: Claude-plan quota report and pick rule · completed"));
        let reminder = "<system-reminder>\nThe task tools haven't been used recently.\nMore text.\n</system-reminder>";
        assert_eq!(harness_notice(reminder).as_deref(), Some("System reminder: The task tools haven't been used recently."));
        assert!(harness_notice(&format!("{note}\n\n{reminder}")).is_some(), "back-to-back blocks are one notice");
        assert_eq!(harness_notice("Fix the build please"), None);
        assert_eq!(harness_notice(&format!("Why did this arrive?\n{note}")), None, "a prompt quoting a notice is a prompt");
        assert_eq!(harness_notice(&format!("{note}\nand then do X")), None, "a notice followed by words is a prompt");
        assert_eq!(harness_notice("<task-notification><status>failed</status>"), None, "unclosed: not a notice");
        let preview = truncate_clean(note, 90);
        assert_eq!(harness_notice(&preview).as_deref(), Some("Task finished: background task · completed"), "{preview}");
    }
}
