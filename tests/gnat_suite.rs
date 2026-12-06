//! Comprehensive test suite for `gnat-rs`, porting all Go tests from `/tmp/galaxy-io-src/gnat`
//! (`seeder_test.go`, `json_test.go`, `json_preview_test.go`, `kv_detail_test.go`, `preview_test.go`)
//! plus unit and `TestBackend` UI integration tests across all modules and views.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use galaxy_tui_core::{DEFAULT_THEME, resolve_theme, theme_names};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::json;

use gnat_rs::command::{
    CommandContext, expand_cmd, inject_connection_flags, shell_quote, split_args,
};
use gnat_rs::config::{Bookmark, CommandConfig, CommandOutputType, Config, ConnectionConfig};
use gnat_rs::eval::{
    evaluate_jsonpath, evaluate_jsonpath_or_pipeline, format_bytes, format_json_pretty,
    format_number, format_preview_payload, is_pipeline_expr, marshal_display_json, mini_sparkline,
    parse_bytes, parse_duration, parse_optional_i64, parse_pipeline,
};
use gnat_rs::nats::{
    KVEntry, KVOperation, LiveMessage, MockProvider, Provider, RawMessage, long_kv_test_value,
    subject_matches,
};
use gnat_rs::ui::views::{
    KvDetailView, MessageBrowserView, MessageMonitorView, filter_messages, order_kv_keys,
    strip_wildcard,
};
use gnat_rs::ui::{
    ActiveModal, ActiveView, App, MasterDetailLayout, ScrollTextView, ScrollableDiffViewer,
    escape_dynamic_text, handle_master_detail_preview, handle_text_view_scroll,
};

fn render_buffer_to_string(terminal: &Terminal<TestBackend>) -> String {
    let buf = terminal.backend().buffer();
    let area = buf.area;
    let mut rendered = String::new();
    for y in 0..area.height {
        let mut line = String::new();
        for x in 0..area.width {
            line.push_str(buf[(x, y)].symbol());
        }
        rendered.push_str(line.trim_end_matches(' '));
        rendered.push('\n');
    }
    rendered
}

// ── 1. Port of cmd/seeder/seeder_test.go ───────────────────────────────────

#[test]
fn test_long_kv_test_value() {
    let value = long_kv_test_value();
    let parsed: Result<serde_json::Value, _> = serde_json::from_str(&value);
    assert!(parsed.is_ok(), "long_kv_test_value returned invalid JSON");
    assert!(
        value.len() >= 10_000,
        "long_kv_test_value returned only {} bytes",
        value.len()
    );
}

// ── 2. Port of internal/view/json_test.go ──────────────────────────────────

#[test]
fn test_marshal_display_json() {
    let mut value = HashMap::new();
    value.insert("regex", "(?<name>a&b>)\\d+\n\"quoted\"");

    for indent in ["", "  "] {
        let data = marshal_display_json(&value, indent).unwrap();
        let text = String::from_utf8(data.clone()).unwrap();
        assert!(
            text.contains("(?<name>a&b>)"),
            "HTML characters were escaped: {text}"
        );
        assert!(
            !(text.ends_with('\n') || indent.is_empty() && text.contains('\n')),
            "unexpected newline in serialized output: {text:?}"
        );
        let decoded: HashMap<String, String> = serde_json::from_slice(&data).unwrap();
        assert_eq!(decoded["regex"], value["regex"]);
    }
}

#[test]
fn test_format_json_pretty_preserves_content() {
    let input = r#"{"z":"(?<name>a&b>)","large":9007199254740993,"escaped":"\u003c","a":1e+09}"#;
    let want = "{\n  \"z\": \"(?<name>a&b>)\",\n  \"large\": 9007199254740993,\n  \"escaped\": \"\\u003c\",\n  \"a\": 1e+09\n}";
    let got = format_json_pretty(input);
    assert_eq!(got, want);

    for invalid in ["", "not JSON <>&", r#"{"invalid":"#] {
        assert_eq!(format_json_pretty(invalid), invalid);
    }
}

#[test]
fn test_format_preview_payload() {
    let input = br#"{"items":[{"name":"example"}]}"#;
    let want = "{\n  \"items\": [\n    {\n      \"name\": \"example\"\n    }\n  ]\n}";
    assert_eq!(format_preview_payload(input), want);

    let plain = b"  plain [text]  \n";
    assert_eq!(format_preview_payload(plain), "  plain [text]  \n");
}

