// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! The command line (`cli.py`), including the argparse behaviour it relied on:
//! usage and help text, option abbreviations, and exit code 2 for usage errors.

use crate::argtheme::{self, Stream, Theme};
use crate::textwrap::wrap;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::gateway;
use crate::persist;
use crate::pyjson::Json;
use crate::pytext;
use crate::util::{Env, Failure, Location};

struct Opt {
    flag: &'static str,
    dest: &'static str,
    required: bool,
    help: Option<&'static str>,
}

struct Command {
    name: &'static str,
    help: &'static str,
    options: &'static [Opt],
}

macro_rules! opt {
    ($flag:literal, $dest:literal) => {
        opt!($flag, $dest, true, None)
    };
    ($flag:literal, $dest:literal, $required:literal, $help:expr) => {
        Opt {
            flag: concat!("--", $flag),
            dest: $dest,
            required: $required,
            help: $help,
        }
    };
}

static COMMANDS: [Command; 2] = [
    Command {
        name: "evaluate",
        help: "evaluate the one allowlisted variance review",
        options: &[
            opt!("context", "CONTEXT"),
            opt!("request", "REQUEST"),
            opt!("policy", "POLICY"),
            opt!("out", "OUT"),
        ],
    },
    Command {
        name: "validate-review",
        help: "validate a human acknowledgement/escalation record",
        options: &[
            opt!("evidence", "EVIDENCE"),
            opt!("receipt", "RECEIPT"),
            opt!(
                "decision",
                "DECISION",
                true,
                Some("decision JSON under the bundled samples/ data or the working directory's build/")
            ),
            opt!(
                "out",
                "OUT",
                false,
                Some("optional JSON validation output below build/")
            ),
        ],
    },
];

const DESCRIPTION: &str = "Run a fixed-policy, synthetic Xero review boundary.";
const HELP_HELP: &str = "show this help message and exit";

/// argparse's formatter width: `shutil.get_terminal_size().columns` minus 2.
fn width() -> usize {
    usize::try_from(crate::termsize::columns() - 2).unwrap_or(0)
}

/// A usage part or help header: its plain text, which sets every width, and
/// the coloured text argparse prints.
#[derive(Clone)]
struct Part {
    plain: String,
    coloured: String,
}

/// `HelpFormatter._format_usage` for a parser whose usage parts are given.
fn usage(prog: &str, opt_parts: &[Part], pos_parts: &[Part], t: &Theme) -> String {
    let prefix = "usage: ";
    let text_width = width();
    let parts = opt_parts.iter().chain(pos_parts);
    let usage_width =
        prefix.len() + pytext::py_len(prog) + parts.clone().map(|part| 1 + pytext::py_len(&part.plain)).sum::<usize>();
    let mut output = format!("{}{prefix}{}{}{prog}{}", t.usage, t.reset, t.prog, t.reset);
    if usage_width <= text_width {
        for part in parts {
            output.push(' ');
            output.push_str(&part.coloured);
        }
    } else {
        output.push_str(&wrapped_usage(prog, opt_parts, pos_parts, text_width));
    }
    output
}

/// The wrapped usage after the program name, as `_format_usage` lays it out.
fn wrapped_usage(prog: &str, opt_parts: &[Part], pos_parts: &[Part], text_width: usize) -> String {
    let prefix_len = "usage: ".len();
    let get_lines = |parts: &[Part], indent: &str, with_prefix: bool| {
        usage_lines(parts, indent, with_prefix.then_some(prefix_len), text_width)
    };
    if (prefix_len + pytext::py_len(prog)) as f64 <= 0.75 * text_width as f64 {
        let indent = " ".repeat(prefix_len + pytext::py_len(prog) + 1);
        let mut head = vec![Part {
            plain: prog.to_string(),
            coloured: prog.to_string(),
        }];
        head.extend(opt_parts.iter().cloned());
        let mut lines = get_lines(&head, &indent, true);
        lines.extend(get_lines(pos_parts, &indent, false));
        return lines.join("\n")[prog.len()..].to_string();
    }
    let indent = " ".repeat(prefix_len);
    let all: Vec<Part> = opt_parts.iter().chain(pos_parts).cloned().collect();
    let mut lines = get_lines(&all, &indent, false);
    if lines.len() > 1 {
        lines = get_lines(opt_parts, &indent, false);
        lines.extend(get_lines(pos_parts, &indent, false));
    }
    format!("\n{}", lines.join("\n"))
}

