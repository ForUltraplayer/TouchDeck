// @file mod.rs
// @brief Argument parser, help text, JSON output envelope, and dispatcher for touchdeck-cli.

pub mod backup;
pub mod ops;
#[cfg(test)]
mod tests;

use crate::config;
use ops::{CliError, ExecContext, ParsedArgs, EXIT_OK, EXIT_RUNTIME};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;

const BOOLEAN_FLAGS: &[&str] = &[
    "json",
    "dry-run",
    "help",
    "version",
    "strict",
    "force",
    "set-active",
    "all-pages",
    "recursive",
    "to-vault",
    "toggle-minimize",
    "no-window-wait",
    "confirmed",
    "show-label",
    "clear-bg-color",
    "clear-bg-opacity",
    "clear-badge",
    "clear-accent-color",
    "clear-icon",
    "clear-bg-image",
    "clear-window-pos",
    "clear-device-id",
    "auto-font-size",
    "icon-rounded",
    "always-on-top",
    "desktop-layer",
    "locked",
    "auto-check-update",
];

fn root_help() -> &'static str {
    "\
touchdeck-cli - Native CLI for TouchDeck configuration

USAGE:
  touchdeck-cli [GLOBAL OPTIONS] <GROUP> <SUBCOMMAND> [OPTIONS]

GLOBAL OPTIONS:
  --config <path>   Config file path (default: portable data/config.json or %APPDATA%\\TouchDeck\\config.json)
  --json            Print structured JSON response to stdout (errors included)
  --dry-run         Validate and preview mutations without modifying files or copying icons
  -h, --help        Show help text
  -V, --version     Show version

GROUPS:
  config   path | show | validate | init | set
  page     list | add | rename | remove | move | set-active
  tile     list | get | add | update | remove | move | swap
  icon     set | clear
  backup   list | create | restore

EXIT CODES:
  0  Success
  1  Runtime / I/O error
  2  Usage / argument error
  3  Validation / invalid JSON error
  4  Not found
  5  Conflict (occupied slot, last page, folder depth limit, etc.)
"
}

