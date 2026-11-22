//! help-tree unit tests (split from help_tree.rs).

use super::parser::{ParseState, process_one_arg};
use super::*;

#[test]
fn test_takes_value_reflects_action() {
    use clap::{Arg, ArgAction, Command};
    let cmd = Command::new("t")
        .arg(Arg::new("flag").long("flag").action(ArgAction::SetTrue))
        .arg(Arg::new("opt").long("opt").action(ArgAction::Set))
        .arg(Arg::new("pos").action(ArgAction::Set));
    let mut flag_seen = false;
    let mut opt_seen = false;
    for arg in cmd.get_arguments() {
        match arg.get_id().as_str() {
            "flag" => {
                flag_seen = true;
                assert!(!takes_value(arg), "SetTrue flag must not take a value")
            }
            "opt" => {
                opt_seen = true;
                assert!(takes_value(arg))
            }
            _ => {}
        }
    }
    assert!(flag_seen && opt_seen);
}

#[test]
fn test_parse_no_help_tree() {
    let args: Vec<String> = vec!["navigate".to_string(), "https://example.com".to_string()];
    let result = parse_help_tree_invocation(&args).unwrap();
    assert!(result.is_none());
}

#[test]
fn test_parse_help_tree_basic() {
    let args = vec!["--help-tree".to_string()];
    let result = parse_help_tree_invocation(&args).unwrap().unwrap();
    assert!(result.opts.depth_limit.is_none());
    assert_eq!(result.opts.output, HelpTreeOutputFormat::Text);
}

#[test]
fn test_parse_help_tree_json() {
    let args = vec![
        "--help-tree".to_string(),
        "-f".to_string(),
        "json".to_string(),
    ];
    let result = parse_help_tree_invocation(&args).unwrap().unwrap();
    assert_eq!(result.opts.output, HelpTreeOutputFormat::Json);
}

#[test]
fn test_parse_help_tree_depth() {
    let args = vec!["--help-tree".to_string(), "-L".to_string(), "2".to_string()];
    let result = parse_help_tree_invocation(&args).unwrap().unwrap();
    assert_eq!(result.opts.depth_limit, Some(2));
}

#[test]
fn test_parse_help_tree_ignore() {
    let args = vec![
        "--help-tree".to_string(),
        "-I".to_string(),
        "help".to_string(),
    ];
    let result = parse_help_tree_invocation(&args).unwrap().unwrap();
    assert_eq!(result.opts.ignore, vec!["help"]);
}

#[test]
fn test_parse_help_tree_all_flags() {
    let args = vec![
        "--help-tree".to_string(),
        "-a".to_string(),
        "--tree-output".to_string(),
        "json".to_string(),
    ];
    let result = parse_help_tree_invocation(&args).unwrap().unwrap();
    assert!(result.opts.tree_all);
    assert_eq!(result.opts.output, HelpTreeOutputFormat::Json);
}

#[test]
fn test_parse_help_tree_path() {
    let args = vec!["navigate".to_string(), "--help-tree".to_string()];
    let result = parse_help_tree_invocation(&args).unwrap().unwrap();
    assert_eq!(result.path, vec!["navigate"]);
}

#[test]
fn test_parse_invalid_depth() {
    let args = vec![
        "--help-tree".to_string(),
        "-L".to_string(),
        "abc".to_string(),
    ];
    assert!(parse_help_tree_invocation(&args).is_err());
}

#[test]
fn test_select_command_by_path_root() {
    use clap::CommandFactory;
    #[derive(clap::Parser)]
    #[command(name = "test")]
    struct TestCli {}
    let cmd = TestCli::command();
    let (selected, _) = super::select_command_by_path(&cmd, &[]);
    assert_eq!(selected.get_name(), "test");
}

#[test]
fn test_command_to_json_basic() {
    use clap::Command;
    let cmd = Command::new("test").about("A test command");
    let value = command_to_json(&cmd, &HashSet::new(), false, None, 0, false).unwrap();
    assert_eq!(value["name"], "test");
    assert_eq!(value["type"], "command");
    assert_eq!(value["description"], "A test command");
}

