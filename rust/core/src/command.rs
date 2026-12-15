//! Command lines the user types, such as the queue-finished command and
//! custom editors.

use std::path::Path;
use std::process::{Command, Stdio};

/// Splits a command line into the program and its arguments the way
/// `QProcess::splitCommand` does, so commands saved by earlier versions keep
/// working: spaces separate words, double quotes group them, and three double
/// quotes in a row stand for one literal quote.
pub fn split(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quotes = 0;
    let mut quoted = false;
    for c in command.chars() {
        if c == '"' {
            quotes += 1;
            if quotes == 3 {
                // A tripled quote is a literal quote.
                quotes = 0;
                word.push(c);
            }
            continue;
        }
        if quotes != 0 {
            if quotes == 1 {
                quoted = !quoted;
            }
            quotes = 0;
        }
        if !quoted && c.is_whitespace() {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
        } else {
            word.push(c);
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// Starts `program` with `arguments` and does not wait for it. Returns
/// whether it started. A thread reaps it when it exits.
pub fn start_detached(program: &str, arguments: &[String]) -> bool {
    start_in(program, arguments, None)
}

/// As `start_detached`, in `directory` when one is given.
pub fn start_in(program: &str, arguments: &[String], directory: Option<&Path>) -> bool {
    let mut command = Command::new(program);
    command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    match command.spawn() {
        Ok(mut child) => {
            let _ = std::thread::Builder::new()
                .name("child-reaper".into())
                .spawn(move || child.wait());
            true
        }
        Err(_) => false,
    }
}

/// Runs a command line the user typed, without waiting for it.
pub fn run_detached(command: &str) -> bool {
    let mut words = split(command);
    if words.is_empty() {
        return false;
    }
    let program = words.remove(0);
    start_detached(&program, &words)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(command: &str) -> Vec<String> {
        split(command)
    }

    #[test]
    fn spaces_separate_words() {
        assert_eq!(words("  kate  --new   file "), ["kate", "--new", "file"]);
        assert!(words("   ").is_empty());
    }

    #[test]
    fn quotes_group_words() {
        assert_eq!(
            words(r#"notify-send "Queue done" now"#),
            ["notify-send", "Queue done", "now"]
        );
        assert_eq!(words(r#"a"b c"d"#), ["ab cd"]);
        assert_eq!(words(r#""""#), Vec::<String>::new());
    }

    #[test]
    fn tripled_quotes_are_literal() {
        assert_eq!(words(r#"echo """hi""""#), ["echo", "\"hi\""]);
        assert_eq!(words(r#""say """hi""" now""#), ["say \"hi\" now"]);
    }

    #[test]
    fn running_needs_a_program_that_exists() {
        assert!(!run_detached(""));
        assert!(!run_detached("/nonexistent/fileclaw-test-program"));
        assert!(run_detached("true"));
    }
}