#[test]
fn test_json_query_results_preserve_html_characters() {
    let data = br#"{"regex":"(?<name>a&b>)"}"#;
    let want = r#""(?<name>a&b>)""#;

    let got = evaluate_jsonpath(data, ".regex").unwrap();
    assert_eq!(got, want);

    let pipeline = parse_pipeline(".regex").unwrap();
    let got_pipe = pipeline.execute(data).unwrap();
    assert_eq!(got_pipe, want);
}

// ── 3. Port of internal/view/json_preview_test.go ──────────────────────────

#[test]
fn test_json_preview_indentation() {
    let payload = r#"{"items":[{"name":"example"}]}"#;
    let want = "{\n  \"items\": [\n    {\n      \"name\": \"example\"\n    }\n  ]\n}";
    let theme = resolve_theme(DEFAULT_THEME);

    for pane in ["kv", "stream browser", "stream monitor"] {
        let backend = TestBackend::new(80, 40);
        let mut terminal = Terminal::new(backend).unwrap();

        match pane {
            "kv" => {
                let mut kd = KvDetailView::new("config");
                kd.render_value(&KVEntry {
                    bucket: "config".to_string(),
                    key: "test".to_string(),
                    value: payload.as_bytes().to_vec(),
                    revision: 1,
                    created: Utc::now(),
                    operation: KVOperation::Put,
                });
                terminal
                    .draw(|f| kd.value_view.render(f, f.area(), None, &theme))
                    .unwrap();
            }
            "stream browser" => {
                let mut mb = MessageBrowserView::new("ORDERS");
                mb.messages = vec![RawMessage {
                    subject: "orders.created".to_string(),
                    sequence: 1,
                    data: payload.as_bytes().to_vec(),
                    headers: HashMap::new(),
                    time: Utc::now(),
                }];
                mb.render_preview(1);
                terminal
                    .draw(|f| mb.preview.render(f, f.area(), None, &theme))
                    .unwrap();
            }
            "stream monitor" => {
                let mut mm = MessageMonitorView::new();
                mm.filtered = vec![LiveMessage {
                    subject: "orders.created".to_string(),
                    data: payload.as_bytes().to_vec(),
                    headers: HashMap::new(),
                    timestamp: Utc::now(),
                    sequence: 1,
                    stream: "ORDERS".to_string(),
                }];
                mm.render_preview(0);
                terminal
                    .draw(|f| mm.preview.render(f, f.area(), None, &theme))
                    .unwrap();
            }
            _ => unreachable!(),
        }

        let rendered = render_buffer_to_string(&terminal);
        assert!(
            rendered.contains(want),
            "pane {pane} preview does not show indented JSON:\n{rendered}"
        );
    }
}

// ── 4. Port of internal/view/kv_detail_test.go ─────────────────────────────

#[test]
fn test_render_kv_value_preserves_content() {
    for input in [
        r#"{"regex":"(?<name>a&b>)","large":9007199254740993}"#,
        "  plain <>& text  ",
    ] {
        let mut kd = KvDetailView::new("config");
        kd.render_value(&KVEntry {
            bucket: "config".to_string(),
            key: "test".to_string(),
            value: input.as_bytes().to_vec(),
            revision: 1,
            created: Utc::now(),
            operation: KVOperation::Put,
        });
        let got = kd.value_view.get_text();
        if input.starts_with('{') {
            assert!(
                got.contains(r#""regex": "(?<name>a&b>)""#) && got.contains("9007199254740993"),
                "JSON content changed: {got}"
            );
        } else {
            assert!(got.ends_with(input), "plain text changed: {got:?}");
        }
    }
}

#[test]
fn test_order_kv_keys() {
    let keys = vec![
        "orders.updated".to_string(),
        "accounts.created".to_string(),
        "orders.created".to_string(),
    ];

    let got = order_kv_keys(&keys, true);
    let want = vec![
        "accounts.created".to_string(),
        "orders.created".to_string(),
        "orders.updated".to_string(),
    ];
    assert_eq!(got, want);
    assert_eq!(
        keys[0], "orders.updated",
        "order_kv_keys modified its input"
    );

    let got_source = order_kv_keys(&keys, false);
    assert_eq!(got_source, keys);
}

// ── 5. Port of internal/view/preview_test.go ───────────────────────────────

#[test]
fn test_escape_dynamic_text() {
    let got = escape_dynamic_text(r#"{"items":[]}"#);
    assert_eq!(got, r#"{"items":[[]}"#);
}

#[test]
fn test_handle_text_view_scroll() {
    let mut view = ScrollTextView::new().set_scrollable(true);
    view.set_text("one\ntwo\nthree");
    view.focus();

    assert!(handle_text_view_scroll(
        &mut view,
        KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)
    ));
    let (row, _) = view.get_scroll_offset();
    assert_eq!(row, 1);

    assert!(handle_text_view_scroll(
        &mut view,
        KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE)
    ));
    let (row, _) = view.get_scroll_offset();
    assert_eq!(row, 0);
}

#[test]
fn test_handle_master_detail_preview() {
    let mut view = ScrollTextView::new().set_scrollable(true);
    view.set_text("one\ntwo\nthree");
    let mut layout = MasterDetailLayout::new(50);

    assert!(handle_master_detail_preview(
        &mut layout,
        &mut view,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
    ));
    assert!(!layout.is_master_focused(), "master pane remained focused");
    assert!(view.has_focus(), "preview did not receive focus");

    assert!(handle_master_detail_preview(
        &mut layout,
        &mut view,
        KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)
    ));
    let (row, _) = view.get_scroll_offset();
    assert_eq!(row, 1);
}