/// `_format_usage`'s `get_lines`: wrap parts under `indent`; with a prefix
/// length, the first line starts after the prefix instead of the indent.
fn usage_lines(parts: &[Part], indent: &str, prefix_len: Option<usize>, text_width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line: Vec<&str> = Vec::new();
    let indent_length = indent.len();
    let mut line_len = prefix_len.unwrap_or(indent_length) - 1;
    for part in parts {
        let part_len = pytext::py_len(&part.plain);
        if line_len + 1 + part_len > text_width && !line.is_empty() {
            lines.push(format!("{indent}{}", line.join(" ")));
            line.clear();
            line_len = indent_length - 1;
        }
        line.push(&part.coloured);
        line_len += part_len + 1;
    }
    if !line.is_empty() {
        lines.push(format!("{indent}{}", line.join(" ")));
    }
    if prefix_len.is_some() && !lines.is_empty() {
        lines[0] = lines[0][indent_length..].to_string();
    }
    lines
}

type Row<'a> = (usize, Part, Option<&'a str>);

/// The rows of one help section; argparse aligns help text across every section of a parser.
fn action_rows(rows: &[Row], all: &[Row]) -> String {
    let width = width();
    let max_help_position = 24.min(width.saturating_sub(20).max(4));
    let action_max = all
        .iter()
        .map(|(indent, header, _)| indent + pytext::py_len(&header.plain))
        .max()
        .unwrap_or(0);
    let help_position = (action_max + 2).min(max_help_position);
    let help_width = width.saturating_sub(help_position).max(11);
    let mut out = String::new();
    for (indent, header, help) in rows {
        let action_width = help_position.saturating_sub(indent + 2);
        let pad = " ".repeat(*indent);
        let Some(help) = help else {
            out.push_str(&format!("{pad}{}\n", header.coloured));
            continue;
        };
        let lines = wrap(help, help_width);
        if pytext::py_len(&header.plain) <= action_width {
            // argparse pads the plain header, then swaps the coloured one in.
            let padded = format!("{pad}{:<action_width$}  {}\n", header.plain, lines[0]);
            out.push_str(&padded.replacen(&header.plain, &header.coloured, 1));
        } else {
            out.push_str(&format!(
                "{pad}{}\n{}{}\n",
                header.coloured,
                " ".repeat(help_position),
                lines[0]
            ));
        }
        for line in &lines[1..] {
            out.push_str(&format!("{}{line}\n", " ".repeat(help_position)));
        }
    }
    out
}

fn choices() -> String {
    format!("{{{}}}", COMMANDS.iter().map(|c| c.name).collect::<Vec<_>>().join(","))
}

fn coloured(text: &str, colour: &str, t: &Theme) -> Part {
    Part {
        plain: text.to_string(),
        coloured: format!("{colour}{text}{}", t.reset),
    }
}

/// `-h, --help` as `_format_action_invocation` colours it.
fn help_header(t: &Theme) -> Part {
    Part {
        plain: "-h, --help".into(),
        coloured: format!("{}-h{}, {}--help{}", t.short_option, t.reset, t.long_option, t.reset),
    }
}

fn main_usage(prog: &str, t: &Theme) -> String {
    let help = Part {
        plain: "[-h]".into(),
        coloured: format!("[{}-h{}]", t.summary_short_option, t.reset),
    };
    // The subparsers action is one usage part: "{choices} ...".
    usage(
        prog,
        &[help],
        &[coloured(&format!("{} ...", choices()), t.summary_action, t)],
        t,
    )
}

const LICENCE_NOTICE: &str = "\n\
    Copyright 2026 Ryan Duguid. No warranty.\n\
    AGPL-3.0-or-later with additional terms (see NOTICE).\n\
    Licence: https://github.com/ryanduguid/accounting-review-pipeline/blob/main/packages/elizabeth-anne-alexander/LICENSE\n";

fn main_help(prog: &str, t: &Theme) -> String {
    let mut positional: Vec<Row> = vec![(2, coloured(&choices(), t.action, t), None)];
    positional.extend(
        COMMANDS
            .iter()
            .map(|c| (4, coloured(c.name, t.action, t), Some(c.help))),
    );
    let options: Vec<Row> = vec![(2, help_header(t), Some(HELP_HELP))];
    let all: Vec<Row> = positional.iter().chain(&options).cloned().collect();
    let (positional, options) = (action_rows(&positional, &all), action_rows(&options, &all));
    let description = wrap(DESCRIPTION, width().max(11)).join("\n");
    let heading = |text: &str| format!("{}{text}:{}", t.heading, t.reset);
    format!(
        "{}\n\n{description}\n\n{}\n{positional}\n{}\n{options}{LICENCE_NOTICE}",
        main_usage(prog, t),
        heading("positional arguments"),
        heading("options")
    )
}

