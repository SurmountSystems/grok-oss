//! Refuse unquoted shell redirects whose target is a shell keyword.
//!
//! GitHub issue 367: `echo ... > then` silently created a repo-root file named
//! `then`. Quote, escape, heredoc bodies, and descriptor redirects stay allowed.

/// Shell words that are keywords, not paths. An unquoted `>` to one of these
/// creates or overwrites a file with that name.
const SUSPICIOUS_REDIRECT_TARGETS: &[&str] = &["then", "else", "fi", "do", "done", "esac", "in"];

const SCAN_DEPTH_LIMIT: usize = 5;

/// Pre-execution lint. [`Ok`] means the shell tool may run `command`.
/// [`Err`] is the refuse line for `ToolError::invalid_arguments`.
#[allow(dead_code)] // bash/mod.rs calls this after `mod shell_redirect_guard`.
pub fn check_shell_redirects(command: &str) -> Result<(), String> {
    match try_parse_shell_redirect_refuse(command) {
        Some(message) => Err(message),
        None => Ok(()),
    }
}

/// When `command` would redirect into a shell keyword, the refuse line.
/// [`None`] when the shell tool may still run the command.
#[allow(dead_code)] // bash/mod.rs calls this after `mod shell_redirect_guard`.
pub fn try_parse_shell_redirect_refuse(command: &str) -> Option<String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    scan_command(trimmed, 0)
}

fn scan_command(command: &str, depth: usize) -> Option<String> {
    if depth > SCAN_DEPTH_LIMIT {
        return None;
    }
    let chars: Vec<char> = command.chars().collect();
    let mut scan = RedirectScan {
        chars: &chars,
        i: 0,
        depth,
        in_single: false,
        in_double: false,
        pending_heredocs: Vec::new(),
        at_stmt_start: true,
        echo_or_printf: false,
    };
    scan.run()
}

struct RedirectScan<'a> {
    chars: &'a [char],
    i: usize,
    depth: usize,
    in_single: bool,
    in_double: bool,
    pending_heredocs: Vec<(String, bool)>,
    at_stmt_start: bool,
    echo_or_printf: bool,
}