#[test]
fn test_command_to_json_with_args() {
    use clap::{Arg, Command};
    let cmd = Command::new("test")
        .arg(Arg::new("url").help("Target URL").required(true))
        .arg(
            Arg::new("verbose")
                .short('v')
                .long("verbose")
                .help("Be verbose"),
        );
    let value = command_to_json(&cmd, &HashSet::new(), false, None, 0, false).unwrap();
    let args = value["arguments"].as_array().unwrap();
    assert_eq!(args.len(), 1);
    assert_eq!(args[0]["name"], "url");

    let opts = value["options"].as_array().unwrap();
    assert_eq!(opts.len(), 1);
    assert_eq!(opts[0]["name"], "verbose");
    assert_eq!(opts[0]["short"], "v");
}

#[test]
fn test_command_to_json_with_subcommands() {
    use clap::Command;
    let cmd = Command::new("parent").subcommand(Command::new("child").about("Child cmd"));
    let value = command_to_json(&cmd, &HashSet::new(), false, None, 0, false).unwrap();
    let subs = value["subcommands"].as_array().unwrap();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0]["name"], "child");
}

#[test]
fn test_command_to_json_depth_limit() {
    use clap::Command;
    let cmd = Command::new("parent").subcommand(Command::new("child").about("Child cmd"));
    let value = command_to_json(&cmd, &HashSet::new(), false, Some(0), 0, false).unwrap();
    assert!(value.get("subcommands").is_none());
}

#[test]
fn test_command_to_json_omit_flags() {
    use clap::{Arg, Command};
    let cmd = Command::new("test").arg(Arg::new("tree_depth").long("tree-depth"));
    let value = command_to_json(&cmd, &HashSet::new(), false, None, 0, true).unwrap();
    assert!(value.get("options").is_none());
}

#[test]
fn test_collect_args_and_opts_empty() {
    use clap::Command;
    let cmd = Command::new("test");
    let (args, opts) = collect_args_and_opts(&cmd, false);
    assert!(args.is_empty());
    assert!(opts.is_empty());
}

#[test]
fn test_collect_args_and_opts_positional() {
    use clap::{Arg, Command};
    let cmd = Command::new("test").arg(Arg::new("url"));
    let (args, opts) = collect_args_and_opts(&cmd, false);
    assert_eq!(args.len(), 1);
    assert!(opts.is_empty());
}

#[test]
fn test_collect_args_and_opts_skips_help() {
    use clap::{Arg, Command};
    let cmd = Command::new("test")
        .arg(Arg::new("help").long("help"))
        .arg(Arg::new("url"));
    let (args, opts) = collect_args_and_opts(&cmd, false);
    assert_eq!(args.len(), 1);
    assert!(opts.is_empty());
}

#[test]
fn test_insert_if_not_empty() {
    let mut map = serde_json::Map::new();
    insert_if_not_empty(&mut map, "key", vec![]);
    assert!(map.get("key").is_none());
    insert_if_not_empty(&mut map, "key", vec![json!("value")]);
    assert!(map.get("key").is_some());
}

#[test]
fn test_format_flag_line_short_and_long() {
    use clap::{Arg, Command};
    let cmd = Command::new("test").arg(
        Arg::new("verbose")
            .short('v')
            .long("verbose")
            .help("Be verbose"),
    );
    let arg = cmd.get_arguments().next().unwrap();
    let opts = HelpTreeOpts::default();
    let line = render::format_flag_line(arg, "", &opts);
    assert!(line.contains("-v"));
    assert!(line.contains("--verbose"));
    assert!(line.contains("Be verbose"));
}

#[test]
fn test_format_flag_line_long_only() {
    use clap::{Arg, Command};
    let cmd = Command::new("test").arg(Arg::new("output").long("output").help("Output path"));
    let arg = cmd.get_arguments().next().unwrap();
    let opts = HelpTreeOpts::default();
    let line = render::format_flag_line(arg, "", &opts);
    // Tree prefix contains dashes, so just assert short flag not present as "-o "
    assert!(!line.contains("-o, "));
    assert!(line.contains("--output"));
    assert!(line.contains("Output path"));
}

