//! PHP: pipes the code to the project's own `php artisan tinker`.
//!
//! PsySH only records the value of a statement, and only prints its `= …` line, when that
//! statement is the last of its input. Nexus always sends its emitter after the user's code, so
//! the code's last expression is assigned to a variable the emitter reads, and that variable is
//! evaluated again on the very last line.

use std::path::Path;
use std::sync::LazyLock;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use mago_allocator::LocalArena;
use mago_database::file::FileId;
use mago_span::HasSpan;
use mago_syntax::cst::Statement;
use mago_syntax::parser::parse_file_content;
use regex::Regex;

use super::{END, Envelope, Output, RUN_LIMIT, START, process, split_payload};
use crate::services::php;

const SERIALIZER: &str = include_str!("../../../resources/tinker/serializer.php");
const RESULT: &str = "$__nexusResult";
const STARTED: &str = "$__nexusStarted";
const OPENING: &str = "<?php\n";

pub(super) async fn run(project: &Path, code: &str, setting: Option<&str>) -> Output {
    let from_env = laravel::config()
        .section::<crate::config::Nexus>()
        .php_path
        .clone();
    let php = match php::resolve(project, &[setting, from_env.as_deref()]) {
        Ok(php) => php,
        Err(error) => return Output::failed(error),
    };

    let script = capture(code);
    let input = format!(
        "{}{}\n{}{}",
        preamble(),
        script.code,
        emitter(),
        if script.captured {
            format!("{RESULT};\n")
        } else {
            String::new()
        },
    );
    let done = process(&php, project)
        .args(["artisan", "tinker"])
        .input(input.clone())
        .timeout(RUN_LIMIT)
        .run()
        .await;

    match done {
        Ok(done) => read(&done.stdout, &done.stderr, &input, script.captured),
        Err(error) => Output::failed(error),
    }
}

/// Defines the serializer and starts recording queries. Each line is a statement, not an
/// expression, so PsySH prints nothing for it. The clock starts last, so it covers only the user's
/// code.
fn preamble() -> String {
    let serializer = SERIALIZER.trim_start().trim_start_matches("<?php");

    format!(
        "if (! function_exists('nexus_serialize')) {{ eval(base64_decode('{}')); }}\n\
         try {{ \\DB::connection()->flushQueryLog(); \\DB::connection()->enableQueryLog(); }} catch (\\Throwable $e) {{}}\n\
         {STARTED} = hrtime(true);\n",
        BASE64_STANDARD.encode(serializer)
    )
}

fn emitter() -> String {
    format!(
        "echo \"{START}\".json_encode(nexus_envelope({RESULT} ?? null, {STARTED} ?? null), JSON_UNESCAPED_UNICODE | \
         JSON_UNESCAPED_SLASHES | JSON_PARTIAL_OUTPUT_ON_ERROR | JSON_INVALID_UTF8_SUBSTITUTE).\"{END}\";\n"
    )
}