impl RedirectScan<'_> {
    fn at(&self, i: usize) -> Option<char> {
        self.chars.get(i).copied()
    }

    fn ch(&self) -> Option<char> {
        self.at(self.i)
    }

    fn run(&mut self) -> Option<String> {
        while self.i < self.chars.len() {
            if let Some(msg) = self.step() {
                return Some(msg);
            }
        }
        None
    }

    fn step(&mut self) -> Option<String> {
        let Some(ch) = self.ch() else {
            self.i = self.chars.len();
            return None;
        };

        if ch == '\\' && !self.in_single {
            self.i += 2;
            self.at_stmt_start = false;
            return None;
        }

        if ch == '\'' && !self.in_double {
            self.in_single = !self.in_single;
            self.i += 1;
            self.at_stmt_start = false;
            return None;
        }
        if ch == '"' && !self.in_single {
            self.in_double = !self.in_double;
            self.i += 1;
            self.at_stmt_start = false;
            return None;
        }

        if self.in_single || self.in_double {
            return self.step_quoted(ch);
        }

        self.step_unquoted(ch)
    }

    fn step_quoted(&mut self, ch: char) -> Option<String> {
        if self.in_double && ch == '$' && self.at(self.i + 1) == Some('(') {
            return self.scan_dollar_paren();
        }
        if self.in_double && ch == '`' {
            return self.scan_backtick();
        }
        self.i += 1;
        None
    }

    fn step_unquoted(&mut self, ch: char) -> Option<String> {
        if ch == '\n' && !self.pending_heredocs.is_empty() {
            self.i += 1;
            let pending = std::mem::take(&mut self.pending_heredocs);
            for (delim, strip_tabs) in pending {
                self.i = skip_heredoc_body(self.chars, self.i, &delim, strip_tabs);
            }
            self.at_stmt_start = true;
            self.echo_or_printf = false;
            return None;
        }

        if ch == '#' && self.hash_starts_comment() {
            while self.i < self.chars.len() && self.ch() != Some('\n') {
                self.i += 1;
            }
            return None;
        }

        if matches!(ch, ' ' | '\t' | '\r') {
            self.i += 1;
            return None;
        }

        if ch == '$' && self.at(self.i + 1) == Some('(') {
            return self.scan_dollar_paren();
        }
        if ch == '`' {
            return self.scan_backtick();
        }

        if (ch == '<' || ch == '>') && self.at(self.i + 1) == Some('(') {
            return self.scan_process_substitution();
        }

        if ch == '<' && self.at(self.i + 1) == Some('<') && self.at(self.i + 2) == Some('<') {
            self.i += 3;
            skip_redirect_target(self.chars, &mut self.i);
            self.at_stmt_start = false;
            return None;
        }

        if ch == '<' && self.at(self.i + 1) == Some('<') && self.at(self.i + 2) != Some('<') {
            if let Some((delim, strip_tabs, after)) = parse_heredoc_start(self.chars, self.i) {
                self.pending_heredocs.push((delim, strip_tabs));
                self.i = after;
                return None;
            }
        }

        if looks_like_fd_prefix(self.chars, self.i) {
            while self.ch().is_some_and(|c| c.is_ascii_digit()) {
                self.i += 1;
            }
            return self.step();
        }

        if ch == '&' {
            return self.step_ampersand();
        }
        if ch == '>' {
            return self.step_write_redirect();
        }
        if ch == '<' {
            return self.step_input_redirect();
        }

        if matches!(ch, ';' | '\n' | '(' | ')') {
            self.i += 1;
            self.at_stmt_start = true;
            self.echo_or_printf = false;
            return None;
        }
        if ch == '|' {
            self.i += 1;
            if self.ch() == Some('|') {
                self.i += 1;
            }
            self.at_stmt_start = true;
            self.echo_or_printf = false;
            return None;
        }

        if self.at_stmt_start {
            let after_assigns = skip_env_assigns(self.chars, self.i);
            if after_assigns != self.i {
                self.i = after_assigns;
                return None;
            }
            if let Some((next, word)) = parse_word(self.chars, self.i) {
                let base = file_name(&word);
                self.echo_or_printf = matches!(base, "echo" | "printf");
                self.at_stmt_start = false;
                self.i = next;
                return None;
            }
        }

        if let Some((next, _)) = parse_word(self.chars, self.i) {
            self.at_stmt_start = false;
            self.i = next;
            return None;
        }

        self.i += 1;
        self.at_stmt_start = false;
        None
    }

    fn hash_starts_comment(&self) -> bool {
        self.i == 0
            || self
                .chars
                .get(self.i.saturating_sub(1))
                .is_some_and(|c| c.is_whitespace())
    }

    fn scan_dollar_paren(&mut self) -> Option<String> {
        let open_at = self.i + 1;
        let (next, body) = read_paren_group(self.chars, open_at);
        if let Some(msg) = scan_command(&body, self.depth + 1) {
            return Some(msg);
        }
        self.i = next;
        self.at_stmt_start = false;
        None
    }

    fn scan_backtick(&mut self) -> Option<String> {
        let (next, body) = read_backtick(self.chars, self.i);
        if let Some(msg) = scan_command(&body, self.depth + 1) {
            return Some(msg);
        }
        self.i = next;
        self.at_stmt_start = false;
        None
    }

    fn scan_process_substitution(&mut self) -> Option<String> {
        let open_at = self.i + 1;
        let (next, body) = read_paren_group(self.chars, open_at);
        if let Some(msg) = scan_command(&body, self.depth + 1) {
            return Some(msg);
        }
        self.i = next;
        self.at_stmt_start = false;
        None
    }

    fn step_ampersand(&mut self) -> Option<String> {
        if self.at(self.i + 1) == Some('&') {
            self.i += 2;
            self.at_stmt_start = true;
            self.echo_or_printf = false;
            return None;
        }
        if self.at(self.i + 1) == Some('>') {
            self.i += 2;
            if self.ch() == Some('>') {
                self.i += 1;
            }
            let echo = self.echo_or_printf;
            let msg = refuse_if_suspicious_target(self.chars, &mut self.i, echo);
            self.at_stmt_start = false;
            return msg;
        }
        self.i += 1;
        self.at_stmt_start = true;
        self.echo_or_printf = false;
        None
    }

    fn step_write_redirect(&mut self) -> Option<String> {
        self.i += 1;
        if self.ch() == Some('>') {
            self.i += 1;
        }
        if self.ch() == Some('|') {
            self.i += 1;
        }
        if self.ch() == Some('&') {
            self.i += 1;
            if skip_if_fd_dup(self.chars, &mut self.i) {
                self.at_stmt_start = false;
                return None;
            }
        }
        let echo = self.echo_or_printf;
        let msg = refuse_if_suspicious_target(self.chars, &mut self.i, echo);
        self.at_stmt_start = false;
        msg
    }

    fn step_input_redirect(&mut self) -> Option<String> {
        if self.at(self.i + 1) == Some('>') {
            self.i += 2;
            let echo = self.echo_or_printf;
            let msg = refuse_if_suspicious_target(self.chars, &mut self.i, echo);
            self.at_stmt_start = false;
            return msg;
        }
        if self.at(self.i + 1) == Some('&') {
            self.i += 2;
            if !skip_if_fd_dup(self.chars, &mut self.i) {
                skip_redirect_target(self.chars, &mut self.i);
            }
            self.at_stmt_start = false;
            return None;
        }
        self.i += 1;
        skip_redirect_target(self.chars, &mut self.i);
        self.at_stmt_start = false;
        None
    }
}