fn group_help(group: &str) -> Option<&'static str> {
    match group {
        "config" => Some(
            "\
touchdeck-cli config <SUBCOMMAND> [OPTIONS]

SUBCOMMANDS:
  path
      Show resolved config, data, assets, backups paths and portable mode flag.
  show [--section all|window|grid|theme|pages|vault|discord|meta]
      Print config JSON without Discord secrets.
  validate [--strict]
      Validate raw config schema, grid/theme ranges, folder depth, stock targets, and icons.
  init [--force] [--dry-run]
      Create a default config.json (refuses overwrite without --force).
  set [OPTIONS] [--patch-json <json>] [--dry-run]
      Update grid, theme, window, language (ko|en|ja|auto), or auto-check-update fields.
      Grid:   --columns <2..10> --rows <1..8> --cell-size <60..200> --gap <0..32> --border-radius <n>
      Theme:  --bg-type solid|gradient|image --bg-color <hex> --bg-opacity <0..100>
              --gradient-end-color <hex> --bg-image <path> | --clear-bg-image
              --bg-blur <n> --bg-dim <0..100> --font-family <name>
              --button-color <hex> --button-opacity <0..100> --button-style solid|glass|transparent
              --auto-font-size [true|false] --icon-rounded [true|false]
      Window: --window-x <n> --window-y <n> | --clear-window-pos
              --always-on-top [true|false] --desktop-layer [true|false] --locked [true|false]
      Other:  --language ko|en|ja|auto --auto-check-update [true|false]
",
        ),
        "page" => Some(
            "\
touchdeck-cli page <SUBCOMMAND> [OPTIONS]

SUBCOMMANDS:
  list
  add <name> [--id <id>] [--index <pos>] [--set-active] [--dry-run]
  rename <page> <new-name> [--dry-run]
  remove <page> [--dry-run]
  move <page> --to <index> [--dry-run]
  set-active <page> [--dry-run]

<page> accepts page id, 0-based index, or unique page name.
page remove/add --index/move automatically remap Page actions and activePage.
",
        ),
        "tile" => Some(
            "\
touchdeck-cli tile <SUBCOMMAND> [OPTIONS]

SUBCOMMANDS:
  list [--page <page> | --all-pages] [--folder <path>] [--recursive]
  get [--page <page>] [--folder <path>] (--slot <n> | --id <tile-id>)
  add --page <page> [--folder <path>] [--slot <n>] [--force]
      (--type <type> [ACTION OPTIONS] | --action-json <json> | --item-json <json>)
      [VISUAL OPTIONS] [--dry-run]
  update [--page <page>] [--folder <path>] (--slot <n> | --id <tile-id>)
      [ACTION PATCH OPTIONS | --type <type> | --action-json <json>]
      [VISUAL OPTIONS] [--dry-run]
  remove [--page <page>] [--folder <path>] (--slot <n> | --id <tile-id>) [--to-vault] [--dry-run]
  move --from-page <page> [--from-folder <path>] --from-slot <n>
       [--to-page <page>] [--to-folder <path>] [--to-slot <n>] [--force] [--dry-run]
  swap --page <page> [--folder <path>] --slot-a <n> --slot-b <n>
       [--page-b <page>] [--folder-b <path>] [--dry-run]

ACTION TYPES:
  app           --exe <path> [--args <s>] [--work-dir <p>] [--proc-name <s>]
                [--class-hint <s>] [--title-hint <s>] [--toggle-minimize [bool]] [--no-window-wait [bool]]
  folder        --path <dir>
  url           --url <url>
  media         --command play_pause|next|prev|stop
  volume        --command up|down|mute [--step <u8>] [--target speaker|mic]
  audio_device  [--device-id <id> | --clear-device-id]
  hotkey        --keys <Ctrl+Shift+M|Ctrl,Shift,M> | --key <k> (repeatable)
  page          --target-page <id|index|name>
  multi         --steps-json <json-array>
  discord       --command mute|deaf|disconnect
  deck_folder   (empty tile folder; nested --folder uses slash-separated slot keys or folder ids)
  widget        --kind clock|sys_stats|now_playing|stock|data (or shorthand --type clock|sys_stats|now_playing|stock|data)
    sys_stats:  [--metrics cpu_pct,ram_pct]
    stock:      --stock <market:symbol> (e.g. ufut:NQ, energy:CL, krx:005930) | --market <m> --symbol <s>
    data:       [--rows-json <json-array>] [--interval-ms <ms>] [--confirmed [bool]]

VISUAL OPTIONS:
  --id <id> --label <text> --show-label [bool] --font-size <n> --text-color <hex>
  --bg-color <hex> | --clear-bg-color --bg-opacity <0..100> | --clear-bg-opacity
  --badge <text> | --clear-badge --accent-color <hex> | --clear-accent-color
  --icon <file-or-asset> | --clear-icon
",
        ),
        "icon" => Some(
            "\
touchdeck-cli icon <SUBCOMMAND> [OPTIONS]

SUBCOMMANDS:
  set [--page <page>] [--folder <path>] (--slot <n> | --id <tile-id>)
      (--file <image-path> | --asset <rel-path>) [--dry-run]
  clear [--page <page>] [--folder <path>] (--slot <n> | --id <tile-id>) [--dry-run]
",
        ),
        "backup" => Some(
            "\
touchdeck-cli backup <SUBCOMMAND> [OPTIONS]

SUBCOMMANDS:
  list
  create [--label <tag>] [--dry-run]
  restore <id-or-path> [--dry-run]
",
        ),
        _ => None,
    }
}

fn is_bool_value_token(tok: &str) -> bool {
    matches!(
        tok.to_ascii_lowercase().as_str(),
        "true" | "false" | "1" | "0" | "yes" | "no" | "on" | "off"
    )
}

struct RawParsed {
    positionals: Vec<String>,
    flags: HashMap<String, Vec<String>>,
}

