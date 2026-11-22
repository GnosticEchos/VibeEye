//! Introspective `--help-tree` for clap-based CLIs.
//!
//! Derived from the HelpTree reference implementation.

use clap::{Args, Command, CommandFactory};
use serde_json::{Value, json};
use std::collections::HashSet;

pub mod render;
pub mod theme;

pub use theme::{
    HelpTreeColor, HelpTreeInvocation, HelpTreeOpts, HelpTreeOutputFormat, HelpTreeStyle,
    HelpTreeTheme,
};

/// Reusable clap arguments for `--help-tree` discovery flags.
///
/// Flatten this into your top-level CLI struct with `#[command(flatten)]`.
#[derive(Clone, Debug, Args)]
pub struct HelpTreeArgs {
    #[arg(
        long = "help-tree",
        help = "Print a recursive command map derived from framework metadata"
    )]
    pub help_tree: bool,

    #[arg(
        long = "tree-depth",
        short = 'L',
        help = "Limit --help-tree recursion depth"
    )]
    pub tree_depth: Option<usize>,

    #[arg(
        long = "tree-ignore",
        short = 'I',
        help = "Exclude subtrees/commands from --help-tree output"
    )]
    pub tree_ignore: Vec<String>,

    #[arg(
        long = "tree-all",
        short = 'a',
        help = "Include hidden subcommands in --help-tree output"
    )]
    pub tree_all: bool,

    #[arg(
        long = "tree-output",
        help = "Output format (text or json)",
        value_enum
    )]
    pub tree_output: Option<HelpTreeOutputFormat>,

    /// Tree text styling mode (`rich` uses bold/italic + optional colour).
    #[arg(long = "tree-style", value_enum, default_value = "rich")]
    pub tree_style: HelpTreeStyle,

    /// Tree colour mode (`auto` uses ANSI colours only on TTY output).
    #[arg(long = "tree-color", value_enum, default_value = "auto")]
    pub tree_color: HelpTreeColor,
}
mod parser;
#[cfg(test)]
mod tests;

pub use parser::parse_help_tree_invocation;

/// Generate the JSON help-tree for the command identified by `requested_path`.
///
/// `CF` is your clap `CommandFactory` derive (usually the top-level CLI struct).
/// An empty `requested_path` renders the full tree from the root.
///
/// This is the pure function used by `run_for_path` and by tests.
pub fn generate_json_for_path<CF: CommandFactory>(
    opts: &HelpTreeOpts,
    requested_path: &[String],
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let mut cmd = CF::command();
    cmd.build();

    let (selected, _resolved_path) = select_command_by_path(&cmd, requested_path);

    let ignore: HashSet<String> = opts.ignore.iter().cloned().collect();
    let omit_help_tree_discovery_flags = !requested_path.is_empty();

    command_to_json(
        selected,
        &ignore,
        opts.tree_all,
        opts.depth_limit,
        0,
        omit_help_tree_discovery_flags,
    )
}

/// Run help-tree rooted at the command identified by `requested_path`.
///
/// Prints the result to stdout.
pub fn run_for_path<CF: CommandFactory>(
    opts: HelpTreeOpts,
    requested_path: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    let mut cmd = CF::command();
    cmd.build();

    match opts.output {
        HelpTreeOutputFormat::Json => {
            let value = generate_json_for_path::<CF>(&opts, requested_path)?;
            println!("{}", serde_json::to_string_pretty(&value)?);
        }
        HelpTreeOutputFormat::Text => {
            let (selected, _resolved_path) = select_command_by_path(&cmd, requested_path);
            let ignore: HashSet<String> = opts.ignore.iter().cloned().collect();
            println!(
                "{}",
                render::command_to_text(
                    selected,
                    &ignore,
                    opts.tree_all,
                    opts.depth_limit,
                    0,
                    &opts
                )
            );
            println!();
            println!(
                "Use `{} <COMMAND> --help` for full details on arguments and flags.",
                cmd.get_name()
            );
        }
    }

    Ok(())
}

fn select_command_by_path<'a>(root: &'a Command, tokens: &[String]) -> (&'a Command, Vec<String>) {
    let mut current = root;
    let mut resolved = Vec::new();

    for token in tokens {
        let maybe_next = current
            .get_subcommands()
            .find(|sub| sub.get_name() == token.as_str());
        let Some(next) = maybe_next else {
            break;
        };
        resolved.push(next.get_name().to_string());
        current = next;
    }

    (current, resolved)
}