fn refuse_message(target: &str, echo_or_printf: bool) -> String {
    if echo_or_printf {
        format!(
            "Refused: unquoted `>` in echo/printf redirects into shell keyword `{target}`. \
             That creates or overwrites a file named `{target}` (GitHub issue 367). \
             Quote the `>` (`echo 'hello > then'`), escape it (`echo hello \\> then`), \
             or redirect to an explicit path (`echo hello > /dev/null`)."
        )
    } else {
        format!(
            "Refused: shell redirect target `{target}` is a shell keyword. \
             An unquoted `>` would create or overwrite a file with that name \
             (GitHub issue 367). Quote the `>`, escape it, or redirect to an explicit path."
        )
    }
}

fn is_suspicious_redirect_target(target: &str) -> bool {
    let t = target.trim();
    if t.is_empty() {
        return false;
    }
    let t = t.strip_prefix("./").unwrap_or(t);
    SUSPICIOUS_REDIRECT_TARGETS.contains(&t)
}

fn refuse_if_suspicious_target(
    chars: &[char],
    i: &mut usize,
    echo_or_printf: bool,
) -> Option<String> {
    let target = parse_redirect_target(chars, i)?;
    if is_suspicious_redirect_target(&target) {
        Some(refuse_message(&target, echo_or_printf))
    } else {
        None
    }
}

fn skip_horizontal_ws(chars: &[char], i: &mut usize) {
    while matches!(chars.get(*i).copied(), Some(' ' | '\t')) {
        *i += 1;
    }
}

fn skip_redirect_target(chars: &[char], i: &mut usize) {
    let _ = parse_redirect_target(chars, i);
}

fn parse_redirect_target(chars: &[char], i: &mut usize) -> Option<String> {
    skip_horizontal_ws(chars, i);
    let ch = chars.get(*i).copied()?;
    if matches!(ch, ';' | '|' | '&' | '<' | '>' | '(' | ')' | '\n') {
        return None;
    }
    if ch == '\'' {
        *i += 1;
        let start = *i;
        while *i < chars.len() && chars.get(*i).copied() != Some('\'') {
            *i += 1;
        }
        let s: String = chars
            .get(start..*i)
            .expect("index out of bounds")
            .iter()
            .collect();
        if chars.get(*i).copied() == Some('\'') {
            *i += 1;
        }
        return Some(s);
    }
    if ch == '"' {
        *i += 1;
        let mut s = String::new();
        while *i < chars.len() {
            let c = chars.get(*i).copied().expect("index out of bounds");
            if c == '"' {
                *i += 1;
                break;
            }
            if c == '\\' {
                *i += 1;
                if let Some(n) = chars.get(*i).copied() {
                    s.push(n);
                    *i += 1;
                }
                continue;
            }
            s.push(c);
            *i += 1;
        }
        return Some(s);
    }
    let start = *i;
    while *i < chars.len() {
        let c = chars.get(*i).copied().expect("index out of bounds");
        if c == '\\' {
            *i += 2;
            continue;
        }
        if c.is_whitespace() || matches!(c, ';' | '|' | '&' | '<' | '>' | '(' | ')') {
            break;
        }
        *i += 1;
    }
    if *i == start {
        return None;
    }
    let raw: String = chars
        .get(start..*i)
        .expect("index out of bounds")
        .iter()
        .collect();
    Some(unescape_bare(&raw))
}

