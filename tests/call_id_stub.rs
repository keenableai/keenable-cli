//! The `id` that `keenable feedback --search/--fetch` takes, and each
//! result's `id` that `--result` takes, in the output of `keenable search`
//! and `keenable fetch`: YAML, JSON and `-p`.
//! The built binary against a loopback stub. No request leaves the machine.

mod common;

use serde_json::{Value, json};

use common::{KEY, json_out, run_keenable, spawn_stub, temp_home, text};

const ID: &str = "0193b6f4-7c2a-7d10-9a3e-5c1f2b8e4d61";

fn page(url: &str) -> Value {
    json!({"url": url, "title": "T", "content": "body"})
}

fn numbered(url: &str, n: u32) -> Value {
    let mut page = page(url);
    page["id"] = json!(format!("{ID}.{n}"));
    page
}

async fn stub(fetch_pages: Vec<Value>) -> String {
    let search = json!({
        "query": "q",
        "results": [
            {"url": "https://a.example/", "title": "A", "snippet": "s", "id": format!("{ID}.1")},
            {"url": "https://b.example/", "title": "B", "snippet": "s", "id": format!("{ID}.2")},
        ],
        "id": ID,
        "usage": {"balance": {"amount": "9.5", "currency": "usd"}},
    });
    let fetch = json!({"results": fetch_pages, "id": ID});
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
    assert_eq!(data["id"], ID);
    assert_eq!(data["results"][1]["id"], format!("{ID}.2"));

    let out = run_keenable(&home, &base, &["search", "q", "-p"], Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(stderr.contains(&format!("id: {ID}")), "{stderr}");
    assert!(stderr.contains("Balance left: $9.5"), "{stderr}");
    let stdout = text(&out.stdout);
    for n in [1, 2] {
        assert!(stdout.contains(&format!("id: {ID}.{n}")), "{stdout}");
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
    assert_eq!(data["id"], ID);

    let out = run_keenable(&home, &base, &["fetch", url, "--jq", ".id"], Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), format!("{ID}\n"));

    let out = run_keenable(&home, &base, &["fetch", url, "-p"], Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(stderr.contains(&format!("id: {ID}")), "{stderr}");
    std::fs::remove_dir_all(&home).ok();
}

#[tokio::test]
async fn keyless_fetch_keeps_the_call_id() {
    let base = stub(vec![page("https://a.example/")]).await;
    let home = temp_home("rid", "keyless");
    let url = "https://a.example/";

    let out = run_keenable(&home, &base, &["fetch", url, "--json"], None, &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(json_out(&out)["id"], ID);

    let out = run_keenable(&home, &base, &["fetch", url, "-p"], None, &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(stderr.contains(&format!("id: {ID}")), "{stderr}");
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
    assert_eq!(data["id"], ID);
    assert_eq!(data["results"][0]["id"], format!("{ID}.1"));

    let mut pretty_args = args.to_vec();
    pretty_args.push("-p");
    let out = run_keenable(&home, &base, &pretty_args, Some(KEY), &[]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(stderr.contains(&format!("id: {ID}")), "{stderr}");
    let stdout = text(&out.stdout);
    assert!(stdout.contains(&format!("[1/2] id: {ID}.1")), "{stdout}");
    assert!(stdout.contains(&format!("[2/2] id: {ID}.2")), "{stdout}");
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
