//! The `id` that `keenable feedback --search/--fetch` takes, and each
//! result's `id` that `--result` takes, in the output of `keenable search`
//! and `keenable fetch`: YAML, JSON and `-p`.
//! The built binary against a loopback stub. No request leaves the machine.

mod common;

use serde_json::{Value, json};

use common::{KEY, json_out, run_keenable, spawn_stub, temp_home, text};

const SEARCH_ID: &str = "srh_pawn-sip-vector-sad-agua-bower-low-kou";
const FETCH_ID: &str = "fch_lamp-oak-river-mint-cove-dusk-reed-fig";

fn page(url: &str) -> Value {
    json!({"url": url, "title": "T", "content": "body"})
}

fn numbered(url: &str, n: u32) -> Value {
    let mut page = page(url);
    page["id"] = json!(format!("{FETCH_ID}.{n}"));
    page
}

async fn stub(fetch_pages: Vec<Value>) -> String {
    let search = json!({
        "query": "q",
        "results": [
            {"url": "https://a.example/", "title": "A", "snippet": "s", "id": format!("{SEARCH_ID}.1")},
            {"url": "https://b.example/", "title": "B", "snippet": "s", "id": format!("{SEARCH_ID}.2")},
        ],
        "id": SEARCH_ID,
        "usage": {"balance": {"amount": "9.5", "currency": "usd"}},
    });
    let fetch = json!({"results": fetch_pages, "id": FETCH_ID});
    let (port, _) = spawn_stub(vec![
        ("/v1/search", 200, search.to_string()),
        ("/v1/fetch", 200, fetch.to_string()),
        ("/v1/fetch/public", 200, fetch.to_string()),
    ])
    .await;
    format!("http://127.0.0.1:{port}")
}