fn read(stdout: &str, stderr: &str, input: &str, captured: bool) -> Output {
    static OWN_NULL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|\r?\n)(?:> )?= null\s*$").expect("valid"));

    let (payload, mut raw) = split_payload(stdout);
    let envelope: Option<Envelope> = payload.and_then(|payload| serde_json::from_str(payload).ok());
    // An exception skips the emitter, but the last line still prints the unset variable...
    if captured && envelope.is_none() {
        raw = OWN_NULL.replace(&raw, "").into_owned();
    }
    if !stderr.is_empty() {
        raw = format!("{}\n{stderr}", raw.trim_end_matches(['\r', '\n']));
    }

    Output {
        raw: without_echo(&raw, input),
        envelope,
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Script {
    code: String,
    /// Whether the code's value ends up in `RESULT`.
    captured: bool,
}

/// Assigns the value of the last expression to `RESULT`. Anything that isn't PHP, such as PsySH's
/// own commands or code with a mistake in it, is left for PsySH to answer.
fn capture(code: &str) -> Script {
    let code = code.trim();
    let code = code.strip_prefix("<?php").unwrap_or(code).trim();
    if is_shell_command(code) {
        return Script {
            code: code.to_owned(),
            captured: false,
        };
    }

    // PsySH accepts a missing last semicolon only at the end of its input. It goes on a line of its
    // own, where a trailing comment can't swallow it...
    [code.to_owned(), format!("{code}\n;")]
        .into_iter()
        .find_map(|candidate| rewrite(&candidate))
        .unwrap_or_else(|| Script {
            code: code.to_owned(),
            captured: false,
        })
}

/// `None` when `code` doesn't parse.
fn rewrite(code: &str) -> Option<Script> {
    let source = format!("{OPENING}{code}");
    let arena = LocalArena::new();
    let program = parse_file_content(&arena, FileId::zero(), source.as_bytes());
    if program.has_errors() {
        return None;
    }

    let last = program
        .statements
        .iter()
        .rfind(|statement| !matches!(statement, Statement::Noop(_)));
    let Some(Statement::Expression(last)) = last else {
        return Some(Script {
            code: code.to_owned(),
            captured: false,
        });
    };
    let range = last.expression.span().to_range_usize();
    let (start, end) = (
        range.start.checked_sub(OPENING.len())?,
        range.end.checked_sub(OPENING.len())?,
    );

    Some(Script {
        code: format!(
            "{}{RESULT} = ({}){}",
            code.get(..start)?,
            code.get(start..end)?,
            code.get(end..)?
        ),
        captured: true,
    })
}

/// PsySH's own commands. Several also parse as PHP (`ls` is a constant, `ls -al` a subtraction), so
/// they have to be recognised first: one line that starts with a command's name, followed by
/// nothing that would make it PHP.
fn is_shell_command(code: &str) -> bool {
    static COMMAND: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)^(?:help|\?|ls|dir|dump|doc|rtfm|man|show|wtf|last-exception|whereami|throw-up|timeit|trace|history|hist|buffer|buf|clear|edit|sudo|copy|exit|quit|q)(\s.*)?$",
        )
        .expect("valid")
    });

    COMMAND.captures(code).is_some_and(|found| {
        let rest = found.get(1).map_or("", |rest| rest.as_str().trim_start());
        let assigns = rest.starts_with('=') && !rest.starts_with("==") && !rest.starts_with("=>");

        !assigns && !["(", "::", "->"].iter().any(|php| rest.starts_with(php))
    })
}

/// Removes the input PsySH echoes behind its prompts, and turns its `= …` blocks into plain values.
///
/// Piped, PsySH first echoes every line it was sent behind `> ` or `. `, then prints all output
/// starting on one last prompt. So exactly the lines that were sent are dropped, and everything
/// after them is kept as it is, even when it looks like a prompt.
fn without_echo(output: &str, input: &str) -> String {
    let sent: Vec<&str> = input
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    // A lone \r is PsySH redrawing a long line it cut short, not the end of one...
    let output = output.replace("\r\n", "\n").replace('\r', "");
    let mut lines: Vec<&str> = output.split('\n').collect();

    let mut first = lines.len();
    for (index, line) in lines.iter_mut().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(content) = after_prompt(trimmed) else {
            first = index;
            break;
        };
        if !content.is_empty() && !is_echo(content, &sent) {
            *line = content;
            first = index;
            break;
        }
    }

    let mut result: Vec<&str> = Vec::new();
    let mut in_value = false;
    for line in &lines[first..] {
        let line = line.trim_end();
        if let Some(value) = line.strip_prefix("= ") {
            in_value = true;
            result.push(value);
        } else if in_value && let Some(value) = line.strip_prefix("  ") {
            // The value's other lines are indented to sit under its first...
            result.push(value);
        } else {
            in_value = false;
            result.push(line);
        }
    }

    let text = result.join("\n");
    let text = text.trim_matches('\n');
    if text.is_empty() {
        "null".to_owned()
    } else {
        text.to_owned()
    }
}

fn after_prompt(line: &str) -> Option<&str> {
    let rest = line.strip_prefix(['>', '.'])?;

    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim())
}