fn command_to_json(
    cmd: &Command,
    ignore: &HashSet<String>,
    tree_all: bool,
    depth_limit: Option<usize>,
    depth: usize,
    omit_help_tree_flags: bool,
) -> Result<Value, Box<dyn std::error::Error>> {
    let mut map = serde_json::Map::new();
    map.insert("name".to_string(), json!(cmd.get_name()));
    map.insert("type".to_string(), json!("command"));
    map.insert(
        "description".to_string(),
        json!(cmd.get_about().map(|a| a.to_string()).unwrap_or_default()),
    );

    let (args, opts) = collect_args_and_opts(cmd, omit_help_tree_flags);
    insert_if_not_empty(&mut map, "arguments", args);
    insert_if_not_empty(&mut map, "options", opts);

    let subcommands = collect_subcommands(
        cmd,
        ignore,
        tree_all,
        depth_limit,
        depth,
        omit_help_tree_flags,
    )?;
    insert_if_not_empty(&mut map, "subcommands", subcommands);

    Ok(Value::Object(map))
}

fn insert_if_not_empty(map: &mut serde_json::Map<String, Value>, key: &str, values: Vec<Value>) {
    if !values.is_empty() {
        map.insert(key.to_string(), Value::Array(values));
    }
}

fn collect_args_and_opts(cmd: &Command, omit_help_tree_flags: bool) -> (Vec<Value>, Vec<Value>) {
    let mut args = Vec::new();
    let mut opts = Vec::new();

    for arg in cmd.get_arguments() {
        if should_skip_arg(arg, omit_help_tree_flags) {
            continue;
        }
        if arg.is_positional() {
            args.push(positional_to_json(arg));
        } else {
            opts.push(option_to_json(arg));
        }
    }

    (args, opts)
}

fn should_skip_arg(arg: &clap::Arg, omit_help_tree_flags: bool) -> bool {
    let id = arg.get_id().as_str();
    id == "help" || id == "version" || (omit_help_tree_flags && id.starts_with("tree_"))
}

/// True when the option consumes a value (clap ArgAction::Set/Append),
/// false for flags (SetTrue/SetFalse/Count).
fn takes_value(arg: &clap::Arg) -> bool {
    use clap::ArgAction;
    matches!(arg.get_action(), ArgAction::Set | ArgAction::Append)
}

fn positional_to_json(arg: &clap::Arg) -> Value {
    let mut map = serde_json::Map::new();
    map.insert("name".to_string(), json!(arg.get_id().to_string()));
    map.insert("type".to_string(), json!("argument"));
    map.insert("required".to_string(), json!(arg.is_required_set()));
    Value::Object(map)
}

fn option_to_json(arg: &clap::Arg) -> Value {
    let mut map = serde_json::Map::new();
    map.insert("name".to_string(), json!(arg.get_id().to_string()));
    map.insert("type".to_string(), json!("option"));
    map.insert("required".to_string(), json!(arg.is_required_set()));
    map.insert("takes_value".to_string(), json!(takes_value(arg)));
    if let Some(long) = arg.get_long() {
        map.insert("long".to_string(), json!(long));
    }
    if let Some(short) = arg.get_short() {
        map.insert("short".to_string(), json!(format!("{short}")));
    }
    if let Some(default) = arg.get_default_values().first() {
        map.insert("default".to_string(), json!(default.to_string_lossy()));
    }
    if let Some(help) = arg.get_help() {
        map.insert("description".to_string(), json!(help.to_string()));
    }
    Value::Object(map)
}

fn collect_subcommands(
    cmd: &Command,
    ignore: &HashSet<String>,
    tree_all: bool,
    depth_limit: Option<usize>,
    depth: usize,
    omit_help_tree_flags: bool,
) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    if let Some(limit) = depth_limit
        && depth >= limit
    {
        return Ok(Vec::new());
    }

    let mut subcommands = Vec::new();
    for sub in cmd.get_subcommands() {
        if should_skip_subcommand(sub, ignore, tree_all) {
            continue;
        }
        subcommands.push(command_to_json(
            sub,
            ignore,
            tree_all,
            depth_limit,
            depth + 1,
            omit_help_tree_flags,
        )?);
    }
    Ok(subcommands)
}

fn should_skip_subcommand(sub: &Command, ignore: &HashSet<String>, tree_all: bool) -> bool {
    sub.get_name() == "help" || ignore.contains(sub.get_name()) || (!tree_all && sub.is_hide_set())
}
