//! What an agent is doing (working, idle or waiting, and a few words), as it says itself in an
//! option of its tmux session; and the hooks with which Claude Code says it.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// The option an agent sets on its session: `<working|idle|waiting> <a few words>`
pub const OPTION: &str = "@ntwk-activity";
/// The option the runner sets on a session it gave hooks, so it can tell they're silent
pub const HOOKED: &str = "@ntwk-hooked";
/// What ntwk-agents-podman sets on a session: that its container is made and the agent starting in
/// it, and why it ended, if the status doesn't say
pub const UP: &str = "@ntwk-up";
pub const WHY: &str = "@ntwk-why";
/// The most of its words that are published, in characters
const MAX_NOTE: usize = 200;
/// How long, in seconds, hooks may be silent from the start before that's news
const SILENT: u64 = 15;

/// What the option says: the activity and its note, on one line and shortened; none if it
/// isn't one of the three
pub fn read(said: &str) -> Option<(String, String)> {
    let words: Vec<&str> = said.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect();
    let (is, note) = words.split_first()?;
    if !["working", "idle", "waiting"].contains(is) {
        return None;
    }
    let note = note.join(" ");
    let short = match note.char_indices().nth(MAX_NOTE) {
        Some(_) => {
            let cut: String = note.chars().take(MAX_NOTE - 1).collect();
            format!("{}…", cut.trim_end())
        }
        None => note,
    };
    Some((is.to_string(), short))
}

/// An agent with hooks that has said nothing, from `<now> <its session's start> <HOOKED>`: Claude
/// Code runs no hooks until its folder is trusted, so after a while it's likely asking that
pub fn unheard(times: &str) -> Option<(String, String)> {
    let mut words = times.split_whitespace();
    let (now, since) = (words.next()?.parse::<u64>().ok()?, words.next()?.parse::<u64>().ok()?);
    (words.next() == Some("yes") && now.saturating_sub(since) >= SILENT)
        .then(|| ("waiting".to_string(), "it hasn't started: it may be asking whether you trust its folder".to_string()))
}

/// A hook's command: say `is`, with a string from the hook's input (JSON on one line) as its
/// words, or with none. sed and cut, as there may be no jq:
/// - what follows `"key":"` (inside a string its quotes would be escaped, so this is the key),
///   and of that enough for a note, up to the quote that ends it, unescaped
/// - the space at the end keeps tmux from reading a last `;` as the end of its command
/// - it says nothing and never fails: Claude Code would take either as an answer
/// - in a container it's a file, whole or not there, which ntwk-agents-podman passes on: there's no
///   way from there to the host's tmux
fn say(is: &str, key: Option<&str>, contained: bool) -> String {
    let words = match key {
        Some(key) => format!(
            r#"$(export LC_ALL=C; sed -n 's/.*"{key}": *"//p' | cut -b1-1200 | sed -E 's/^(([^"\\]|\\.)*).*/\1/; s/\\u[0-9a-f]{{4}}|\\[nrtbf]/ /g; s/\\(.)/\1/g') "#
        ),
        None => String::new(),
    };
    if contained {
        return format!(r#"f=~/.ntwk-activity; printf '%s\n' "{is} {words}" 2>/dev/null >$f.$$ && mv $f.$$ $f 2>/dev/null || :"#);
    }
    format!(r#"tmux set-option -t "$TMUX_PANE" {OPTION} "{is} {words}" >/dev/null 2>&1 || :"#)
}

fn json(x: &str) -> String {
    format!("\"{}\"", x.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Claude Code's settings (for --settings, beside the user's own) with hooks that say what it's
/// doing. A permission it was given has no hook: it's `waiting` until that batch of tools is done
pub fn claude_settings(contained: bool) -> String {
    let say = |is, key| say(is, key, contained);
    let working = say("working", None);
    let hooks: [(&str, &str, String); 10] = [
        // not compact: that can be in the middle of a turn
        ("SessionStart", "startup|resume|clear|fork", say("idle", None)),
        ("UserPromptSubmit", "", working.clone()),
        ("PreToolUse", "^(?!AskUserQuestion$|ExitPlanMode$)", working.clone()),
        // the tools that ask you something themselves
        ("PreToolUse", "AskUserQuestion", say("waiting", Some("question"))),
        ("PreToolUse", "ExitPlanMode", say("waiting a plan to approve", None)),
        ("PostToolBatch", "", working),
        // not idle_prompt: it's idle already
        ("Notification", "permission_prompt|elicitation_dialog|elicitation_url_dialog", say("waiting", Some("message"))),
        ("Stop", "", say("idle", Some("last_assistant_message"))),
        ("StopFailure", "", say("idle", Some("last_assistant_message"))),
        ("Interrupt", "", say("idle interrupted", None)),
    ];
    let mut events: Vec<(&str, Vec<String>)> = Vec::new();
    for (event, matcher, command) in hooks {
        let matcher = if matcher.is_empty() { String::new() } else { format!("\"matcher\":{},", json(matcher)) };
        let hook = format!("{{{matcher}\"hooks\":[{{\"type\":\"command\",\"command\":{}}}]}}", json(&command));
        match events.iter_mut().find(|(e, _)| *e == event) {
            Some((_, hs)) => hs.push(hook),
            None => events.push((event, [hook].into())),
        }
    }
    let events: Vec<String> = events.iter().map(|(e, hs)| format!("\"{e}\":[{}]", hs.join(","))).collect();
    format!("{{\"hooks\":{{{}}}}}", events.join(","))
}
