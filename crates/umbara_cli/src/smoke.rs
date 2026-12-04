//! `smoke`: a project's own tests, from its `smoke.txt`: commands of this tool run on it
//! (`check`, `run`, `shot`…), each passing when it exits 0 and prints what's expected of it.
//! They run in the project's folder: the files they name (`--edit`, `-o`) are the project's.
//!
//! ```text
//! # A comment.
//! check --no-types
//! run Main --seconds 4 --input "space@1-1.2"
//! expect Ball launched        a line it printed has this (the expects in this order)
//! never warning:              no line it printed has this
//! ```

use std::path::Path;
use std::process::Command;
use std::time::Instant;

/// One command of the file and what its output must and mustn't have.
#[derive(Debug, Default, PartialEq)]
pub struct Case {
    pub line: usize,
    pub args: Vec<String>,
    pub expect: Vec<String>,
    pub never: Vec<String>,
}

/// Words, quoted as a shell (and a batch file) quotes them: '…' as it is, "…" with \" and \\
/// inside, so a component's RON with its own quotes can be written.
fn words(line: &str) -> Result<Vec<String>, String> {
    if line.trim().is_empty() {
        return Ok(Vec::new());
    }
    crate::edit::split_words(line).map_err(|e| format!("a quote isn't closed ({e})"))
}

/// The commands of a `smoke.txt`.
pub fn parse(text: &str) -> Result<Vec<Case>, String> {
    let mut cases: Vec<Case> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let n = i + 1;
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        match word {
            "expect" | "never" => {
                let Some(case) = cases.last_mut() else {
                    return Err(format!("line {n}: `{word}` before any command"));
                };
                let rest = rest.trim();
                if rest.is_empty() {
                    return Err(format!("line {n}: `{word}` needs the text to look for"));
                }
                let list = if word == "expect" {
                    &mut case.expect
                } else {
                    &mut case.never
                };
                list.push(rest.to_owned());
            }
            "check" | "run" | "shot" | "dump" | "refs" | "build" => {
                let mut args = vec![word.to_owned()];
                args.extend(words(rest).map_err(|e| format!("line {n}: {e}"))?);
                cases.push(Case {
                    line: n,
                    args,
                    ..Default::default()
                });
            }
            other => {
                return Err(format!(
                    "line {n}: no command {other:?} (check, run, shot, dump, refs or build; \
                     expect or never under one)"
                ));
            }
        }
    }
    Ok(cases)
}

/// What's wrong with a command's output: an expected line missing (they're looked for in
/// order) or one that's never to be there.
pub fn judge(case: &Case, code: i32, out: &str) -> Vec<String> {
    let mut wrong = Vec::new();
    if code != 0 {
        wrong.push(format!("exited {code}"));
    }
    let mut lines = out.lines();
    for want in &case.expect {
        if !lines.any(|l| l.contains(want.as_str())) {
            wrong.push(format!(
                "printed no {want:?} (after the lines expected before it)"
            ));
            break;
        }
    }
    for not in &case.never {
        if let Some(l) = out.lines().find(|l| l.contains(not.as_str())) {
            wrong.push(format!("printed {:?}", l.trim()));
        }
    }
    wrong
}

pub fn main(all: &[String]) -> i32 {
    let Some(project) = all.first() else {
        eprintln!("usage: umbara-cli smoke <project>");
        return 2;
    };
    let file = Path::new(project).join("smoke.txt");
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("umbara-cli: {}: {e}", file.display());
            return 2;
        }
    };
    let cases = match parse(&text) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("umbara-cli: smoke.txt: {e}");
            return 2;
        }
    };
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 2;
        }
    };
    // The project's own folder, where each command runs.
    let root = std::path::absolute(project).unwrap_or_else(|_| Path::new(project).to_path_buf());
    let mut failed = 0;
    for case in &cases {
        let shown = case.args.join(" ");
        let start = Instant::now();
        let mut args = case.args.clone();
        args.insert(1, root.to_string_lossy().into_owned());
        let (code, out) = match Command::new(&exe).args(&args).current_dir(&root).output() {
            Ok(o) => (
                o.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&o.stdout).into_owned()
                    + &String::from_utf8_lossy(&o.stderr),
            ),
            Err(e) => (-1, e.to_string()),
        };
        let wrong = judge(case, code, &out);
        let took = start.elapsed().as_secs_f32();
        if wrong.is_empty() {
            println!("ok    smoke.txt:{}: {shown} ({took:.1} s)", case.line);
            continue;
        }
        failed += 1;
        println!("FAIL  smoke.txt:{}: {shown} ({took:.1} s)", case.line);
        for w in &wrong {
            println!("      {w}");
        }
        // The end of what it printed, where it went wrong.
        let lines: Vec<&str> = out.lines().collect();
        for l in &lines[lines.len().saturating_sub(20)..] {
            println!("      | {l}");
        }
    }
    println!("{} of {} passed", cases.len() - failed, cases.len());
    i32::from(failed > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke_files_read_commands_and_what_they_print() {
        let cases = parse(
            "# A game.\ncheck --no-types\n\nrun Main --input \"space@1-1.2; w@2\" --seconds 3\n  expect ready\nexpect  Ball launched \nnever warning:\n",
        );
        assert_eq!(
            cases,
            Ok(vec![
                Case {
                    line: 2,
                    args: vec!["check".into(), "--no-types".into()],
                    ..Default::default()
                },
                Case {
                    line: 4,
                    args: [
                        "run",
                        "Main",
                        "--input",
                        "space@1-1.2; w@2",
                        "--seconds",
                        "3"
                    ]
                    .map(String::from)
                    .to_vec(),
                    expect: vec!["ready".into(), "Ball launched".into()],
                    never: vec!["warning:".into()],
                },
            ])
        );
        assert!(parse("expect x").is_err_and(|e| e.contains("before any command")));
        assert!(parse("play Main").is_err_and(|e| e.contains("no command \"play\"")));
        assert!(parse("run Main --input \"w@1").is_err_and(|e| e.contains("quote")));
        assert!(parse("run\nnever").is_err_and(|e| e.contains("line 2")));
        // Single quotes keep double ones inside, as a batch line does; \" inside double ones.
        let quoted = parse(r#"run Main --edit 'spawn "Top Brick"' "a \"b\"""#);
        assert_eq!(
            quoted.map(|c| c[0].args.clone()),
            Ok(["run", "Main", "--edit", "spawn \"Top Brick\"", "a \"b\""]
                .map(String::from)
                .to_vec())
        );
    }

    #[test]
    fn outputs_are_judged_in_order() {
        let case = Case {
            args: vec!["run".into()],
            expect: vec!["ready".into(), "scored".into()],
            never: vec!["warning:".into()],
            ..Default::default()
        };
        let good = "[0.02s] info: ready\n[1.00s] info: scored 1\n";
        assert!(judge(&case, 0, good).is_empty());
        // Out of order: scored before ready.
        let swapped = "[1.00s] info: scored 1\n[1.02s] info: ready\n";
        assert_eq!(judge(&case, 0, swapped).len(), 1);
        let warned = format!("{good}[2.00s] warning: no such clip\n");
        assert_eq!(
            judge(&case, 1, &warned),
            [
                "exited 1".to_owned(),
                "printed \"[2.00s] warning: no such clip\"".to_owned()
            ]
        );
    }
}