fn command_usage(prog: &str, command: &Command, t: &Theme) -> String {
    let mut parts = vec![Part {
        plain: "[-h]".into(),
        coloured: format!("[{}-h{}]", t.summary_short_option, t.reset),
    }];
    for option in command.options {
        let plain = format!("{} {}", option.flag, option.dest);
        let colour = format!(
            "{}{} {}{}{}",
            t.summary_long_option, option.flag, t.summary_label, option.dest, t.reset
        );
        parts.push(if option.required {
            Part {
                plain,
                coloured: colour,
            }
        } else {
            Part {
                plain: format!("[{plain}]"),
                coloured: format!("[{colour}]"),
            }
        });
    }
    usage(&format!("{prog} {}", command.name), &parts, &[], t)
}

fn command_help(prog: &str, command: &Command, t: &Theme) -> String {
    let mut rows = vec![(2, help_header(t), Some(HELP_HELP))];
    rows.extend(command.options.iter().map(|o| {
        let plain = format!("{} {}", o.flag, o.dest);
        let colour = format!(
            "{}{}{} {}{}{}",
            t.long_option, o.flag, t.reset, t.label, o.dest, t.reset
        );
        (
            2,
            Part {
                plain,
                coloured: colour,
            },
            o.help,
        )
    }));
    format!(
        "{}\n\n{}options:{}\n{}",
        command_usage(prog, command, t),
        t.heading,
        t.reset,
        action_rows(&rows, &rows)
    )
}

/// The ratio difflib.SequenceMatcher(None, a, b).ratio() computes.
fn sequence_ratio(a: &[u32], b: &[u32]) -> f64 {
    let mut b2j: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (j, c) in b.iter().enumerate() {
        b2j.entry(*c).or_default().push(j);
    }
    if b.len() >= 200 {
        let ntest = b.len() / 100 + 1;
        b2j.retain(|_, indices| indices.len() <= ntest);
    }
    let mut matches = 0;
    let mut queue = vec![(0, a.len(), 0, b.len())];
    while let Some(range) = queue.pop() {
        let (alo, ahi, blo, bhi) = range;
        let (i, j, k) = longest_match(a, b, &b2j, range);
        if k > 0 {
            matches += k;
            if alo < i && blo < j {
                queue.push((alo, i, blo, j));
            }
            if i + k < ahi && j + k < bhi {
                queue.push((i + k, ahi, j + k, bhi));
            }
        }
    }
    let total = a.len() + b.len();
    if total == 0 {
        1.0
    } else {
        2.0 * matches as f64 / total as f64
    }
}

/// `SequenceMatcher.find_longest_match(alo, ahi, blo, bhi)`.
fn longest_match(
    a: &[u32],
    b: &[u32],
    b2j: &BTreeMap<u32, Vec<usize>>,
    (alo, ahi, blo, bhi): (usize, usize, usize, usize),
) -> (usize, usize, usize) {
    let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0);
    let mut j2len: BTreeMap<usize, usize> = BTreeMap::new();
    for (i, ch) in a.iter().enumerate().take(ahi).skip(alo) {
        let mut new: BTreeMap<usize, usize> = BTreeMap::new();
        for &j in b2j.get(ch).map(Vec::as_slice).unwrap_or(&[]) {
            if j < blo {
                continue;
            }
            if j >= bhi {
                break;
            }
            let k = j.checked_sub(1).and_then(|p| j2len.get(&p)).copied().unwrap_or(0) + 1;
            new.insert(j, k);
            if k > bestsize {
                (besti, bestj, bestsize) = (i + 1 - k, j + 1 - k, k);
            }
        }
        j2len = new;
    }
    // Extend over popular characters the autojunk heuristic dropped from b2j.
    while besti > alo && bestj > blo && a[besti - 1] == b[bestj - 1] {
        (besti, bestj, bestsize) = (besti - 1, bestj - 1, bestsize + 1);
    }
    while besti + bestsize < ahi && bestj + bestsize < bhi && a[besti + bestsize] == b[bestj + bestsize] {
        bestsize += 1;
    }
    (besti, bestj, bestsize)
}

