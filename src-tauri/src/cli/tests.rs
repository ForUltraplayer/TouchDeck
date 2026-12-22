// @file tests.rs
// @brief Comprehensive isolated tests for touchdeck-cli CRUD, JSON envelopes, dry-run,
//        nested folders, icons, backup rotation/restore, and v0.3.6 compatibility.

use crate::cli::{backup, run_args_captured};
use crate::config::{self, ButtonAction, DeckConfig, MAX_FOLDER_DEPTH};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "touchdeck_cli_test_{name}_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_json(cfg_path: &Path, args: &[&str]) -> (i32, Value) {
    let cfg_s = cfg_path.to_string_lossy().to_string();
    let mut full = vec!["--config", cfg_s.as_str(), "--json"];
    full.extend_from_slice(args);
    let (code, stdout, stderr) = run_args_captured(&full);
    let val: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!("expected valid JSON on stdout (exit {code}): {e}\nstdout={stdout}\nstderr={stderr}")
    });
    (code, val)
}

#[test]
fn config_init_path_show_validate_and_set_work() {
    let dir = temp_dir("config_ops");
    let cfg_path = dir.join("config.json");

    let (code, path_res) = run_json(&cfg_path, &["config", "path"]);
    assert_eq!(code, 0);
    assert_eq!(path_res["ok"], true);
    assert_eq!(path_res["data"]["exists"], false);

    // Dry-run init does not create config.json
    let (code, dry) = run_json(&cfg_path, &["config", "init", "--dry-run"]);
    assert_eq!(code, 0);
    assert_eq!(dry["dryRun"], true);
    assert!(!cfg_path.exists());

    let (code, init_res) = run_json(&cfg_path, &["config", "init"]);
    assert_eq!(code, 0);
    assert_eq!(init_res["data"]["initialized"], true);
    assert!(cfg_path.exists());

    // Refuses overwrite without --force
    let (code, conflict) = run_json(&cfg_path, &["config", "init"]);
    assert_eq!(code, 5);
    assert_eq!(conflict["code"], "CONFLICT");

    let (code, show_res) = run_json(&cfg_path, &["config", "show", "--section", "grid"]);
    assert_eq!(code, 0);
    assert_eq!(show_res["data"]["columns"], 5);

    let (code, set_res) = run_json(
        &cfg_path,
        &[
            "config",
            "set",
            "--columns",
            "6",
            "--rows",
            "3",
            "--button-style",
            "glass",
            "--language",
            "ko",
            "--locked",
            "true",
        ],
    );
    assert_eq!(code, 0);
    assert!(set_res["backupPath"].as_str().is_some());
    assert_eq!(set_res["data"]["grid"]["columns"], 6);
    assert_eq!(set_res["data"]["grid"]["rows"], 3);
    assert_eq!(set_res["data"]["theme"]["buttonStyle"], "glass");
    assert_eq!(set_res["data"]["language"], "ko");
    assert_eq!(set_res["data"]["window"]["locked"], true);

    let (code, val_res) = run_json(&cfg_path, &["config", "validate"]);
    assert_eq!(code, 0);
    assert_eq!(val_res["data"]["valid"], true);

    // Invalid stock fails validation with exit 3
    let (_, mut cfg) = config::read_config_raw_at(&cfg_path).unwrap();
    cfg.pages[0].slots.insert(
        "0".into(),
        serde_json::from_value(json!({
            "id": "bad-stock", "label": "bad", "showLabel": true, "fontSize": 13,
            "textColor": "#FFFFFF", "bgColor": null, "bgOpacity": null, "iconPath": null,
            "action": { "type": "widget", "kind": "stock", "market": "ufut", "symbol": "BAD" }
        }))
        .unwrap(),
    );
    config::write_config_atomic_at(&cfg_path, &cfg).unwrap();
    let (code, bad_val) = run_json(&cfg_path, &["config", "validate"]);
    assert_eq!(code, 3);
    assert_eq!(bad_val["ok"], false);
    assert_eq!(bad_val["data"]["errorCount"], 1);

    // Corrupt JSON returns exit 3 and is never overwritten or reset
    fs::write(&cfg_path, "{corrupt json").unwrap();
    let (code, corrupt) = run_json(&cfg_path, &["config", "validate"]);
    assert_eq!(code, 3);
    assert_eq!(corrupt["code"], "VALIDATION_ERROR");
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), "{corrupt json");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn page_crud_remaps_page_actions_and_active_page() {
    let dir = temp_dir("page_ops");
    let cfg_path = dir.join("config.json");
    assert_eq!(run_json(&cfg_path, &["config", "init"]).0, 0);

    let (code, added) = run_json(
        &cfg_path,
        &["page", "add", "Trading", "--id", "page-trade", "--set-active"],
    );
    assert_eq!(code, 0);
    assert_eq!(added["data"]["index"], 2);
    assert_eq!(added["data"]["activePage"], 2);

    // Add a page action targeting index 2 inside a folder on page 0 and another in vault.
    let (code, _) = run_json(
        &cfg_path,
        &["tile", "add", "--page", "0", "--slot", "0", "--type", "deck_folder", "--id", "fld-nav", "--label", "Nav"],
    );
    assert_eq!(code, 0);
    let (code, _) = run_json(
        &cfg_path,
        &[
            "tile", "add", "--page", "0", "--folder", "fld-nav", "--slot", "0",
            "--type", "page", "--target-page", "page-trade", "--label", "GoTrade",
        ],
    );
    assert_eq!(code, 0);

    // Rename page-trade
    let (code, renamed) = run_json(&cfg_path, &["page", "rename", "page-trade", "Markets"]);
    assert_eq!(code, 0);
    assert_eq!(renamed["data"]["newName"], "Markets");

    // Move page 2 to index 0 -> GoTrade should remap 2 -> 0, activePage 2 -> 0
    let (code, moved) = run_json(&cfg_path, &["page", "move", "page-trade", "--to", "0"]);
    assert_eq!(code, 0);
    assert_eq!(moved["data"]["activePage"], 0);

    let (_, cfg) = config::read_config_raw_at(&cfg_path).unwrap();
    assert_eq!(cfg.pages[0].id, "page-trade");
    let ButtonAction::DeckFolder { slots, .. } = &cfg.pages[1].slots["0"].action else {
        panic!("expected deck_folder");
    };
    assert!(matches!(slots["0"].action, ButtonAction::Page { page_index: 0 }));

    // Set active page by name
    let (code, set_act) = run_json(&cfg_path, &["page", "set-active", "Markets"]);
    assert_eq!(code, 0);
    assert_eq!(set_act["data"]["activePage"], 0);

    // Remove pages until one remains, then confirm refusal (exit 5)
    assert_eq!(run_json(&cfg_path, &["page", "remove", "2"]).0, 0);
    assert_eq!(run_json(&cfg_path, &["page", "remove", "1"]).0, 0);
    let (code, last_err) = run_json(&cfg_path, &["page", "remove", "0"]);
    assert_eq!(code, 5);
    assert_eq!(last_err["code"], "CONFLICT");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tile_crud_covers_all_action_variants_and_nested_folders() {
    let dir = temp_dir("tile_ops");
    let cfg_path = dir.join("config.json");
    assert_eq!(run_json(&cfg_path, &["config", "init"]).0, 0);

    let cases: &[&[&str]] = &[
        &[
            "tile", "add", "--page", "0", "--slot", "0", "--type", "app", "--id", "t-app",
            "--label", "Tapo", "--exe", "C:\\tools\\tapo.exe", "--args", "--toggle",
            "--work-dir", "C:\\tools", "--proc-name", "tapo", "--class-hint", "TapoWnd",
            "--title-hint", "Tapo", "--toggle-minimize", "false", "--no-window-wait", "true",
        ],
        &["tile", "add", "--page", "0", "--slot", "1", "--type", "folder", "--path", "C:\\Temp", "--label", "Temp"],
        &["tile", "add", "--page", "0", "--slot", "2", "--type", "url", "--url", "https://example.com", "--label", "Web"],
        &["tile", "add", "--page", "0", "--slot", "3", "--type", "media", "--command", "play_pause", "--label", "Play"],
        &["tile", "add", "--page", "0", "--slot", "4", "--type", "volume", "--command", "up", "--step", "10", "--target", "speaker"],
        &["tile", "add", "--page", "0", "--slot", "5", "--type", "audio_device", "--device-id", "dev-1"],
        &["tile", "add", "--page", "0", "--slot", "6", "--type", "hotkey", "--keys", "Ctrl+Shift+M"],
        &["tile", "add", "--page", "0", "--slot", "7", "--type", "page", "--target-page", "1"],
        &[
            "tile", "add", "--page", "0", "--slot", "8", "--type", "multi",
            "--steps-json", r#"[{"action":{"type":"media","command":"next"},"delayMs":150}]"#,
        ],
        &["tile", "add", "--page", "0", "--slot", "9", "--type", "discord", "--command", "mute"],
        &["tile", "add", "--page", "0", "--slot", "10", "--type", "clock", "--label", "Clock"],
        &["tile", "add", "--page", "0", "--slot", "11", "--type", "sys_stats", "--metrics", "cpu_pct,gpu_pct"],
        &["tile", "add", "--page", "0", "--slot", "12", "--type", "now_playing"],
        &["tile", "add", "--page", "0", "--slot", "13", "--type", "stock", "--id", "t-nq", "--stock", "ufut:NQ"],
        &["tile", "add", "--page", "0", "--slot", "14", "--type", "stock", "--id", "t-cl", "--stock", "energy:CL"],
        &[
            "tile", "add", "--page", "0", "--slot", "15", "--type", "data",
            "--rows-json", r#"[{"label":"T","url":"http://127.0.0.1:8085/data.json","pointer":"/value"}]"#,
            "--interval-ms", "5000", "--confirmed", "true",
        ],
        &["tile", "add", "--page", "0", "--slot", "16", "--type", "deck_folder", "--id", "t-folder", "--label", "Tools"],
    ];
    for args in cases {
        let (code, res) = run_json(&cfg_path, args);
        assert_eq!(code, 0, "failed for {args:?}: {res}");
    }

    // Slot conflict without --force
    let (code, clash) = run_json(&cfg_path, &["tile", "add", "--page", "0", "--slot", "0", "--type", "url", "--url", "https://x"]);
    assert_eq!(code, 5);
    assert_eq!(clash["code"], "CONFLICT");

    // Partial update preserves untouched app fields
    let (code, upd) = run_json(
        &cfg_path,
        &["tile", "update", "--id", "t-app", "--toggle-minimize", "true", "--label", "Tapo2"],
    );
    assert_eq!(code, 0);
    assert_eq!(upd["data"]["item"]["label"], "Tapo2");
    assert_eq!(upd["data"]["item"]["action"]["noWindowWait"], true);
    assert_eq!(upd["data"]["item"]["action"]["toggleMinimize"], true);
    assert_eq!(upd["data"]["item"]["action"]["procName"], "tapo");
    assert_eq!(upd["data"]["item"]["action"]["args"], "--toggle");

    // Nested folder tile operations (2 levels deep)
    assert_eq!(
        run_json(
            &cfg_path,
            &["tile", "add", "--page", "0", "--folder", "16", "--slot", "0", "--type", "deck_folder", "--id", "t-sub", "--label", "Sub"],
        )
        .0,
        0
    );
    assert_eq!(
        run_json(
            &cfg_path,
            &["tile", "add", "--page", "0", "--folder", "t-folder/t-sub", "--slot", "3", "--type", "stock", "--id", "t-krx", "--stock", "krx:005930"],
        )
        .0,
        0
    );

    // Recursive list finds nested tiles
    let (code, list_res) = run_json(&cfg_path, &["tile", "list", "--page", "0", "--recursive"]);
    assert_eq!(code, 0);
    assert_eq!(list_res["data"]["count"], 19);

    // Get nested tile by id across all pages
    let (code, get_res) = run_json(&cfg_path, &["tile", "get", "--id", "t-krx"]);
    assert_eq!(code, 0);
    assert_eq!(get_res["data"]["folder"], "16/0");
    assert_eq!(get_res["data"]["item"]["action"]["symbol"], "005930");

    // Moving a folder into itself fails with conflict (exit 5)
    let (code, self_nest) = run_json(
        &cfg_path,
        &["tile", "move", "--from-page", "0", "--from-slot", "16", "--to-page", "0", "--to-folder", "16/0"],
    );
    assert_eq!(code, 5);
    assert_eq!(self_nest["code"], "CONFLICT");

    // Move and swap
    assert_eq!(
        run_json(&cfg_path, &["tile", "move", "--from-page", "0", "--from-slot", "13", "--to-page", "0", "--to-slot", "17"]).0,
        0
    );
    assert_eq!(
        run_json(&cfg_path, &["tile", "swap", "--page", "0", "--slot-a", "14", "--slot-b", "17"]).0,
        0
    );
    let (_, after_swap) = run_json(&cfg_path, &["tile", "get", "--page", "0", "--slot", "14"]);
    assert_eq!(after_swap["data"]["item"]["id"], "t-nq");

    // Remove to vault
    let (code, rm_res) = run_json(&cfg_path, &["tile", "remove", "--id", "t-cl", "--to-vault"]);
    assert_eq!(code, 0);
    assert_eq!(rm_res["data"]["movedToVault"], true);

    let (code, val_res) = run_json(&cfg_path, &["config", "validate"]);
    assert_eq!(code, 0);
    assert_eq!(val_res["data"]["valid"], true);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn folder_depth_limit_is_enforced_by_cli() {
    let dir = temp_dir("depth");
    let cfg_path = dir.join("config.json");
    assert_eq!(run_json(&cfg_path, &["config", "init"]).0, 0);

    let mut path = String::new();
    for depth in 0..MAX_FOLDER_DEPTH {
        let mut args = vec!["tile", "add", "--page", "0", "--slot", "0", "--type", "deck_folder"];
        if !path.is_empty() {
            args.push("--folder");
            args.push(&path);
        }
        let (code, res) = run_json(&cfg_path, &args);
        assert_eq!(code, 0, "depth {depth} should succeed: {res}");
        path = if path.is_empty() {
            "0".into()
        } else {
            format!("{path}/0")
        };
    }

    let (code, too_deep) = run_json(
        &cfg_path,
        &["tile", "add", "--page", "0", "--folder", &path, "--slot", "0", "--type", "deck_folder"],
    );
    assert_eq!(code, 5);
    assert_eq!(too_deep["code"], "CONFLICT");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn icon_set_dry_run_copy_and_clear_work() {
    let dir = temp_dir("icon_ops");
    let cfg_path = dir.join("config.json");
    let sample_png = dir.join("sample.png");
    // Minimal valid 1x1 PNG bytes
    fs::write(
        &sample_png,
        [
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D,
            0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
            0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00,
            0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
            0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
            0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ],
    )
    .unwrap();
    let sample_s = sample_png.to_string_lossy().to_string();

    assert_eq!(run_json(&cfg_path, &["config", "init"]).0, 0);
    assert_eq!(
        run_json(&cfg_path, &["tile", "add", "--page", "0", "--slot", "0", "--id", "t-icon", "--type", "url", "--url", "https://example.com"]).0,
        0
    );

    // Dry-run does not create assets directory or copy files
    let (code, dry) = run_json(&cfg_path, &["icon", "set", "--id", "t-icon", "--file", &sample_s, "--dry-run"]);
    assert_eq!(code, 0);
    assert_eq!(dry["data"]["copied"], false);
    assert!(!dir.join("assets").exists());

    let (code, applied) = run_json(&cfg_path, &["icon", "set", "--id", "t-icon", "--file", &sample_s]);
    assert_eq!(code, 0);
    let icon_rel = applied["data"]["iconPath"].as_str().unwrap();
    assert!(icon_rel.starts_with("assets/"));
    assert!(dir.join(icon_rel).is_file());

    let (code, cleared) = run_json(&cfg_path, &["icon", "clear", "--id", "t-icon"]);
    assert_eq!(code, 0);
    assert_eq!(cleared["data"]["previousIconPath"], icon_rel);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn backup_create_list_rotation_restore_and_secret_preservation() {
    let dir = temp_dir("backup_ops");
    let cfg_path = dir.join("config.json");
    assert_eq!(run_json(&cfg_path, &["config", "init"]).0, 0);

    // Simulate an encrypted discord_secrets.dat next to config.json; CLI must never delete it.
    let secrets_path = dir.join(config::DISCORD_SECRETS_FILE);
    fs::write(&secrets_path, b"dpapi-placeholder").unwrap();

    // Put plaintext legacy secrets into config.json to verify backups strip them.
    let mut legacy: Value = serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
    legacy["discord"] = json!({
        "clientId": "cid",
        "clientSecret": "super-secret-value",
        "accessToken": "tok-secret"
    });
    fs::write(&cfg_path, serde_json::to_vec_pretty(&legacy).unwrap()).unwrap();

    let (code, created) = run_json(&cfg_path, &["backup", "create", "--label", "before-edit"]);
    assert_eq!(code, 0);
    let backup_id = created["data"]["id"].as_str().unwrap().to_string();
    let backup_text = fs::read_to_string(created["data"]["path"].as_str().unwrap()).unwrap();
    assert!(!backup_text.contains("super-secret-value"));
    assert!(!backup_text.contains("tok-secret"));

    // Modify config, dry-run restore, then real restore
    assert_eq!(run_json(&cfg_path, &["page", "rename", "0", "Changed"]).0, 0);
    let (code, dry) = run_json(&cfg_path, &["backup", "restore", &backup_id, "--dry-run"]);
    assert_eq!(code, 0);
    assert_eq!(dry["data"]["restored"], false);
    let (_, still_changed) = config::read_config_raw_at(&cfg_path).unwrap();
    assert_eq!(still_changed.pages[0].name, "Changed");

    let (code, restored) = run_json(&cfg_path, &["backup", "restore", &backup_id]);
    assert_eq!(code, 0);
    assert_eq!(restored["data"]["restored"], true);
    assert!(restored["backupPath"].as_str().unwrap().contains("before-restore"));
    let (_, after_restore) = config::read_config_raw_at(&cfg_path).unwrap();
    assert_ne!(after_restore.pages[0].name, "Changed");
    assert_eq!(fs::read(&secrets_path).unwrap(), b"dpapi-placeholder");

    // Verify auto-backup rotation keeps at most MAX_AUTO_BACKUPS while preserving manual backup.
    for _ in 0..(backup::MAX_AUTO_BACKUPS + 4) {
        backup::create_backup(&cfg_path, "auto", None).unwrap();
    }
    let (code, listed) = run_json(&cfg_path, &["backup", "list"]);
    assert_eq!(code, 0);
    let arr = listed["data"]["backups"].as_array().unwrap();
    let auto_count = arr.iter().filter(|b| b["kind"] == "auto").count();
    let manual_count = arr.iter().filter(|b| b["kind"] == "manual").count();
    assert_eq!(auto_count, backup::MAX_AUTO_BACKUPS);
    assert_eq!(manual_count, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn v0_3_6_config_remains_compatible_after_cli_edit() {
    let dir = temp_dir("v036_cli");
    let cfg_path = dir.join("config.json");

    let mut legacy = serde_json::to_value(DeckConfig::default()).unwrap();
    legacy["version"] = 1.into();
    let future_action = json!({
        "type": "deck_carousel",
        "name": "Future",
        "slots": {
            "0": {
                "id": "f0", "label": "u", "showLabel": true, "fontSize": 13,
                "textColor": "#FFFFFF", "bgColor": null, "bgOpacity": null, "iconPath": null,
                "action": { "type": "url", "url": "https://example.com" }
            }
        }
    });
    legacy["pages"][0]["slots"]["3"] = json!({
        "id": "future-tile", "label": "Future", "showLabel": true, "fontSize": 13,
        "textColor": "#FFFFFF", "bgColor": null, "bgOpacity": null, "iconPath": null,
        "action": future_action
    });
    legacy["pages"][0]["slots"]["4"] = json!({
        "id": "data-tile", "label": "Temp", "showLabel": true, "fontSize": 13,
        "textColor": "#FFFFFF", "bgColor": null, "bgOpacity": null, "iconPath": null,
        "action": {
            "type": "widget", "kind": "data", "metrics": [], "confirmed": true,
            "intervalMs": 5000, "rows": [{ "label": "CPU", "url": "http://127.0.0.1:8085/s", "pointer": "/value" }]
        }
    });
    fs::write(&cfg_path, serde_json::to_vec_pretty(&legacy).unwrap()).unwrap();

    // Validate succeeds with a warning about the preserved unsupported action.
    let (code, val_res) = run_json(&cfg_path, &["config", "validate"]);
    assert_eq!(code, 0);
    assert_eq!(val_res["data"]["errorCount"], 0);
    assert!(val_res["data"]["warningCount"].as_u64().unwrap() >= 1);

    // Adding a tile preserves the future action and data tile untouched.
    let (code, _) = run_json(&cfg_path, &["tile", "add", "--page", "0", "--slot", "0", "--type", "url", "--url", "https://touchdeck.local"]);
    assert_eq!(code, 0);

    let disk: Value = serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
    assert_eq!(disk["pages"][0]["slots"]["3"]["action"], future_action);
    assert_eq!(disk["pages"][0]["slots"]["4"]["action"]["confirmed"], true);
    assert_eq!(disk["version"], config::current_config_version());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_returns_structured_json_errors_for_usage_and_missing_targets() {
    let dir = temp_dir("errors");
    let cfg_path = dir.join("config.json");

    let (code, usage_err) = run_json(&cfg_path, &["unknown-group"]);
    assert_eq!(code, 2);
    assert_eq!(usage_err["ok"], false);
    assert_eq!(usage_err["code"], "USAGE_ERROR");

    let (code, missing_cfg) = run_json(&cfg_path, &["page", "list"]);
    assert_eq!(code, 4);
    assert_eq!(missing_cfg["ok"], false);
    assert_eq!(missing_cfg["code"], "NOT_FOUND");

    assert_eq!(run_json(&cfg_path, &["config", "init"]).0, 0);
    let (code, missing_tile) = run_json(&cfg_path, &["tile", "get", "--id", "no-such-tile"]);
    assert_eq!(code, 4);
    assert_eq!(missing_tile["code"], "NOT_FOUND");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn validate_reports_hotkey_keys_that_cannot_be_sent() {
    let dir = temp_dir("hotkey_keys");
    let cfg_path = dir.join("config.json");
    assert_eq!(run_json(&cfg_path, &["config", "init"]).0, 0);
    let add = |slot: &str, args: &[&str]| {
        let mut full = vec!["tile", "add", "--page", "0", "--slot", slot];
        full.extend_from_slice(args);
        assert_eq!(run_json(&cfg_path, &full).0, 0);
    };

    add("0", &["--type", "hotkey", "--keys", "Ctrl+Shift+1"]);
    add("1", &["--type", "hotkey", "--keys", "Ctrl+F13"]);
    add("2", &["--type", "hotkey", "--key", "Ctrl", "--key", "NumAdd"]);
    let (code, res) = run_json(&cfg_path, &["config", "validate"]);
    assert_eq!((code, &res["data"]["errorCount"]), (0, &json!(0)), "{res}");

    // What 0.5.0 recorded for Ctrl+Shift+1, on its own and as a multi step
    add("3", &["--type", "hotkey", "--keys", "Ctrl+Shift+!"]);
    add("4", &[
        "--type", "multi", "--steps-json",
        r#"[{"action":{"type":"hotkey","keys":["Ctrl","?","Process"]},"delayMs":0}]"#,
    ]);
    let (code, res) = run_json(&cfg_path, &["config", "validate"]);
    assert_eq!(code, 3);
    let issues: Vec<(&str, &str)> = res["data"]["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["path"].as_str().unwrap(), i["message"].as_str().unwrap()))
        .collect();
    assert_eq!(
        issues,
        [
            ("pages[0].slots.3.action.keys", "unsupported hotkey keys: !"),
            ("pages[0].slots.4.action.steps[0].action.keys", "unsupported hotkey keys: ?, Process"),
        ]
    );
    // Reading a config with such keys leaves them as they are
    let (_, tile) = run_json(&cfg_path, &["tile", "get", "--page", "0", "--slot", "3"]);
    assert!(tile.to_string().contains(r#"["Ctrl","Shift","!"]"#), "{tile}");
    let _ = fs::remove_dir_all(dir);
}