fn unescape_bare(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(n) = chars.next() {
                out.push(n);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn skip_if_fd_dup(chars: &[char], i: &mut usize) -> bool {
    let mut j = *i;
    skip_horizontal_ws(chars, &mut j);
    match chars.get(j).copied() {
        Some('-') => {
            *i = j + 1;
            true
        }
        Some(c) if c.is_ascii_digit() => {
            while chars.get(j).copied().is_some_and(|d| d.is_ascii_digit()) {
                j += 1;
            }
            *i = j;
            true
        }
        _ => false,
    }
}

fn looks_like_fd_prefix(chars: &[char], i: usize) -> bool {
    let mut j = i;
    if !chars.get(j).copied().is_some_and(|c| c.is_ascii_digit()) {
        return false;
    }
    while chars.get(j).copied().is_some_and(|c| c.is_ascii_digit()) {
        j += 1;
    }
    matches!(chars.get(j).copied(), Some('<' | '>'))
}

fn skip_env_assigns(chars: &[char], mut i: usize) -> usize {
    loop {
        skip_horizontal_ws(chars, &mut i);
        match take_env_assign(chars, i) {
            Some(next) => i = next,
            None => return i,
        }
    }
}

fn take_env_assign(chars: &[char], i: usize) -> Option<usize> {
    let mut j = i;
    let first = chars.get(j).copied()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    j += 1;
    while chars
        .get(j)
        .copied()
        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        j += 1;
    }
    if chars.get(j).copied() != Some('=') {
        return None;
    }
    j += 1;
    if let Some((next, _)) = parse_word(chars, j) {
        Some(next)
    } else {
        Some(j)
    }
}

fn parse_word(chars: &[char], i: usize) -> Option<(usize, String)> {
    let ch = chars.get(i).copied()?;
    if matches!(ch, ';' | '|' | '&' | '<' | '>' | '(' | ')' | '\n') {
        return None;
    }
    let mut j = i;
    let target = parse_redirect_target(chars, &mut j)?;
    Some((j, target))
}

fn file_name(tok: &str) -> &str {
    std::path::Path::new(tok)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(tok)
}

fn parse_heredoc_start(chars: &[char], start: usize) -> Option<(String, bool, usize)> {
    let mut i = start + 2;
    let strip_tabs = chars.get(i).copied() == Some('-');
    if strip_tabs {
        i += 1;
    }
    while matches!(chars.get(i).copied(), Some(' ' | '\t')) {
        i += 1;
    }
    match chars.get(i).copied() {
        None | Some('\n') => None,
        Some('\'') => {
            i += 1;
            let d_start = i;
            while chars.get(i).is_some_and(|c| *c != '\'') {
                i += 1;
            }
            chars.get(i)?;
            let delimiter: String = chars.get(d_start..i)?.iter().collect();
            i += 1;
            if delimiter.is_empty() {
                return None;
            }
            Some((delimiter, strip_tabs, i))
        }
        Some('"') => {
            i += 1;
            let d_start = i;
            while chars.get(i).is_some_and(|c| *c != '"') {
                i += 1;
            }
            chars.get(i)?;
            let delimiter: String = chars.get(d_start..i)?.iter().collect();
            i += 1;
            if delimiter.is_empty() {
                return None;
            }
            Some((delimiter, strip_tabs, i))
        }
        Some(_) => {
            let d_start = i;
            while chars.get(i).is_some_and(|c| {
                !c.is_whitespace() && !matches!(*c, ';' | '&' | '|' | '(' | ')' | '<' | '>')
            }) {
                i += 1;
            }
            if i == d_start {
                return None;
            }
            let delimiter: String = chars
                .get(d_start..i)?
                .iter()
                .filter(|&&c| c != '\\')
                .collect();
            if delimiter.is_empty() {
                return None;
            }
            Some((delimiter, strip_tabs, i))
        }
    }
}

fn skip_heredoc_body(chars: &[char], start: usize, delimiter: &str, strip_tabs: bool) -> usize {
    let len = chars.len();
    let mut i = start;
    while i < len {
        let line_start = i;
        while chars.get(i).is_some_and(|c| *c != '\n') {
            i += 1;
        }
        let line: String = chars.get(line_start..i).unwrap_or(&[]).iter().collect();
        let check = if strip_tabs {
            line.trim_start_matches('\t')
        } else {
            line.as_str()
        };
        if check == delimiter {
            if i < len {
                i += 1;
            }
            return i;
        }
        if i < len {
            i += 1;
        }
    }
    len
}

fn read_paren_group(chars: &[char], open_at: usize) -> (usize, String) {
    let mut i = open_at + 1;
    let body_at = i;
    let mut depth = 1;
    let mut quote: Option<char> = None;
    while i < chars.len() && depth > 0 {
        let c = chars.get(i).copied().expect("index out of bounds");
        if let Some(q) = quote {
            if c == '\\' && q == '"' {
                i += 1;
            } else if c == q {
                quote = None;
            }
        } else if c == '\\' {
            i += 1;
        } else if c == '\'' || c == '"' {
            quote = Some(c);
        } else if c == '(' {
            depth += 1;
        } else if c == ')' {
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
        i += 1;
    }
    let body: String = chars
        .get(body_at..i)
        .expect("index out of bounds")
        .iter()
        .collect();
    (i + 1, body)
}

fn read_backtick(chars: &[char], start: usize) -> (usize, String) {
    let mut i = start + 1;
    let body_at = i;
    while i < chars.len() && chars.get(i).copied().expect("index out of bounds") != '`' {
        i += 1;
    }
    let body: String = chars
        .get(body_at..i)
        .expect("index out of bounds")
        .iter()
        .collect();
    (i + 1, body)
}

#[cfg(test)]
#[path = "shell_redirect_guard_tests.rs"]
mod shell_redirect_guard_tests;