/// `difflib.get_close_matches(word, possibilities, n=1)`.
fn close_match(word: &str, possibilities: &[&'static str]) -> Option<&'static str> {
    // Python compares code points, so a lone surrogate counts once.
    let b: Vec<u32> = pytext::code_points(word).collect();
    possibilities
        .iter()
        .map(|p| (sequence_ratio(&p.chars().map(u32::from).collect::<Vec<_>>(), &b), *p))
        .filter(|(score, _)| *score >= 0.6)
        .max_by(|x, y| x.0.partial_cmp(&y.0).unwrap().then_with(|| x.1.cmp(y.1)))
        .map(|(_, p)| p)
}

enum Parsed {
    Evaluate {
        context: PathBuf,
        request: PathBuf,
        policy: PathBuf,
        out: PathBuf,
    },
    Validate {
        evidence: PathBuf,
        receipt: PathBuf,
        decision: PathBuf,
        out: Option<PathBuf>,
    },
}

/// What argparse does instead of returning a namespace.
enum Exit {
    Help(String),
    Error {
        usage: String,
        prog: String,
        message: String,
    },
}

/// How argparse's `_parse_optional` classifies one token against a parser's flags.
enum Class<'flag, 'arg> {
    /// A flag, with an explicit argument (`--flag=value`, or `-hvalue` for a short
    /// flag) and whether `=` introduced it.
    Flag(&'flag str, Option<(&'arg str, bool)>),
    UnknownOption,
    Positional,
}

fn classify<'flag, 'arg>(token: &'arg str, flags: &[&'flag str]) -> Result<Class<'flag, 'arg>, String> {
    if token.is_empty() || !token.starts_with('-') {
        return Ok(Class::Positional);
    }
    if let Some(exact) = flags.iter().find(|f| **f == token) {
        return Ok(Class::Flag(exact, None));
    }
    if token == "-" {
        return Ok(Class::Positional);
    }
    if let Some((name, value)) = token.split_once('=')
        && let Some(exact) = flags.iter().find(|f| **f == name)
    {
        return Ok(Class::Flag(exact, Some((value, true))));
    }
    let mut found = option_prefix_matches(token, flags);
    match found.len() {
        0 => {}
        1 => {
            let (flag, explicit) = found.remove(0);
            return Ok(Class::Flag(flag, explicit));
        }
        _ => {
            let names: Vec<&str> = found.iter().map(|(f, _)| *f).collect();
            return Err(format!("ambiguous option: {token} could match {}", names.join(", ")));
        }
    }
    if looks_like_negative_number(&token[1..]) || token.contains(' ') {
        return Ok(Class::Positional);
    }
    Ok(Class::UnknownOption)
}

type PrefixMatch<'flag, 'arg> = (&'flag str, Option<(&'arg str, bool)>);

/// argparse's `_get_option_tuples`: the flags a token abbreviates, with any explicit value.
fn option_prefix_matches<'flag, 'arg>(token: &'arg str, flags: &[&'flag str]) -> Vec<PrefixMatch<'flag, 'arg>> {
    if token.starts_with("--") {
        let (prefix, explicit) = match token.split_once('=') {
            Some((name, value)) => (name, Some((value, true))),
            None => (token, None),
        };
        return flags
            .iter()
            .filter(|f| f.starts_with(prefix))
            .map(|f| (*f, explicit))
            .collect();
    }
    let end = token.char_indices().nth(2).map_or(token.len(), |(at, _)| at);
    let (short, rest) = token.split_at(end);
    flags
        .iter()
        .filter_map(|f| {
            if *f == short {
                Some((*f, Some((rest, false))))
            } else {
                f.starts_with(token).then_some((*f, None))
            }
        })
        .collect()
}

/// argparse's `_negative_number_matcher` on the text after the leading '-'.
fn looks_like_negative_number(body: &str) -> bool {
    let digit = |c: char| pytext::decimal_value(c as u32).is_some();
    (!body.is_empty() && body.chars().all(digit))
        || body
            .split_once('.')
            .is_some_and(|(int, frac)| int.chars().all(digit) && !frac.is_empty() && frac.chars().all(digit))
}