// ── 6. Eval Engine: JSONPath, Pipeline (all 14 stages), and Parse ──────────

#[test]
fn test_jsonpath_and_all_14_pipeline_stages() {
    let sample = br#"{
        "order_id": "ORD-000001",
        "customer": {"name": "Alice", "tier": "gold"},
        "items": [
            {"sku": "B-200", "price": 30.0, "active": true},
            {"sku": "A-100", "price": 10.0, "active": true},
            {"sku": "C-300", "price": 5.0, "active": false}
        ],
        "tags": ["fast", "priority", "fast"],
        "nested_arr": [[1, 2], [3, 4]]
    }"#;

    assert_eq!(
        evaluate_jsonpath(sample, ".customer.name").unwrap(),
        r#""Alice""#
    );
    assert_eq!(
        evaluate_jsonpath(sample, ".items[0].sku").unwrap(),
        r#""B-200""#
    );
    assert_eq!(
        evaluate_jsonpath(sample, ".items[*].sku").unwrap(),
        "[\n  \"B-200\",\n  \"A-100\",\n  \"C-300\"\n]"
    );

    // Chained pipeline: .items | select(.active == true and .price >= 10) | sort_by(.price) | map(.sku)
    let p = parse_pipeline(
        ".items | select(.active == true and .price >= 10) | sort_by(.price) | map(.sku)",
    )
    .unwrap();
    assert_eq!(
        p.execute(sample).unwrap(),
        "[\n  \"A-100\",\n  \"B-200\"\n]"
    );

    // unique, sort, reverse, first, last, length
    assert_eq!(
        evaluate_jsonpath_or_pipeline(sample, ".tags | unique | sort").unwrap(),
        "[\n  \"fast\",\n  \"priority\"\n]"
    );
    assert_eq!(
        evaluate_jsonpath_or_pipeline(sample, ".tags | unique | sort | reverse").unwrap(),
        "[\n  \"priority\",\n  \"fast\"\n]"
    );
    assert_eq!(
        evaluate_jsonpath_or_pipeline(sample, ".items | map(.sku) | first(2)").unwrap(),
        "[\n  \"B-200\",\n  \"A-100\"\n]"
    );
    assert_eq!(
        evaluate_jsonpath_or_pipeline(sample, ".items | map(.sku) | last(1)").unwrap(),
        "[\n  \"C-300\"\n]"
    );
    assert_eq!(
        evaluate_jsonpath_or_pipeline(sample, ".items | length").unwrap(),
        "3"
    );

    // flatten, keys, values, group_by
    assert_eq!(
        evaluate_jsonpath_or_pipeline(sample, ".nested_arr | flatten").unwrap(),
        "[\n  1,\n  2,\n  3,\n  4\n]"
    );
    assert_eq!(
        evaluate_jsonpath_or_pipeline(sample, ".customer | keys").unwrap(),
        "[\n  \"name\",\n  \"tier\"\n]"
    );
    assert_eq!(
        evaluate_jsonpath_or_pipeline(sample, ".customer | values").unwrap(),
        "[\n  \"Alice\",\n  \"gold\"\n]"
    );
    let grouped = evaluate_jsonpath_or_pipeline(sample, ".items | group_by(.active)").unwrap();
    assert!(grouped.contains("B-200") && grouped.contains("C-300"));
    assert!(is_pipeline_expr(".items | length"));
}

