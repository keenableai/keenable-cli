//! `keenable feedback` end to end: the built binary against a loopback stub
//! of `POST /v1/feedback`. Checks the body and headers it sends and how it
//! prints the answer and the errors. No request leaves the machine.

mod common;

use serde_json::{Value, json};

use common::{KEY, Log, json_out, run_keenable, spawn_stub, temp_home, text, write_config};

/// Answer `POST /v1/feedback` with `status` and `body`; returns the base URL.
async fn stub(status: u16, body: Value) -> (String, Log) {
    let (port, log) = spawn_stub(vec![("/v1/feedback", status, body.to_string())]).await;
    (format!("http://127.0.0.1:{port}"), log)
}

const ACCEPTED: &str = "fbk_tide-pear-lunar-bolt-moss-ink-dove-elm";

fn accepted() -> Value {
    json!({"id": ACCEPTED})
}

#[tokio::test]
async fn keyed_search_feedback_posts_the_body_and_prints_the_id() {
    let (base, log) = stub(202, accepted()).await;
    let home = temp_home("feedback", "keyed");
    let out = run_keenable(
        &home,
        &base,
        &[
            "feedback",
            "--search",
            "srh_pawn-sip-vector-sad-agua-bower-low-kou",
            "--negative",
            "--result",
            "srh_pawn-sip-vector-sad-agua-bower-low-kou.1:-",
            "--result",
            "srh_pawn-sip-vector-sad-agua-bower-low-kou.3:+",
            "--comment",
            "Asked for the last 7 days; #1 is from 2025.",
        ],
        Some(KEY),
        &[],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), format!("id: {ACCEPTED}\n"));
    let seen = log.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    let req = &seen[0];
    assert_eq!(
        (req.method.as_str(), req.path.as_str()),
        ("POST", "/v1/feedback")
    );
    assert_eq!(req.headers.get("x-api-key").map(String::as_str), Some(KEY));
    assert!(
        req.headers
            .get("user-agent")
            .is_some_and(|ua| ua.starts_with("keenable-cli/")),
        "{req:?}"
    );
    assert_eq!(
        req.body,
        Some(json!({
            "target": {"type": "search", "id": "srh_pawn-sip-vector-sad-agua-bower-low-kou"},
            "rating": "negative",
            "results": [
                {"id": "srh_pawn-sip-vector-sad-agua-bower-low-kou.1", "rating": "negative"},
                {"id": "srh_pawn-sip-vector-sad-agua-bower-low-kou.3", "rating": "positive"}
            ],
            "comment": "Asked for the last 7 days; #1 is from 2025."
        }))
    );
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn keyless_feedback_sends_no_key_and_jq_prints_the_bare_id() {
    let (base, log) = stub(202, accepted()).await;
    let home = temp_home("feedback", "keyless");
    let out = run_keenable(
        &home,
        &base,
        &[
            "feedback",
            "--session",
            "run-42",
            "--positive",
            "--jq",
            ".id",
        ],
        None,
        &[],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), format!("{ACCEPTED}\n"));
    let seen = log.lock().unwrap().clone();
    let req = &seen[0];
    assert!(!req.headers.contains_key("x-api-key"), "{req:?}");
    assert!(req.headers.contains_key("x-keenable-title"), "{req:?}");
    assert_eq!(
        req.body,
        Some(json!({"target": {"type": "session", "id": "run-42"}, "rating": "positive"}))
    );
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn pretty_prints_the_id_on_stdout() {
    let (base, _log) = stub(202, accepted()).await;
    let home = temp_home("feedback", "pretty");
    let out = run_keenable(
        &home,
        &base,
        &["feedback", "--monitor", "mon_1", "--positive", "-p"],
        Some(KEY),
        &[],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains(&format!("Feedback sent: {ACCEPTED}")),
        "{}",
        text(&out.stdout)
    );
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn a_delivery_that_is_not_yours_exits_8_with_a_cli_hint() {
    let (base, _log) = stub(
        404,
        json!({
            "error": "Not found",
            "type": "invalid_request_error",
            "code": "feedback_target_not_found",
            "message": "No delivery dlv_9 for this caller.",
            "fix": "Check the id and retry."
        }),
    )
    .await;
    let home = temp_home("feedback", "notfound");
    let out = run_keenable(
        &home,
        &base,
        &["feedback", "--delivery", "dlv_9", "--negative", "--json"],
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(out.status.code(), Some(8), "{}", text(&out.stderr));
    let err = json_out(&out);
    assert_eq!(err["code"], "feedback_target_not_found");
    assert!(
        err["hint"]
            .as_str()
            .is_some_and(|h| h.contains("keenable monitors list")),
        "{err}"
    );
    assert_eq!(err["request_id"], "req_stub");
    assert!(
        text(&out.stderr).starts_with("error: "),
        "{}",
        text(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn a_missing_search_id_keeps_the_server_fix_as_its_hint() {
    let fix = "Check target.id: send the id exactly as Keenable returned it (srh_..., fch_...).";
    let (base, _log) = stub(
        404,
        json!({
            "error": "Not found",
            "type": "invalid_request_error",
            "code": "feedback_target_not_found",
            "message": "Keenable has no search with this target.id in the last 7 days.",
            "fix": fix
        }),
    )
    .await;
    let home = temp_home("feedback", "nosearch");
    let out = run_keenable(
        &home,
        &base,
        &["feedback", "--search", "srh_a-b-c", "--negative", "--json"],
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(out.status.code(), Some(8), "{}", text(&out.stderr));
    let err = json_out(&out);
    assert_eq!(err["code"], "feedback_target_not_found");
    assert_eq!(err["hint"], fix, "{err}");
    assert!(!text(&out.stdout).contains("monitors"), "{err}");
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn zero_data_retention_refusal_shows_the_server_fix_not_the_key_hint() {
    let fix = "Feedback isn't stored for zero-data-retention calls. Stop sending feedback for this session.";
    let (base, _log) = stub(
        403,
        json!({
            "error": "Feedback not supported",
            "type": "permission_error",
            "code": "feedback_zdr_unsupported",
            "message": "This organization does not store content.",
            "fix": fix
        }),
    )
    .await;
    let home = temp_home("feedback", "zdr");
    let out = run_keenable(
        &home,
        &base,
        &["feedback", "--session", "s1", "--positive", "--json"],
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    let err = json_out(&out);
    assert_eq!(err["hint"], fix, "{err}");
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn usage_errors_exit_2_before_any_request() {
    let (base, log) = stub(202, accepted()).await;
    let home = temp_home("feedback", "usage");
    for args in [
        &["feedback", "--positive"][..],
        &["feedback", "--search", "a"],
        &["feedback", "--search", "a", "--fetch", "b", "--positive"],
        &["feedback", "--search", "a", "--positive", "--negative"],
        &["feedback", "--search", "a", "--positive", "--result", "2"],
        &["feedback", "--search", "a", "--positive", "--result", ":+"],
        &["feedback", "--search", "a", "--positive", "-p", "--json"],
    ] {
        let out = run_keenable(&home, &base, args, Some(KEY), &[]).await;
        assert_eq!(
            out.status.code(),
            Some(2),
            "{args:?}: {}",
            text(&out.stderr)
        );
    }
    assert!(log.lock().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn a_redirect_is_not_followed_so_the_feedback_is_posted_once() {
    for status in [307, 308] {
        let (base, log) = stub(status, accepted()).await;
        let home = temp_home("feedback", "redirect");
        let out = run_keenable(
            &home,
            &base,
            &["feedback", "--session", "s1", "--positive", "--json"],
            Some(KEY),
            &[],
        )
        .await;
        assert_ne!(out.status.code(), Some(0), "{}", text(&out.stderr));
        assert_eq!(log.lock().unwrap().len(), 1, "{status}");
        let _ = std::fs::remove_dir_all(home);
    }
}

#[tokio::test]
async fn an_answer_without_a_feedback_id_is_an_error() {
    for body in [json!({}), json!({"id": ""}), json!({"id": 7})] {
        let (base, _log) = stub(202, body.clone()).await;
        let home = temp_home("feedback", "noid");
        for mode in ["-p", "--json"] {
            let out = run_keenable(
                &home,
                &base,
                &["feedback", "--session", "s1", "--positive", mode],
                Some(KEY),
                &[],
            )
            .await;
            assert_eq!(out.status.code(), Some(1), "{body} {mode}");
            assert!(
                !text(&out.stdout).contains("Feedback sent"),
                "{}",
                text(&out.stdout)
            );
            if mode == "--json" {
                let err = json_out(&out);
                assert_eq!(err["status"], 202, "{err}");
                assert_eq!(err["request_id"], "req_stub", "{err}");
            } else {
                assert!(
                    text(&out.stderr).contains("req_stub"),
                    "{}",
                    text(&out.stderr)
                );
            }
        }
        let _ = std::fs::remove_dir_all(home);
    }
}

#[tokio::test]
async fn a_key_that_cannot_be_a_header_is_never_sent_keyless() {
    let (base, log) = stub(202, accepted()).await;
    let home = temp_home("feedback", "badkey");
    let out = run_keenable(
        &home,
        &base,
        &["feedback", "--session", "s1", "--positive", "--json"],
        Some("keen_test_abc\nkeen_test_def"),
        &[],
    )
    .await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert_eq!(json_out(&out)["error"], "Invalid API key");
    assert!(!text(&out.stdout).contains("keen_test_abc"));
    assert!(!text(&out.stderr).contains("keen_test_abc"));
    assert!(log.lock().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn an_unreadable_config_is_an_error_not_keyless_feedback() {
    let (base, log) = stub(202, accepted()).await;
    let home = temp_home("feedback", "badconfig");
    std::fs::write(home.join(".keenable/config.json"), "{not json").unwrap();
    let out = run_keenable(
        &home,
        &base,
        &["feedback", "--session", "s1", "--positive", "--json"],
        None,
        &[],
    )
    .await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert_eq!(json_out(&out)["error"], "Could not read the config");
    assert!(log.lock().unwrap().is_empty());

    write_config(&home, &json!({}));
    let out = run_keenable(
        &home,
        &base,
        &["feedback", "--session", "s1", "--positive", "--json"],
        None,
        &[],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(log.lock().unwrap()[0].api_key.is_none());
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn the_key_stored_for_this_base_is_sent() {
    let (base, log) = stub(202, accepted()).await;
    let home = temp_home("feedback", "stored");
    write_config(&home, &json!({"api_keys": {&base: KEY}}));
    let out = run_keenable(
        &home,
        &base,
        &["feedback", "--session", "s1", "--positive", "--json"],
        None,
        &[],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let seen = log.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].api_key.as_deref(), Some(KEY));
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn only_a_production_key_under_another_base_sends_nothing() {
    let (base, log) = stub(202, accepted()).await;
    let home = temp_home("feedback", "otherbase");
    write_config(&home, &json!({"api_key": KEY}));
    let out = run_keenable(
        &home,
        &base,
        &["feedback", "--session", "s1", "--positive", "--json"],
        None,
        &[],
    )
    .await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert!(log.lock().unwrap().is_empty());
    for stream in [&out.stdout, &out.stderr] {
        assert!(!text(stream).contains(KEY));
    }
    let _ = std::fs::remove_dir_all(home);
}