/// argparse's handling of an explicit argument given to the zero-argument help flag.
fn help_or_error(flag: &str, explicit: Option<(&str, bool)>) -> Result<(), String> {
    match explicit {
        None => Ok(()),
        // "-hx": the rest is read as further short flags, and help runs first.
        Some((rest, false)) if flag == "-h" && !rest.is_empty() && !rest.starts_with('-') => Ok(()),
        Some((rest, _)) => Err(format!(
            "argument -h/--help: ignored explicit argument {}",
            pytext::repr_os(rest)
        )),
    }
}

fn main_exit(prog: &str, message: String) -> Exit {
    Exit::Error {
        usage: main_usage(prog, argtheme::theme(Stream::Stderr)),
        prog: prog.to_string(),
        message,
    }
}

fn sub_exit(prog: &str, command: &Command, message: String) -> Exit {
    Exit::Error {
        usage: command_usage(prog, command, argtheme::theme(Stream::Stderr)),
        prog: format!("{prog} {}", command.name),
        message,
    }
}

fn parse(prog: &str, args: &[String]) -> Result<Parsed, Exit> {
    let mut extras = Vec::new();
    let (command, index) = parse_command(prog, args, &mut extras)?;
    let values = parse_options(prog, command, &args[index..], &mut extras)?;
    let missing: Vec<&str> = command
        .options
        .iter()
        .filter(|o| o.required && !values.contains_key(o.flag))
        .map(|o| o.flag)
        .collect();
    if !missing.is_empty() {
        return Err(sub_exit(
            prog,
            command,
            format!("the following arguments are required: {}", missing.join(", ")),
        ));
    }
    if !extras.is_empty() {
        return Err(main_exit(prog, format!("unrecognized arguments: {}", extras.join(" "))));
    }
    let path = |flag: &str| {
        values
            .get(flag)
            .map(|value| PathBuf::from(crate::pypath::encode_os(value)))
    };
    Ok(match command.name {
        "evaluate" => Parsed::Evaluate {
            context: path("--context").unwrap(),
            request: path("--request").unwrap(),
            policy: path("--policy").unwrap(),
            out: path("--out").unwrap(),
        },
        _ => Parsed::Validate {
            evidence: path("--evidence").unwrap(),
            receipt: path("--receipt").unwrap(),
            decision: path("--decision").unwrap(),
            out: path("--out"),
        },
    })
}

/// The main parser up to the subcommand: its help flag, unknown options kept as
/// extras, and the command choice. Returns the command and the index after it.
fn parse_command<'arg>(
    prog: &str,
    args: &'arg [String],
    extras: &mut Vec<&'arg str>,
) -> Result<(&'static Command, usize), Exit> {
    let mut index = 0;
    let mut options_ended = false;
    loop {
        let Some(token) = args.get(index) else {
            return Err(main_exit(prog, "the following arguments are required: command".into()));
        };
        index += 1;
        if !options_ended {
            if token == "--" {
                options_ended = true;
                continue;
            }
            match classify(token, &["-h", "--help"]).map_err(|m| main_exit(prog, m))? {
                Class::Flag(flag, explicit) => {
                    help_or_error(flag, explicit).map_err(|m| main_exit(prog, m))?;
                    return Err(Exit::Help(main_help(prog, argtheme::theme(Stream::Stdout))));
                }
                Class::UnknownOption => {
                    extras.push(token);
                    continue;
                }
                Class::Positional => {}
            }
        }
        return match COMMANDS.iter().find(|c| c.name == token) {
            Some(command) => Ok((command, index)),
            None => Err(main_exit(prog, invalid_choice(token))),
        };
    }
}

/// argparse's invalid-choice message, with Python 3.15's close-match suggestion.
fn invalid_choice(token: &str) -> String {
    let names: Vec<&'static str> = COMMANDS.iter().map(|c| c.name).collect();
    let quoted: Vec<String> = names.iter().map(|n| pytext::repr(n)).collect();
    let suggestion = close_match(token, &names)
        .map(|m| format!(", maybe you meant {}?", pytext::repr(m)))
        .unwrap_or_default();
    format!(
        "argument command: invalid choice: {}{suggestion} (choose from {})",
        pytext::repr_os(token),
        quoted.join(", ")
    )
}