#[test]
fn test_format_flag_line_with_value_hint() {
    use clap::{Arg, Command, ValueHint};
    let cmd = Command::new("test").arg(
        Arg::new("config")
            .long("config")
            .help("Config file")
            .value_hint(ValueHint::FilePath)
            .value_name("FILE")
            .num_args(1),
    );
    let arg = cmd.get_arguments().next().unwrap();
    let opts = HelpTreeOpts::default();
    let line = render::format_flag_line(arg, "", &opts);
    assert!(line.contains("--config"));
    assert!(line.contains("<")); // value placeholder
    assert!(line.contains("Config file"));
}

#[test]
fn test_format_flag_line_id_fallback() {
    use clap::{Arg, Command};
    let cmd =
        Command::new("test").arg(Arg::new("my-flag").help("A custom flag without short/long"));
    let arg = cmd.get_arguments().next().unwrap();
    let opts = HelpTreeOpts::default();
    let line = render::format_flag_line(arg, "", &opts);
    assert!(line.contains("my-flag"));
    assert!(line.contains("A custom flag without short/long"));
}

// ── process_one_arg tests ───────────────────────────────────────────

#[test]
fn test_process_help_tree_flag() {
    let mut state = ParseState::default();
    let argv: Vec<String> = vec!["--help-tree".into()];
    let idx = process_one_arg(&mut state, &argv, 0).unwrap();
    assert_eq!(idx, 0);
    assert!(state.help_tree);
}

#[test]
fn test_process_tree_all_flag() {
    let mut state = ParseState::default();
    let argv: Vec<String> = vec!["-a".into()];
    let idx = process_one_arg(&mut state, &argv, 0).unwrap();
    assert_eq!(idx, 0);
    assert!(state.tree_all);
}

#[test]
fn test_process_depth_flag() {
    let mut state = ParseState::default();
    let argv: Vec<String> = vec!["-L".into(), "3".into()];
    let idx = process_one_arg(&mut state, &argv, 0).unwrap();
    assert_eq!(idx, 1);
    assert_eq!(state.depth_limit, Some(3));
}

#[test]
fn test_process_ignore_flag() {
    let mut state = ParseState::default();
    let argv: Vec<String> = vec!["-I".into(), "help".into()];
    let idx = process_one_arg(&mut state, &argv, 0).unwrap();
    assert_eq!(idx, 1);
    assert_eq!(state.ignore, vec!["help"]);
}

#[test]
fn test_process_format_flag() {
    let mut state = ParseState::default();
    let argv: Vec<String> = vec!["-f".into(), "json".into()];
    let idx = process_one_arg(&mut state, &argv, 0).unwrap();
    assert_eq!(idx, 1);
    assert_eq!(state.output, Some(HelpTreeOutputFormat::Json));
}

#[test]
fn test_process_tree_output_flag() {
    let mut state = ParseState::default();
    let argv: Vec<String> = vec!["--tree-output".into(), "json".into()];
    let idx = process_one_arg(&mut state, &argv, 0).unwrap();
    assert_eq!(idx, 1);
    assert_eq!(state.output, Some(HelpTreeOutputFormat::Json));
}

#[test]
fn test_process_unknown_flag_ignored() {
    let mut state = ParseState::default();
    let argv: Vec<String> = vec!["--unknown-flag".into()];
    let idx = process_one_arg(&mut state, &argv, 0).unwrap();
    assert_eq!(idx, 0);
}

#[test]
fn test_process_path_token() {
    let mut state = ParseState::default();
    let argv: Vec<String> = vec!["navigate".into()];
    let idx = process_one_arg(&mut state, &argv, 0).unwrap();
    assert_eq!(idx, 0);
    assert_eq!(state.path, vec!["navigate"]);
}