/// PsySH cuts a long line short from the left, behind a `<`.
fn is_echo(content: &str, sent: &[&str]) -> bool {
    sent.contains(&content)
        || content
            .strip_prefix('<')
            .is_some_and(|end| !end.is_empty() && sent.iter().any(|line| line.ends_with(end)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn captured(code: &str) -> String {
        let script = capture(code);
        assert!(script.captured, "{code}");
        script.code
    }

    fn left_alone(code: &str) {
        assert_eq!(
            capture(code),
            Script {
                code: code.to_owned(),
                captured: false
            }
        );
    }

    #[test]
    fn the_last_expression_is_assigned() {
        assert_eq!(
            captured("$a = 40;\n$a + 2;"),
            "$a = 40;\n$__nexusResult = ($a + 2);"
        );
        assert_eq!(
            captured("collect([1, 2])\n    ->map(fn ($x) => $x * 2);"),
            "$__nexusResult = (collect([1, 2])\n    ->map(fn ($x) => $x * 2));"
        );
        assert_eq!(captured("5;\n// done"), "$__nexusResult = (5);\n// done");
        assert_eq!(captured("<?php\n1;"), "$__nexusResult = (1);");
        assert_eq!(captured("'é' . 'ü';"), "$__nexusResult = ('é' . 'ü');");
    }

    #[test]
    fn a_missing_semicolon_is_added_where_a_comment_cannot_swallow_it() {
        assert_eq!(
            captured("User::count()"),
            "$__nexusResult = (User::count())\n;"
        );
        assert_eq!(
            captured("2 + 3 // sum"),
            "$__nexusResult = (2 + 3) // sum\n;"
        );
    }

    #[test]
    fn code_without_a_value_or_with_a_mistake_is_left_alone() {
        left_alone("echo 'hi';");
        left_alone("$x = ;");
        left_alone("foreach ([1] as $x) { echo $x; }");
    }

    #[test]
    fn psysh_commands_are_left_alone_even_when_they_parse() {
        for command in ["ls", "ls -al", "wtf", "doc User", "show $user", "help", "?"] {
            left_alone(command);
        }
        captured("dump($user)");
        captured("dump ($user)");
        captured("$ls = 1");
    }

    #[test]
    fn echoed_input_goes_and_printed_text_stays() {
        assert_eq!(
            without_echo(
                "> $a = 1;\n\n> echo 'hello';\n> hello",
                "$a = 1;\necho 'hello';"
            ),
            "hello"
        );
        assert_eq!(
            without_echo(
                "> echo \"> not input\";\n> > not input",
                "echo \"> not input\";"
            ),
            "> not input"
        );
        assert_eq!(
            without_echo(
                "> if (true) {\n.   $y = 1;\n. }\n> = null",
                "if (true) {\n  $y = 1;\n}"
            ),
            "null"
        );
        assert_eq!(without_echo("> 5;\r\n> = 5\r\n", "5;"), "5");
    }

    #[test]
    fn long_lines_echoed_cut_short_go_too() {
        let long = format!("echo \"{}\";", "A".repeat(120));
        let output = format!("> \r<{}\n> {}", &long[long.len() - 40..], "A".repeat(120));

        assert_eq!(without_echo(&output, &long), "A".repeat(120));
    }

    #[test]
    fn values_lose_their_marker_and_keep_their_shape() {
        assert_eq!(
            without_echo("> $x;\n> = [\n    10,\n    20,\n  ]", "$x;"),
            "[\n  10,\n  20,\n]"
        );
        assert_eq!(
            without_echo(
                "> dump('hi'); $r = (7);\n> $r;\n> \"hi\" // eval()'d code:1\n\n= 7",
                "dump('hi'); $r = (7);\n$r;"
            ),
            "\"hi\" // eval()'d code:1\n\n7"
        );
    }

    #[test]
    fn an_exception_does_not_show_our_own_null() {
        let output = read(
            "> throw new X;\n> X  boom.\n\n= null\n",
            "",
            "throw new X;",
            true,
        );

        assert!(output.envelope.is_none());
        assert_eq!(output.raw, "X  boom.");
    }
}