/// The subcommand's options after its name.
fn parse_options<'arg>(
    prog: &str,
    command: &Command,
    args: &'arg [String],
    extras: &mut Vec<&'arg str>,
) -> Result<BTreeMap<&'static str, &'arg str>, Exit> {
    let sub_error = |message: String| sub_exit(prog, command, message);
    let mut flags: Vec<&'static str> = vec!["-h", "--help"];
    flags.extend(command.options.iter().map(|o| o.flag));
    let mut values = BTreeMap::new();
    let mut index = 0;
    while let Some(token) = args.get(index) {
        index += 1;
        if token == "--" {
            // Everything from here is positional, and this parser takes none.
            extras.extend(args[index - 1..].iter().map(String::as_str));
            break;
        }
        let (flag, explicit) = match classify(token, &flags).map_err(sub_error)? {
            Class::Flag(flag, explicit) => (flag, explicit),
            Class::UnknownOption | Class::Positional => {
                extras.push(token);
                continue;
            }
        };
        if flag == "-h" || flag == "--help" {
            help_or_error(flag, explicit).map_err(sub_error)?;
            return Err(Exit::Help(command_help(prog, command, argtheme::theme(Stream::Stdout))));
        }
        let value = match explicit {
            Some((value, _)) => value,
            None => match args.get(index) {
                Some(next) if next != "--" && matches!(classify(next, &flags), Ok(Class::Positional)) => {
                    index += 1;
                    next.as_str()
                }
                _ => return Err(sub_error(format!("argument {flag}: expected one argument"))),
            },
        };
        values.insert(flag, value);
    }
    Ok(values)
}

/// Write one line; the text is already free of unencodable characters.
fn emit(stream: &mut dyn Write, text: &str) -> std::io::Result<()> {
    writeln!(stream, "{text}")
}

/// A report line that cannot be written: `_emit` catches only
/// UnicodeEncodeError, so the OSError escaped `main` as a traceback (exit 1).
fn unwritten(error: std::io::Error) -> Failure {
    Failure::Crash(stream_error(&error))
}

/// `f"{type(exc).__name__}: {exc}"` for a failed write to a standard stream,
/// which names no file: `OSError: [Errno 22] Invalid argument` for a closed
/// pipe on Windows, `BrokenPipeError: [Errno 32] Broken pipe` elsewhere.
pub fn stream_error(error: &std::io::Error) -> String {
    let mut text = error.to_string();
    if let Some(at) = text.rfind(" (os error ") {
        text.truncate(at);
    }
    match error.raw_os_error() {
        Some(112) if cfg!(windows) => "OSError: [Errno 28] No space left on device".into(),
        Some(_) if cfg!(windows) => "OSError: [Errno 22] Invalid argument".into(),
        Some(32) => format!("BrokenPipeError: [Errno 32] {text}"),
        Some(code) => format!("OSError: [Errno {code}] {text}"),
        None => format!("OSError: {text}"),
    }
}

/// Refuse a validation output that names one of the files validate_review just read.
fn refuse_input_collision(
    out: &Path,
    inputs: &gateway::ReviewInputs,
    mut file_id: impl FnMut(&Path) -> std::io::Result<(u64, u64)>,
) -> Result<(), Failure> {
    let protected = [&inputs.evidence, &inputs.receipt, &inputs.model];
    let decision = match &inputs.decision {
        Location::Disk(path) => Some(path),
        Location::Bundled(_) => None,
    };
    let output_exists = out.exists();
    let mut output_id = None;
    for path in protected.into_iter().chain(decision) {
        let same = crate::pypath::same_path(out, path)
            || (output_exists && path.exists() && {
                let blocked = |error: &std::io::Error| {
                    Failure::Gateway(format!(
                        "validation output cannot be checked against {}: {}.",
                        crate::pypath::text(path),
                        persist::os_error(error, Some(path), None)
                    ))
                };
                let output = output_id
                    .get_or_insert_with(|| file_id(out))
                    .as_ref()
                    .map_err(blocked)?;
                *output == file_id(path).map_err(|error| blocked(&error))?
            });
        if same {
            return Err(Failure::Gateway(format!(
                "validation output must not overwrite a review input: {}.",
                crate::pypath::text(path)
            )));
        }
    }
    Ok(())
}

fn protected_locations(inputs: gateway::ReviewInputs) -> [Location; 4] {
    [
        Location::Disk(inputs.evidence),
        Location::Disk(inputs.receipt),
        inputs.decision,
        Location::Disk(inputs.model),
    ]
}

