//! How a shell command reads in a row. A small stand-in for the product's `commandLabel.ts`: it knows
//! quoting, the usual wrappers and lead-ins, and names no program when a command is anything harder.

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    /// `;`, `&&`, `||`, `|`, `&` or a line break.
    Break(&'static str),
    Redirect,
}

/// None if the quoting does not balance or the command substitutes another one.
fn tokenize(command: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        let separator = match (c, next) {
            ('&', Some('&')) => Some("&&"),
            ('|', Some('|')) => Some("||"),
            ('&', Some('>')) => None,
            (';', _) => Some(";"),
            ('&', _) => Some("&"),
            ('|', _) => Some("|"),
            ('\n', _) => Some("\n"),
            _ => None,
        };
        if let Some(separator) = separator {
            if separator.len() == 2 {
                chars.next();
            }
            tokens.extend(word.take().map(Token::Word));
            tokens.push(Token::Break(separator));
            continue;
        }
        match c {
            _ if c.is_whitespace() => tokens.extend(word.take().map(Token::Word)),
            '\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' if matches!(chars.peek(), Some('"' | '\\' | '$' | '`')) => word.extend(chars.next()),
                        '\\' if chars.peek() == Some(&'\n') => drop(chars.next()),
                        c => word.push(c),
                    }
                }
            }
            '\\' if next == Some('\n') => drop(chars.next()),
            '\\' => word.get_or_insert_default().extend(chars.next()),
            '#' if word.is_none() => while chars.next_if(|c| *c != '\n').is_some() {},
            '>' | '<' | '&' => {
                // A leading descriptor number belongs to the redirection.
                word = word.take().filter(|word| !word.chars().all(|c| c.is_ascii_digit()));
                tokens.extend(word.take().map(Token::Word));
                while chars.next_if(|c| matches!(c, '>' | '<' | '&' | '|')).is_some() {}
                tokens.push(Token::Redirect);
            }
            c => word.get_or_insert_default().push(c),
        }
    }
    tokens.extend(word.map(Token::Word));
    Some(tokens)
}

fn program(word: &str) -> &str {
    word.rsplit(['/', '\\']).next().unwrap_or(word)
}

const SHELLS: [&str; 6] = ["bash", "sh", "zsh", "dash", "ksh", "fish"];

/// The script a lone `bash -lc '…'` or `cmd /c …` runs.
fn wrapped(words: &[String]) -> Option<&str> {
    let name = program(words.first()?).to_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    let mut at = 1;
    let is_option = |word: &str| match name {
        "cmd" => word.eq_ignore_ascii_case("/c"),
        "powershell" | "pwsh" => word.len() > 1 && word.starts_with('-') && "-command".starts_with(&word.to_lowercase()),
        _ => word.starts_with('-') && !word.starts_with("--") && word.ends_with('c'),
    };
    let is_flag = |word: &str| if name == "cmd" { word.starts_with('/') } else { word.starts_with('-') };
    if !SHELLS.contains(&name) && !["cmd", "powershell", "pwsh"].contains(&name) {
        return None;
    }
    while !is_option(words.get(at)?) {
        if !is_flag(&words[at]) {
            return None;
        }
        at += if words[at].eq_ignore_ascii_case("-executionpolicy") || name != "cmd" && !words[at].starts_with("--") && words[at].ends_with(['o', 'O']) { 2 } else { 1 };
    }
    (at + 2 == words.len()).then(|| words[at + 1].trim()).filter(|script| !script.is_empty() && *script != "-")
}

fn words_of(tokens: Vec<Token>) -> Option<Vec<String>> {
    tokens.into_iter().map(|token| if let Token::Word(word) = token { Some(word) } else { None }).collect()
}

/// The command without the shell that runs it, with control characters made visible.
pub fn display_text(command: &str) -> String {
    let command = command.trim();
    let words = tokenize(command).and_then(words_of);
    visible(words.as_deref().and_then(wrapped).unwrap_or(command))
}

fn visible(text: &str) -> String {
    let show = |c: char| match c {
        '\u{7f}' => '␡',
        '\t' | '\n' | '\r' => c,
        c if (c as u32) < 0x20 => char::from_u32(0x2400 + c as u32).unwrap_or(c),
        c => c,
    };
    text.chars().map(show).collect()
}

