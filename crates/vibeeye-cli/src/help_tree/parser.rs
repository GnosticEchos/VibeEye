//! `--help-tree` argv scanning: flag handlers and parse state
//! (split from help_tree.rs).

use super::*;

/// Scan `argv` for `--help-tree` and its related flags.
///
/// Returns `Ok(None)` if `--help-tree` is not present.
pub fn parse_help_tree_invocation(argv: &[String]) -> Result<Option<HelpTreeInvocation>, String> {
    // Fast path: if `--help-tree` is not present, none of the other flags
    // belong to us (e.g. `-f text` is for a subcommand, not help-tree).
    if !argv.iter().any(|a| a == "--help-tree") {
        return Ok(None);
    }

    let mut state = ParseState {
        help_tree: true,
        ..Default::default()
    };

    let mut idx = 0;
    while idx < argv.len() {
        idx = process_one_arg(&mut state, argv, idx)?;
        idx += 1;
    }

    Ok(Some(state.into_invocation()))
}

type FlagHandler =
    fn(&mut ParseState, argv: &[String], idx: usize, arg: &str) -> Result<usize, String>;

static FLAG_HANDLERS: &[(&str, FlagHandler)] = &[
    ("--help-tree", handle_help_tree),
    ("--tree-depth", handle_tree_depth),
    ("-L", handle_tree_depth),
    ("--tree-ignore", handle_tree_ignore),
    ("-I", handle_tree_ignore),
    ("--tree-all", handle_tree_all),
    ("-a", handle_tree_all),
    ("--tree-output", handle_tree_output),
    ("--tree-style", handle_tree_style),
    ("--tree-color", handle_tree_color),
    ("--format", handle_format),
    ("-f", handle_format),
];

pub(super) fn process_one_arg(
    state: &mut ParseState,
    argv: &[String],
    idx: usize,
) -> Result<usize, String> {
    let arg = &argv[idx];
    if let Some((_, handler)) = FLAG_HANDLERS
        .iter()
        .find(|&&(token, _)| token == arg.as_str())
    {
        return handler(state, argv, idx, arg);
    }
    if let Some((_, handler)) = FLAG_HANDLERS.iter().find(|&&(token, _)| {
        arg.starts_with(token) && arg.len() > token.len() && arg.as_bytes()[token.len()] == b'='
    }) {
        return handler(state, argv, idx, arg);
    }
    if arg.starts_with('-') {
        Ok(idx)
    } else {
        state.path.push(arg.clone());
        Ok(idx)
    }
}

fn handle_help_tree(
    state: &mut ParseState,
    _argv: &[String],
    idx: usize,
    _arg: &str,
) -> Result<usize, String> {
    state.help_tree = true;
    Ok(idx)
}

fn handle_tree_depth(
    state: &mut ParseState,
    argv: &[String],
    idx: usize,
    arg: &str,
) -> Result<usize, String> {
    let value = parse_usize(argv, idx + 1, arg)?;
    state.depth_limit = Some(value);
    Ok(idx + 1)
}

fn handle_tree_ignore(
    state: &mut ParseState,
    argv: &[String],
    idx: usize,
    arg: &str,
) -> Result<usize, String> {
    let value = parse_string(argv, idx + 1, arg)?;
    state.ignore.push(value);
    Ok(idx + 1)
}

fn handle_tree_all(
    state: &mut ParseState,
    _argv: &[String],
    idx: usize,
    _arg: &str,
) -> Result<usize, String> {
    state.tree_all = true;
    Ok(idx)
}

fn handle_tree_output(
    state: &mut ParseState,
    argv: &[String],
    idx: usize,
    _arg: &str,
) -> Result<usize, String> {
    let value = parse_string(argv, idx + 1, "--tree-output")?;
    state.output = Some(match value.as_str() {
        "text" => HelpTreeOutputFormat::Text,
        "json" => HelpTreeOutputFormat::Json,
        _ => return Err(format!("Invalid --tree-output value: '{value}'")),
    });
    Ok(idx + 1)
}

fn handle_format(
    state: &mut ParseState,
    argv: &[String],
    idx: usize,
    arg: &str,
) -> Result<usize, String> {
    let value = parse_string(argv, idx + 1, arg)?;
    state.output = Some(parse_format_value(value)?);
    Ok(idx + 1)
}

fn handle_tree_style(
    state: &mut ParseState,
    argv: &[String],
    idx: usize,
    arg: &str,
) -> Result<usize, String> {
    let value = if let Some((_, v)) = arg.split_once('=') {
        v.to_string()
    } else {
        parse_string(argv, idx + 1, "--tree-style")?
    };
    state.style = Some(match value.as_str() {
        "plain" => HelpTreeStyle::Plain,
        "rich" => HelpTreeStyle::Rich,
        _ => return Err(format!("Invalid --tree-style value: '{value}'")),
    });
    Ok(if arg.contains('=') { idx } else { idx + 1 })
}

fn handle_tree_color(
    state: &mut ParseState,
    argv: &[String],
    idx: usize,
    arg: &str,
) -> Result<usize, String> {
    let value = if let Some((_, v)) = arg.split_once('=') {
        v.to_string()
    } else {
        parse_string(argv, idx + 1, "--tree-color")?
    };
    state.color = Some(match value.as_str() {
        "auto" => HelpTreeColor::Auto,
        "always" => HelpTreeColor::Always,
        "never" => HelpTreeColor::Never,
        _ => return Err(format!("Invalid --tree-color value: '{value}'")),
    });
    Ok(if arg.contains('=') { idx } else { idx + 1 })
}

#[derive(Default)]
pub(super) struct ParseState {
    pub(super) help_tree: bool,
    pub(super) depth_limit: Option<usize>,
    pub(super) ignore: Vec<String>,
    pub(super) tree_all: bool,
    pub(super) output: Option<HelpTreeOutputFormat>,
    pub(super) style: Option<HelpTreeStyle>,
    pub(super) color: Option<HelpTreeColor>,
    pub(super) path: Vec<String>,
}

impl ParseState {
    fn into_invocation(self) -> HelpTreeInvocation {
        HelpTreeInvocation {
            opts: HelpTreeOpts {
                depth_limit: self.depth_limit,
                ignore: self.ignore,
                tree_all: self.tree_all,
                output: self.output.unwrap_or(HelpTreeOutputFormat::Text),
                style: self.style.unwrap_or(HelpTreeStyle::Rich),
                color: self.color.unwrap_or(HelpTreeColor::Auto),
                theme: HelpTreeTheme::default(),
            },
            path: self.path,
        }
    }
}

fn parse_string(argv: &[String], idx: usize, arg: &str) -> Result<String, String> {
    argv.get(idx)
        .cloned()
        .ok_or_else(|| format!("Missing value for '{arg}'"))
}

fn parse_usize(argv: &[String], idx: usize, arg: &str) -> Result<usize, String> {
    let value = parse_string(argv, idx, arg)?;
    value
        .parse::<usize>()
        .map_err(|_| format!("Invalid value for '{arg}': {value}"))
}

fn parse_format_value(value: String) -> Result<HelpTreeOutputFormat, String> {
    match value.as_str() {
        "json" => Ok(HelpTreeOutputFormat::Json),
        _ => Err(format!("Invalid --format value: '{value}'")),
    }
}