fn run(env: &Env, parsed: Parsed, stdout: &mut dyn Write) -> Result<(), Failure> {
    match parsed {
        Parsed::Evaluate {
            context,
            request,
            policy,
            out,
        } => run_evaluate(env, [&context, &request, &policy], &out, stdout),
        Parsed::Validate {
            evidence,
            receipt,
            decision,
            out,
        } => run_validate(env, [&evidence, &receipt, &decision], out.as_deref(), stdout),
    }
}

fn run_evaluate(
    env: &Env,
    [context, request, policy]: [&Path; 3],
    out: &Path,
    stdout: &mut dyn Write,
) -> Result<(), Failure> {
    let evaluation = gateway::evaluate(env, context, request, policy)?;
    let outputs = persist::write_evaluation(env, &evaluation.model, &evaluation.evidence, &evaluation.receipt, out)?;
    let total = evaluation.model.at("total_findings");
    let truncated = matches!(evaluation.model.at("truncated"), Json::Bool(true));
    let truncation = if truncated {
        format!(
            "; TRUNCATED at max_results, {} total finding(s)",
            crate::pyjson::canonical(total)
        )
    } else {
        String::new()
    };
    let shown = evaluation.shown;
    emit(
        stdout,
        &format!("elizabeth-anne-alexander: REVIEW_READY; {shown} bounded finding(s){truncation}"),
    )
    .map_err(unwritten)?;
    for (name, path) in [
        ("model", &outputs.model),
        ("evidence", &outputs.evidence),
        ("receipt", &outputs.receipt),
    ] {
        emit(
            stdout,
            &format!("  {name}: {}", crate::redact::path_text(&crate::pypath::text(path))),
        )
        .map_err(unwritten)?;
    }
    Ok(())
}

fn run_validate(
    env: &Env,
    [evidence, receipt, decision]: [&Path; 3],
    out: Option<&Path>,
    stdout: &mut dyn Write,
) -> Result<(), Failure> {
    let target = out
        .map(|out| env.within_build(out, "validation output", false))
        .transpose()?;
    // The output guard must use the same resolved paths as validation.
    let inputs = gateway::review_input_paths(env, evidence, receipt, decision)?;
    if let Some(target) = &target {
        refuse_input_collision(target, &inputs, crate::pypath::file_id)?;
    }
    let validation = gateway::validate_review_inputs(env, &inputs)?;
    if let Some(target) = target {
        persist::write_validation(&validation, &target, &protected_locations(inputs))?;
    }
    let text = |key: &str| {
        crate::pyjson::canonical(validation.at(key))
            .trim_matches('"')
            .to_string()
    };
    emit(
        stdout,
        &format!(
            "elizabeth-anne-alexander: {}; {} decision(s); {} undecided finding(s)",
            text("status"),
            text("decision_count"),
            text("undecided_count")
        ),
    )
    .map_err(unwritten)?;
    Ok(())
}