fn parse_raw_args(args: &[String]) -> Result<RawParsed, CliError> {
    let mut positionals = Vec::new();
    let mut flags: HashMap<String, Vec<String>> = HashMap::new();
    let mut i = 0usize;
    let mut after_sep = false;

    while i < args.len() {
        let tok = &args[i];
        if after_sep {
            positionals.push(tok.clone());
            i += 1;
            continue;
        }
        if tok == "--" {
            after_sep = true;
            i += 1;
            continue;
        }
        if tok == "-h" {
            flags.entry("help".into()).or_default().push("true".into());
            i += 1;
            continue;
        }
        if tok == "-V" {
            flags.entry("version".into()).or_default().push("true".into());
            i += 1;
            continue;
        }
        if let Some(rest) = tok.strip_prefix("--") {
            if rest.is_empty() {
                return Err(CliError::usage("empty flag '--'"));
            }
            if let Some((name, val)) = rest.split_once('=') {
                flags.entry(name.to_string()).or_default().push(val.to_string());
                i += 1;
                continue;
            }
            if BOOLEAN_FLAGS.contains(&rest) {
                if let Some(next) = args.get(i + 1) {
                    if is_bool_value_token(next) {
                        flags.entry(rest.to_string()).or_default().push(next.clone());
                        i += 2;
                        continue;
                    }
                }
                flags.entry(rest.to_string()).or_default().push("true".into());
                i += 1;
                continue;
            }
            let Some(val) = args.get(i + 1) else {
                return Err(CliError::usage(format!("option --{rest} requires a value")));
            };
            flags.entry(rest.to_string()).or_default().push(val.clone());
            i += 2;
            continue;
        }
        positionals.push(tok.clone());
        i += 1;
    }

    Ok(RawParsed { positionals, flags })
}

fn flag_last_bool(flags: &HashMap<String, Vec<String>>, key: &str) -> Result<bool, CliError> {
    let Some(raw) = flags.get(key).and_then(|v| v.last()) else {
        return Ok(false);
    };
    match raw.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" | "" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(CliError::usage(format!(
            "invalid boolean for --{key}: {raw} (expected true/false)"
        ))),
    }
}

fn json_error_payload(err: &CliError) -> Value {
    json!({
        "ok": false,
        "code": err.code,
        "exitCode": err.exit_code,
        "message": err.message,
        "details": err.details,
    })
}

fn emit_json(out: &mut String, value: &Value) {
    out.push_str(&serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into()));
    out.push('\n');
}