const SETUP: [&str; 15] = ["cd", "pushd", "popd", "export", "set", "unset", "source", ".", "alias", "ulimit", "umask", "shopt", "eval", "true", "trap"];
const LEAD_IN: [&str; 7] = ["date", "echo", "mkdir", "printf", "pwd", "write-host", "write-output"];
const WRAPPERS: [&str; 8] = ["sudo", "env", "time", "nohup", "command", "exec", "nice", "timeout"];
const SYNTAX: [&str; 18] = ["exit", "return", "if", "then", "else", "fi", "for", "while", "until", "do", "done", "case", "function", "{", "(", "[", "[[", "test"];

/// The program a command is about, to stand in for it while it runs.
pub fn program_name(command: &str) -> Option<String> {
    program_in(command, 0)
}

fn program_in(command: &str, depth: usize) -> Option<String> {
    if depth > 3 || command.contains("$(") || command.contains('`') || command.contains("<<") {
        return None;
    }
    let tokens = tokenize(command.trim())?;
    let mut lead_in = None;
    let mut rest = &tokens[..];
    while !rest.is_empty() {
        let end = rest.iter().position(|token| matches!(token, Token::Break(_))).unwrap_or(rest.len());
        let (segment, after) = rest.split_at(end);
        rest = after.get(1..).unwrap_or(&[]);
        let mut words: Vec<String> = Vec::new();
        let mut redirected = false;
        for token in segment {
            match token {
                Token::Redirect => redirected = true,
                Token::Word(_) if redirected => redirected = false,
                Token::Word(word) => words.push(word.clone()),
                Token::Break(_) => {}
            }
        }
        let writes = segment.contains(&Token::Redirect);
        let mut words = &words[..];
        let is_assignment = |word: &String| word.split_once('=').is_some_and(|(name, _)| !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_'));
        loop {
            while words.first().is_some_and(is_assignment) || words.first().is_some_and(|word| word == "!") {
                words = &words[1..];
            }
            let Some(first) = words.first() else { break };
            if !WRAPPERS.contains(&program(first)) || words.len() == 1 {
                break;
            }
            let wrapper = program(first).to_owned();
            if wrapper == "command" && words[1].starts_with('-') {
                words = &[];
                break;
            }
            let mut inner = &words[1..];
            while inner.first().is_some_and(|word| word.starts_with('-')) {
                let takes_value = matches!((wrapper.as_str(), inner[0].as_str()), ("sudo", "-u" | "-g") | ("env", "-u") | ("nice", "-n") | ("timeout", "-k" | "-s"));
                inner = inner.get(1 + takes_value as usize..).unwrap_or(&[]);
            }
            if wrapper == "timeout" {
                inner = inner.get(1..).unwrap_or(&[]);
            }
            words = inner;
        }
        let Some(first) = words.first() else { continue };
        if let Some(script) = wrapped(words) {
            return program_in(script, depth + 1);
        }
        let name = program(first);
        if SYNTAX.contains(&name) || name.starts_with(['(', '{', '$', '-']) || name.ends_with(')') {
            return None;
        }
        if SETUP.contains(&first.as_str()) {
            continue;
        }
        if LEAD_IN.contains(&name.to_lowercase().as_str()) && !writes && after.first() != Some(&Token::Break("|")) {
            lead_in.get_or_insert(name.to_owned());
            continue;
        }
        if name == "sleep" && !rest.is_empty() {
            return None;
        }
        return Some(name.to_owned());
    }
    lead_in
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_known_by_its_program() {
        let cases = [
            ("bash -euo pipefail -c \"ls -la\"", Some("ls")),
            ("zsh -lc 'CI=1 env -u DEBUG sudo -u root vp test run'", Some("vp")),
            ("cd packages/client-runtime && vp test run", Some("vp")),
            ("# first\n  # second\ngit status", Some("git")),
            ("source ~/.nvm/nvm.sh && nvm use", Some("nvm")),
            ("DIR=\"$(python3 -c \"1\")\" && pnpm test", None),
            ("timeout 10s python3 script.py", Some("python3")),
            ("nice -n 10 -- git status", Some("git")),
            ("! git diff --quiet", Some("git")),
            ("command -v pnpm >/dev/null && pnpm install", Some("pnpm")),
            ("if test -f package.json; then vp test; fi", None),
            ("2>'' git status", Some("git")),
            ("echo hi", Some("echo")),
            ("echo hi && rg x", Some("rg")),
        ];
        for (command, program) in cases {
            assert_eq!(program_name(command).as_deref(), program, "{command}");
        }
        assert_eq!(display_text("/bin/bash -lc 'rg \"a b\" src'"), "rg \"a b\" src");
        assert_eq!(display_text("bash -lc 'a' && b"), "bash -lc 'a' && b");
    }
}