/// `main(argv)`: the process exit code.
pub fn main(args: &[String], env: &Env, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let prog = "elizabeth-anne-alexander";
    // The release workflow and installers identify an executable by this line. As in
    // the sibling commands, the help text keeps the Python release's wording.
    if args == ["--version"] {
        return i32::from(writeln!(stdout, "{prog} {}", crate::VERSION).is_err());
    }
    let parsed = match parse(prog, args) {
        Ok(parsed) => parsed,
        // argparse's _print_message ignores an OSError from either stream.
        Err(Exit::Help(text)) => {
            let _ = write!(stdout, "{text}");
            return 0;
        }
        Err(Exit::Error { usage, prog, message }) => {
            let t = argtheme::theme(Stream::Stderr);
            let message = crate::redact::diagnostic(&message);
            let _ = write!(
                stderr,
                "{usage}\n{prog}: {}error:{} {}{message}{}\n",
                t.error, t.reset, t.message, t.reset
            );
            return 2;
        }
    };
    match run(env, parsed, stdout) {
        Ok(()) => 0,
        // A diagnostic that cannot be written raised from the handler (exit 1);
        // main settles what that leaves pending on stderr.
        Err(Failure::Gateway(message)) => {
            let message = crate::redact::diagnostic(&message);
            match emit(stderr, &format!("elizabeth-anne-alexander: blocked: {message}")) {
                Ok(()) => 2,
                Err(_) => 1,
            }
        }
        Err(Failure::Crash(message)) => {
            let message = crate::redact::diagnostic(&message);
            let _ = emit(stderr, &format!("elizabeth-anne-alexander: internal error: {message}"));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_preflight_reuses_the_output_identity_and_reports_unreadable_inputs() {
        let temp = crate::tests::TempDir::new();
        let make = |name| {
            let path = temp.path().join(name);
            std::fs::write(&path, b"fabricated review data\n").unwrap();
            path
        };
        let out = make("summary.json");
        let inputs = gateway::ReviewInputs {
            evidence: make("evidence.json"),
            receipt: make("receipt.json"),
            decision: Location::Disk(make("decision.json")),
            model: make("model.json"),
        };
        let mut output_reads = 0;
        refuse_input_collision(&out, &inputs, |path| {
            if path == out {
                output_reads += 1;
                Ok((1, 1))
            } else {
                Ok((1, 2))
            }
        })
        .unwrap();
        assert_eq!(output_reads, 1);

        let failure = refuse_input_collision(&out, &inputs, |path| {
            if path == inputs.receipt {
                Err(std::io::Error::other("synthetic metadata failure"))
            } else if path == out {
                Ok((1, 1))
            } else {
                Ok((1, 2))
            }
        })
        .unwrap_err();
        assert!(
            matches!(&failure, Failure::Gateway(message)
                if message.contains("validation output cannot be checked against")
                    && message.contains("receipt.json")
                    && message.contains("synthetic metadata failure")),
            "{failure:?}"
        );
    }

    #[test]
    fn usage_wraps_like_argparse_at_80_columns() {
        // Python 3.15 with FORCE_COLOR=1 and 80 columns.
        assert_eq!(
            main_usage("elizabeth-anne-alexander", &argtheme::COLOURED),
            "\x1b[1;34musage: \x1b[0m\x1b[1;35melizabeth-anne-alexander\x1b[0m [\x1b[32m-h\x1b[0m] \x1b[32m{evaluate,validate-review} ...\x1b[0m"
        );
        let evaluate = &COMMANDS[0];
        assert_eq!(
            command_usage("elizabeth-anne-alexander", evaluate, &argtheme::PLAIN),
            "usage: elizabeth-anne-alexander evaluate [-h] --context CONTEXT\n                                         --request REQUEST --policy POLICY\n                                         --out OUT"
        );
    }

    #[test]
    fn a_long_program_name_keeps_short_usage_on_one_line() {
        let help = Part {
            plain: "[-h]".into(),
            coloured: "[-h]".into(),
        };
        // argparse puts the options under "usage: " on one line when they fit.
        assert_eq!(wrapped_usage(&"p".repeat(70), &[help], &[], 80), "\n       [-h]");
    }

    #[test]
    fn difflib_ratio_suggests_like_python() {
        assert_eq!(close_match("", &["evaluate", ""]), Some(""));
        assert_eq!(close_match("", &["evaluate"]), None);
        assert_eq!(
            close_match("evalute", &["evaluate", "validate-review"]),
            Some("evaluate")
        );
        assert_eq!(close_match("zzz", &["evaluate", "validate-review"]), None);
        // Equal scores: heapq.nlargest keeps the larger string, in either order.
        assert_eq!(close_match("abc", &["abd", "abe"]), Some("abe"));
        assert_eq!(close_match("abc", &["abe", "abd"]), Some("abe"));
        // A carried lone surrogate is one code point, as in Python: "eval\udcff"
        // scores 8/13 against "evaluate", above the 0.6 cutoff.
        let mut word = "eval".to_string();
        pytext::push_code_point(&mut word, 0xDCFF);
        assert_eq!(close_match(&word, &["evaluate", "validate-review"]), Some("evaluate"));
        let mut genuine = "eval".to_string();
        pytext::push_code_point(&mut genuine, 0x10_F7FF);
        assert_eq!(
            close_match(&genuine, &["evaluate", "validate-review"]),
            Some("evaluate")
        );
    }

    #[test]
    fn stream_errors_preserve_messages_and_translate_windows_disk_full() {
        assert_eq!(
            stream_error(&std::io::Error::other("fabricated stream failure")),
            "OSError: fabricated stream failure"
        );
        assert_eq!(
            stream_error(&std::io::Error::from_raw_os_error(22)),
            "OSError: [Errno 22] Invalid argument"
        );
        #[cfg(windows)]
        assert_eq!(
            stream_error(&std::io::Error::from_raw_os_error(112)),
            "OSError: [Errno 28] No space left on device"
        );
    }
}