#[tokio::test]
async fn search_shows_the_id_in_every_mode() {
    let base = stub(vec![]).await;
    let home = temp_home("rid", "search");

    let out = run_keenable(&home, &base, &["search", "q", "--json"], Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let data = json_out(&out);
    assert_eq!(data["id"], SEARCH_ID);
    assert_eq!(data["results"][1]["id"], format!("{SEARCH_ID}.2"));

    let out = run_keenable(&home, &base, &["search", "q", "-p"], Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(stderr.contains(&format!("id: {SEARCH_ID}")), "{stderr}");
    assert!(stderr.contains("Balance left: $9.5"), "{stderr}");
    assert!(!stderr.contains("req_stub"), "{stderr}");
    let stdout = text(&out.stdout);
    for n in [1, 2] {
        assert!(stdout.contains(&format!("id: {SEARCH_ID}.{n}")), "{stdout}");
    }
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn single_url_fetch_keeps_the_call_id() {
    let base = stub(vec![numbered("https://a.example/", 1)]).await;
    let home = temp_home("rid", "fetch1");
    let url = "https://a.example/";

    let out = run_keenable(&home, &base, &["fetch", url, "--json"], Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let data = json_out(&out);
    assert_eq!(data["url"], url);
    assert_eq!(data["id"], FETCH_ID);

    let out = run_keenable(&home, &base, &["fetch", url, "--jq", ".id"], Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), format!("{FETCH_ID}\n"));

    let out = run_keenable(&home, &base, &["fetch", url, "-p"], Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(stderr.contains(&format!("id: {FETCH_ID}")), "{stderr}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn keyless_fetch_keeps_the_call_id() {
    let base = stub(vec![page("https://a.example/")]).await;
    let home = temp_home("rid", "keyless");
    let url = "https://a.example/";

    // -v: the direct path, so no daemon outlives the removed home.
    let out = run_keenable(&home, &base, &["fetch", url, "--json", "-v"], None, &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(json_out(&out)["id"], FETCH_ID);

    let out = run_keenable(&home, &base, &["fetch", url, "-p", "-v"], None, &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(stderr.contains(&format!("id: {FETCH_ID}")), "{stderr}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn multi_url_fetch_shows_the_id() {
    let base = stub(vec![
        numbered("https://a.example/", 1),
        numbered("https://b.example/", 2),
    ])
    .await;
    let home = temp_home("rid", "fetch2");
    let args = ["fetch", "https://a.example/", "https://b.example/"];

    let mut json_args = args.to_vec();
    json_args.push("--json");
    let out = run_keenable(&home, &base, &json_args, Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let data = json_out(&out);
    assert_eq!(data["id"], FETCH_ID);
    assert_eq!(data["results"][0]["id"], format!("{FETCH_ID}.1"));

    let mut pretty_args = args.to_vec();
    pretty_args.push("-p");
    let out = run_keenable(&home, &base, &pretty_args, Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(stderr.contains(&format!("id: {FETCH_ID}")), "{stderr}");
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains(&format!("[1/2] id: {FETCH_ID}.1")),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!("[2/2] id: {FETCH_ID}.2")),
        "{stdout}"
    );
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn no_id_line_when_the_server_sends_none() {
    let (port, _) = spawn_stub(vec![(
        "/v1/fetch",
        200,
        json!({"results": [page("https://a.example/")]}).to_string(),
    )])
    .await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("rid", "none");

    let out = run_keenable(
        &home,
        &base,
        &["fetch", "https://a.example/", "--json"],
        Some(KEY),
        &[],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(json_out(&out).get("id").is_none());

    let out = run_keenable(
        &home,
        &base,
        &["fetch", "https://a.example/", "-p"],
        Some(KEY),
        &[],
    )
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(!text(&out.stderr).contains("id: "), "{}", text(&out.stderr));
    std::fs::remove_dir_all(&home).ok();
}

// Every run here sets KEENABLE_HOME and KEENABLE_API_URL: an account
// override, so the nudge asks to repeat those settings.
const FETCH_NUDGE: &str = "If this page should have worked, tell Keenable with this call's --api-key and KEENABLE_* settings: keenable feedback --fetch";
const SEARCH_NUDGE: &str = "If you expected results, tell Keenable with this call's --api-key and KEENABLE_* settings: keenable feedback --search";

fn failed(url: &str, code: &str) -> Value {
    json!({"url": url, "error": {"error": "Not found", "status": 404, "type": "target_error", "code": code}})
}

async fn failing_stub(fetch: Value) -> String {
    let search = json!({"query": "q", "results": [], "id": SEARCH_ID});
    let (port, _) = spawn_stub(vec![
        ("/v1/search", 200, search.to_string()),
        ("/v1/search/public", 200, search.to_string()),
        ("/v1/fetch", 200, fetch.to_string()),
        ("/v1/fetch/public", 200, fetch.to_string()),
    ])
    .await;
    format!("http://127.0.0.1:{port}")
}

#[tokio::test]
async fn a_failed_page_in_a_batch_names_the_feedback_command_in_pretty_mode_only() {
    let fetch = json!({"id": FETCH_ID, "results": [
        numbered("https://a.example/", 1),
        failed("https://b.example/", "page_not_found"),
        failed("https://c.example/", "invalid_parameter"),
    ]});
    let base = failing_stub(fetch).await;
    let home = temp_home("nudge", "batch");
    let urls = [
        "fetch",
        "https://a.example/",
        "https://b.example/",
        "https://c.example/",
    ];

    let mut args = urls.to_vec();
    args.push("-p");
    let out = run_keenable(&home, &base, &args, Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    let expected = format!(
        "{FETCH_NUDGE} {FETCH_ID} --negative --result {FETCH_ID}.2:- --comment \"<what you expected>\"\n"
    );
    assert!(stderr.contains(&expected), "{stderr}");
    assert_eq!(stderr.matches(FETCH_NUDGE).count(), 1, "{stderr}");
    assert!(!text(&out.stdout).contains(FETCH_NUDGE));

    for extra in [&["--json"][..], &["--fields", "url"][..], &[][..]] {
        let mut args = urls.to_vec();
        args.extend_from_slice(extra);
        let out = run_keenable(&home, &base, &args, Some(KEY), &[]).await;
        assert!(
            !text(&out.stderr).contains("tell Keenable"),
            "{}",
            text(&out.stderr)
        );
        assert!(!text(&out.stdout).contains("tell Keenable"));
    }
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn a_failed_single_url_names_the_feedback_command_without_result() {
    let fetch =
        json!({"id": FETCH_ID, "results": [failed("https://b.example/", "target_blocked")]});
    let base = failing_stub(fetch).await;
    let home = temp_home("nudge", "single");

    // -v: the direct path, so the keyless runs start no daemon that would
    // outlive the removed home.
    for key in [Some(KEY), None] {
        let out = run_keenable(
            &home,
            &base,
            &["fetch", "https://b.example/", "-p", "-v"],
            key,
            &[],
        )
        .await;
        assert_eq!(out.status.code(), Some(6), "{}", text(&out.stderr));
        let stderr = text(&out.stderr);
        let expected =
            format!("{FETCH_NUDGE} {FETCH_ID} --negative --comment \"<what you expected>\"\n");
        assert!(stderr.contains(&expected), "{stderr}");

        let out = run_keenable(
            &home,
            &base,
            &["fetch", "https://b.example/", "-v"],
            key,
            &[],
        )
        .await;
        assert_eq!(out.status.code(), Some(6));
        assert!(
            !text(&out.stderr).contains("tell Keenable"),
            "{}",
            text(&out.stderr)
        );
        assert!(!text(&out.stdout).contains("tell Keenable"));
    }
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn no_feedback_command_without_an_id() {
    let fetch = json!({"results": [failed("https://b.example/", "page_not_found")]});
    let (port, _) = spawn_stub(vec![
        (
            "/v1/search",
            200,
            json!({"query": "q", "results": []}).to_string(),
        ),
        ("/v1/fetch", 200, fetch.to_string()),
    ])
    .await;
    let base = format!("http://127.0.0.1:{port}");
    let home = temp_home("nudge", "noid");

    let out = run_keenable(
        &home,
        &base,
        &["fetch", "https://b.example/", "-p"],
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(out.status.code(), Some(6));
    assert!(
        !text(&out.stderr).contains("tell Keenable"),
        "{}",
        text(&out.stderr)
    );

    let out = run_keenable(&home, &base, &["search", "q", "-p"], Some(KEY), &[]).await;
    assert!(out.status.success());
    let stderr = text(&out.stderr);
    assert!(stderr.contains("No results found."), "{stderr}");
    assert!(!stderr.contains("tell Keenable"), "{stderr}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn an_empty_search_names_the_feedback_command_in_pretty_mode_only() {
    let base = failing_stub(json!({"results": []})).await;
    let home = temp_home("nudge", "search");

    let out = run_keenable(&home, &base, &["search", "q", "-p"], Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    let expected =
        format!("{SEARCH_NUDGE} {SEARCH_ID} --negative --comment \"<what you expected>\"\n");
    assert!(stderr.contains(&expected), "{stderr}");

    for args in [vec!["search", "q"], vec!["search", "q", "--json"]] {
        let out = run_keenable(&home, &base, &args, Some(KEY), &[]).await;
        assert!(out.status.success());
        assert!(
            !text(&out.stderr).contains("tell Keenable"),
            "{}",
            text(&out.stderr)
        );
        assert!(!text(&out.stdout).contains("tell Keenable"));
    }
    std::fs::remove_dir_all(&home).ok();
}
