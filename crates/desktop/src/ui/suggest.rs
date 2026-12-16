//! The slash commands the chat's input offers while one is being typed.

/// A command, and what it does.
pub type Command = (&'static str, &'static str);

/// Most that are shown at once.
pub const MAX: usize = 6;

/// Every command worth offering, the everyday ones first.
pub const COMMANDS: &[Command] = &[
    ("/task", "add a task"),
    ("/tasks", "your tasks"),
    ("/agenda", "what's due today and next"),
    ("/remind", "remind me: 10m tea, 3pm call Sam"),
    ("/focus", "a timed stretch of focused work"),
    ("/wardrobe", "dress up"),
    ("/make", "make a character from a picture of your pet"),
    ("/new", "start a fresh chat"),
    ("/setup", "the getting-started walkthrough"),
    ("/done", "finish a task"),
    ("/start", "start on a task"),
    ("/block", "mark a task blocked"),
    ("/due", "set a task's due date"),
    ("/edit", "rename a task"),
    ("/cancel", "cancel a task"),
    ("/reopen", "reopen a task"),
    ("/inbox", "quick notes to sort"),
    ("/triage", "sort an inbox note"),
    ("/journal", "write in the journal"),
    ("/log", "read the journal"),
    ("/report", "draft a report of the week"),
    ("/search", "search everything"),
    ("/remember", "keep a fact"),
    ("/memories", "what I remember"),
    ("/pin", "keep a memory in view"),
    ("/forget", "drop a memory"),
    ("/time", "track time"),
    ("/stop", "stop the time tracker"),
    ("/ws", "switch workspace"),
    ("/undo", "undo my last change"),
    ("/job", "schedule something"),
    ("/jobs", "scheduled jobs"),
    ("/script", "add or run a script"),
    ("/scripts", "your scripts"),
    ("/watch", "tell me when a program or GitHub run finishes"),
    ("/get", "save a file from the web"),
    ("/reach", "what the model can open"),
    ("/notes", "what needs you, and the notes folder"),
    ("/update", "look for a new Little Guy"),
    ("/meetings", "today's meetings from your calendar"),
    ("/digest", "wrap up the day"),
    ("/clip", "use what's on the clipboard"),
    ("/screen", "a picture of your last window, to ask about"),
    ("/detach", "don't send the dropped file or picture"),
    ("/wear", "put something on"),
    ("/unwear", "take something off"),
    ("/outfit", "save or wear a whole outfit"),
    ("/surprise", "a random outfit"),
    ("/xp", "level and streak"),
    ("/quests", "today's three quests"),
    ("/achievements", "what's earned"),
    ("/context", "how full my memory is"),
    ("/compact", "fold older messages into a summary now"),
    ("/text", "bigger or smaller text"),
    ("/treat", "give a treat"),
    ("/dance", "dance!"),
    ("/pick", "choose for me: pizza, tacos"),
    ("/roll", "roll dice: 2d6"),
    ("/flip", "flip a coin"),
    ("/8ball", "ask the magic 8-ball"),
    ("/help", "every command"),
];

/// What to offer for `text`, the input so far: the commands that start with
/// it. Nothing once it is a whole command or has gone past one.
pub fn matches(text: &str) -> Vec<Command> {
    if !text.starts_with('/') || text.contains(char::is_whitespace) {
        return Vec::new();
    }
    let typed = text.to_ascii_lowercase();
    let mut found: Vec<Command> = COMMANDS
        .iter()
        .copied()
        .filter(|(c, _)| c.starts_with(&typed))
        .take(MAX)
        .collect();
    if found.len() == 1 && found[0].0 == typed {
        found.clear();
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str) -> Vec<&'static str> {
        matches(text).iter().map(|(c, _)| *c).collect()
    }

    #[test]
    fn offers_what_starts_with_the_input() {
        assert_eq!(names("/").len(), MAX);
        assert_eq!(names("/w"), ["/wardrobe", "/ws", "/watch", "/wear"]);
        assert_eq!(names("/WARD"), ["/wardrobe"]);
        assert_eq!(names("/task"), ["/task", "/tasks"]);
        for none in [
            "",
            "hello",
            "/wardrobe",
            "/task buy",
            "/zzz",
            " /task",
            "/\n",
        ] {
            assert!(names(none).is_empty(), "{none:?}");
        }
    }

    #[test]
    fn every_command_is_listed_once() {
        let mut all: Vec<_> = COMMANDS.iter().map(|(c, _)| *c).collect();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), COMMANDS.len());
    }
}