#[test]
fn test_parse_helpers_and_sparkline() {
    assert_eq!(parse_bytes("").unwrap(), -1);
    assert_eq!(parse_bytes("1KB").unwrap(), 1024);
    assert_eq!(parse_bytes("2MB").unwrap(), 2 * 1024 * 1024);
    assert_eq!(parse_bytes("1GB").unwrap(), 1024 * 1024 * 1024);
    assert_eq!(
        parse_duration("7d").unwrap(),
        Duration::from_secs(7 * 86400)
    );
    assert_eq!(parse_duration("1h30m").unwrap(), Duration::from_secs(5400));
    assert_eq!(parse_optional_i64("").unwrap(), -1);
    assert_eq!(parse_optional_i64("500").unwrap(), 500);
    assert_eq!(format_bytes(1536), "1.5 KB");
    assert_eq!(format_number(2500), "2.5K");
    let spark = mini_sparkline(&[1.0, 5.0, 10.0, 20.0], 4);
    assert_eq!(spark.chars().count(), 4);
}

// ── 7. Config & Command Expansion ──────────────────────────────────────────

#[test]
fn test_config_and_command_expansion() {
    let mut cfg = Config::default_config();
    assert_eq!(cfg.theme, DEFAULT_THEME);
    assert_eq!(theme_names().len(), 26);

    cfg.save_profile(
        "staging",
        ConnectionConfig {
            url: "nats://staging:4222".to_string(),
            ..ConnectionConfig::default()
        },
    );
    assert_eq!(cfg.list_profiles(), vec!["default", "staging"]);
    assert!(cfg.delete_profile("default").is_err());

    let bm = Bookmark {
        resource_type: "stream".to_string(),
        name: "ORDERS".to_string(),
        stream: String::new(),
    };
    assert!(cfg.add_bookmark(bm.clone()));
    assert!(!cfg.add_bookmark(bm.clone()));
    assert!(cfg.remove_bookmark_match(&bm));

    cfg.commands.insert(
        "info".to_string(),
        CommandConfig {
            description: "Stream info".to_string(),
            cmd: "nats stream info {stream} {1}".to_string(),
            output: CommandOutputType::Json,
            confirm: false,
        },
    );

    let ctx = CommandContext {
        stream: "ORDERS".to_string(),
        server_url: "nats://localhost:4222".to_string(),
        credentials: "/tmp/user.creds".to_string(),
        args: vec!["--json".to_string()],
        ..CommandContext::default()
    };
    let expanded = expand_cmd("nats stream info {stream} {1}", &ctx).unwrap();
    assert_eq!(expanded, "nats stream info 'ORDERS' '--json'");
    let injected = inject_connection_flags(&expanded, &ctx);
    assert!(injected.contains("--server \"nats://localhost:4222\""));
    assert!(injected.contains("--creds \"/tmp/user.creds\""));

    assert_eq!(shell_quote("a'b"), "'a'\\''b'");
    assert_eq!(
        split_args(r#"pub "orders.created" 'hello world'"#),
        vec!["pub", "orders.created", "hello world"]
    );
}

#[test]
fn test_subject_matching_and_wildcard_stripping() {
    assert!(subject_matches("orders.>", "orders.created"));
    assert!(subject_matches("orders.*", "orders.created"));
    assert!(!subject_matches("orders.*", "orders.us.created"));
    assert_eq!(strip_wildcard("orders.>"), "orders");
    assert_eq!(strip_wildcard("events.*"), "events");
    assert_eq!(strip_wildcard(">"), "");

    let mut headers = HashMap::new();
    headers.insert("X-Source".to_string(), vec!["web-gateway".to_string()]);
    let msgs = vec![LiveMessage {
        subject: "orders.created".to_string(),
        data: br#"{"id":1}"#.to_vec(),
        headers,
        timestamp: Utc::now(),
        sequence: 1,
        stream: "ORDERS".to_string(),
    }];
    assert_eq!(filter_messages(&msgs, "header:X-Source=web").len(), 1);
    assert_eq!(filter_messages(&msgs, "header:X-Source=mobile").len(), 0);
}

// ── 8. MockProvider & Full TUI Views Integration Test ──────────────────────

#[tokio::test]
async fn test_mock_provider_and_all_tui_views_render_and_navigate() {
    let provider: Arc<dyn Provider> = Arc::new(MockProvider::new_seeded());

    // Verify seeded data
    let streams = provider.list_streams().await.unwrap();
    assert_eq!(streams.len(), 5);
    let consumers = provider.list_consumers("ORDERS").await.unwrap();
    assert_eq!(consumers.len(), 3);
    let kvs = provider.list_kv_stores().await.unwrap();
    assert_eq!(kvs.len(), 4);
    let objs = provider.list_object_stores().await.unwrap();
    assert_eq!(objs.len(), 3);

    // Verify request/reply echo & lookup responders
    let resp = provider
        .request(
            "orders.get",
            b"ORD-000042".to_vec(),
            HashMap::new(),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    let resp_json: serde_json::Value = serde_json::from_slice(&resp.data).unwrap();
    assert_eq!(resp_json["order_id"], json!("ORD-000042"));

    // Initialize App and TestBackend
    let cfg = Config::default_config();
    let mut app = App::new(Arc::clone(&provider), cfg, "default");
    app.init_data().await;

    let backend = TestBackend::new(120, 40);
    let mut terminal = Terminal::new(backend).unwrap();

    // 1. Render Dashboard
    terminal.draw(|f| app.render(f)).unwrap();
    let dash_screen = render_buffer_to_string(&terminal);
    assert!(dash_screen.contains("Message Throughput"));
    assert!(dash_screen.contains("ORDERS"));

    // 2. Navigate to Streams ('2' or 's')
    app.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE))
        .await;
    terminal.draw(|f| app.render(f)).unwrap();
    let streams_screen = render_buffer_to_string(&terminal);
    assert!(streams_screen.contains("Streams (5)"));
    assert!(streams_screen.contains("EVENTS"));

    // 3. Navigate to Stream Detail ('v')
    app.handle_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE))
        .await;
    terminal.draw(|f| app.render(f)).unwrap();
    let sd_screen = render_buffer_to_string(&terminal);
    assert!(sd_screen.contains("Config") && sd_screen.contains("State"));

    // 4. Navigate to Consumers ('n') and Consumer Detail ('Enter')
    app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE))
        .await;
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(render_buffer_to_string(&terminal).contains("Consumers:"));

    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .await;
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(render_buffer_to_string(&terminal).contains("Delivered Seq:"));

    // 5. Navigate to Consumer Lag ('3')
    app.handle_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE))
        .await;
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(render_buffer_to_string(&terminal).contains("Consumer Lag"));

    // 6. Navigate to KV Stores ('4') and KV Detail ('Enter')
    app.handle_key(KeyEvent::new(KeyCode::Char('4'), KeyModifiers::NONE))
        .await;
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(render_buffer_to_string(&terminal).contains("KV Stores"));

    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .await;
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(render_buffer_to_string(&terminal).contains("KEY (A-Z)"));

    // 7. Navigate to Object Stores ('5') and Object Detail ('Enter')
    app.handle_key(KeyEvent::new(KeyCode::Char('5'), KeyModifiers::NONE))
        .await;
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(render_buffer_to_string(&terminal).contains("Object Stores"));

    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .await;
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(render_buffer_to_string(&terminal).contains("Objects:"));

    // 8. Navigate to Subject Explorer ('6')
    app.handle_key(KeyEvent::new(KeyCode::Char('6'), KeyModifiers::NONE))
        .await;
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(render_buffer_to_string(&terminal).contains("Subjects"));

    // 9. Navigate to Request/Reply ('7')
    app.handle_key(KeyEvent::new(KeyCode::Char('7'), KeyModifiers::NONE))
        .await;
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(render_buffer_to_string(&terminal).contains("Request"));

    // 10. Execute commands via Command Bar (':playground', ':stream ORDERS', ':watch config', ':debug')
    app.execute_command("playground").await;
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(render_buffer_to_string(&terminal).contains("Publisher"));

    app.execute_command("watch config").await;
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(render_buffer_to_string(&terminal).contains("Watch: config"));

    app.execute_command("debug").await;
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(render_buffer_to_string(&terminal).contains("Debug Info"));

    // 11. Modals: Help ('?'), Theme Selector ('T'), Global Finder ('Ctrl+P')
    app.handle_key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE))
        .await;
    assert!(matches!(app.modal, Some(ActiveModal::Help(_))));
    terminal.draw(|f| app.render(f)).unwrap();
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
        .await;
    assert!(app.modal.is_none());

    app.handle_key(KeyEvent::new(KeyCode::Char('T'), KeyModifiers::NONE))
        .await;
    assert!(matches!(app.modal, Some(ActiveModal::ThemeSelector(_))));
    app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE))
        .await;
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .await;
    assert!(app.modal.is_none());

    app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL))
        .await;
    assert!(matches!(app.modal, Some(ActiveModal::Finder(_))));
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
        .await;

    // 12. Diff Viewer
    let mut diff = ScrollableDiffViewer::from_texts("Rev 1 -> 2", "old\nsame", "new\nsame");
    assert!(diff.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)));
    assert_eq!(diff.scroll, 1);

    // 13. Message Browser via ':stream ORDERS' -> 'b'
    app.execute_command("stream ORDERS").await;
    app.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE))
        .await;
    assert!(matches!(
        app.view_stack.last(),
        Some(ActiveView::MessageBrowser(_))
    ));
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(render_buffer_to_string(&terminal).contains("Browse: ORDERS"));
}