fn execute_with_buffers(
    raw_args: &[String],
    stdout: &mut String,
    stderr: &mut String,
) -> i32 {
    let want_json = raw_args.iter().any(|a| a == "--json" || a == "--json=true");
    let parsed = match parse_raw_args(raw_args) {
        Ok(p) => p,
        Err(err) => {
            if want_json {
                emit_json(stdout, &json_error_payload(&err));
            } else {
                stderr.push_str(&format!("error [{}]: {}\n", err.code, err.message));
            }
            return err.exit_code;
        }
    };

    let json_mode = match flag_last_bool(&parsed.flags, "json") {
        Ok(v) => v,
        Err(err) => {
            stderr.push_str(&format!("error [{}]: {}\n", err.code, err.message));
            return err.exit_code;
        }
    };

    if flag_last_bool(&parsed.flags, "version").unwrap_or(false) {
        let ver = env!("CARGO_PKG_VERSION");
        if json_mode {
            emit_json(
                stdout,
                &json!({
                    "ok": true,
                    "command": "version",
                    "version": ver,
                    "configVersion": config::current_config_version(),
                }),
            );
        } else {
            stdout.push_str(&format!("touchdeck-cli {ver}\n"));
        }
        return EXIT_OK;
    }

    if flag_last_bool(&parsed.flags, "help").unwrap_or(false) || parsed.positionals.is_empty() {
        let text = parsed
            .positionals
            .first()
            .and_then(|g| group_help(g))
            .unwrap_or_else(root_help);
        if json_mode {
            emit_json(
                stdout,
                &json!({
                    "ok": true,
                    "command": "help",
                    "help": text,
                }),
            );
        } else {
            stdout.push_str(text);
        }
        return EXIT_OK;
    }

    let dry_run = match flag_last_bool(&parsed.flags, "dry-run") {
        Ok(v) => v,
        Err(err) => {
            if json_mode {
                emit_json(stdout, &json_error_payload(&err));
            } else {
                stderr.push_str(&format!("error [{}]: {}\n", err.code, err.message));
            }
            return err.exit_code;
        }
    };

    let (config_path, is_portable) = match parsed.flags.get("config").and_then(|v| v.last()) {
        Some(raw) => (PathBuf::from(raw), false),
        None => match config::resolve_default_config_path() {
            Ok(pair) => pair,
            Err(msg) => {
                let err = CliError::runtime(msg);
                if json_mode {
                    emit_json(stdout, &json_error_payload(&err));
                } else {
                    stderr.push_str(&format!("error [{}]: {}\n", err.code, err.message));
                }
                return EXIT_RUNTIME;
            }
        },
    };

    let mut local_flags = parsed.flags;
    for global in ["config", "json", "dry-run", "help", "version"] {
        local_flags.remove(global);
    }

    let group = parsed.positionals[0].as_str();
    let Some(sub) = parsed.positionals.get(1).map(String::as_str) else {
        let err = CliError::usage(format!(
            "missing subcommand for '{group}' (run `touchdeck-cli {group} --help`)"
        ));
        if json_mode {
            emit_json(stdout, &json_error_payload(&err));
        } else {
            stderr.push_str(&format!("error [{}]: {}\n", err.code, err.message));
        }
        return err.exit_code;
    };

    let rest_positionals = parsed.positionals[2..].to_vec();
    let sub_args = ParsedArgs::new(rest_positionals, local_flags);
    let ctx = ExecContext {
        config_path,
        is_portable,
        dry_run,
    };

    let result = match group {
        "config" => ops::handle_config(&ctx, sub, &sub_args),
        "page" => ops::handle_page(&ctx, sub, &sub_args),
        "tile" => ops::handle_tile(&ctx, sub, &sub_args),
        "icon" => ops::handle_icon(&ctx, sub, &sub_args),
        "backup" => ops::handle_backup(&ctx, sub, &sub_args),
        other => Err(CliError::usage(format!(
            "unknown command group '{other}' (run `touchdeck-cli --help`)"
        ))),
    };

    match result {
        Ok(outcome) => {
            if json_mode {
                let ok = outcome.exit_code == EXIT_OK;
                emit_json(
                    stdout,
                    &json!({
                        "ok": ok,
                        "command": outcome.command,
                        "dryRun": ctx.dry_run,
                        "configPath": ctx.config_path.to_string_lossy(),
                        "backupPath": outcome.backup_path,
                        "exitCode": outcome.exit_code,
                        "data": outcome.data,
                    }),
                );
            } else {
                stdout.push_str(&outcome.human);
                stdout.push('\n');
                if let Some(bak) = outcome.backup_path {
                    stdout.push_str(&format!("backup: {bak}\n"));
                }
            }
            outcome.exit_code
        }
        Err(err) => {
            if json_mode {
                emit_json(stdout, &json_error_payload(&err));
            } else {
                stderr.push_str(&format!("error [{}]: {}\n", err.code, err.message));
            }
            err.exit_code
        }
    }
}

pub fn run_args<I: IntoIterator<Item = String>>(args: I) -> i32 {
    let collected: Vec<String> = args.into_iter().collect();
    let mut stdout = String::new();
    let mut stderr = String::new();
    let code = execute_with_buffers(&collected, &mut stdout, &mut stderr);
    if !stdout.is_empty() {
        print!("{stdout}");
    }
    if !stderr.is_empty() {
        eprint!("{stderr}");
    }
    code
}

pub fn run_args_captured(args: &[&str]) -> (i32, String, String) {
    let collected: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    let mut stdout = String::new();
    let mut stderr = String::new();
    let code = execute_with_buffers(&collected, &mut stdout, &mut stderr);
    (code, stdout, stderr)
}

pub fn run_from_env() -> i32 {
    run_args(std::env::args().skip(1))
}
