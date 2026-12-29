"""T-23..T-29 — fetch. With a key (as here), every call is one POST /v1/fetch of 1 to 20 URLs."""

import pytest
from urllib.parse import urlparse

from conftest import EXAMPLE_BODY, assert_pretty_on_stdout, e2e_name


def test_fetch_single_url(kn):
    res = kn("fetch", "https://example.com")
    assert res.code == 0
    data = res.yaml()
    assert data["title"] == "Example Domain"
    parsed_url = urlparse(data["url"])
    assert parsed_url.scheme == "https"
    assert parsed_url.hostname == "example.com"
    assert EXAMPLE_BODY in data["content"]
    assert "description" not in data


def test_fetch_live(kn):
    res = kn("fetch", "https://example.com", "--max-age-hours", "0")
    assert res.code == 0
    data = res.yaml()
    assert data["title"] == "Example Domain"
    assert EXAMPLE_BODY in data["content"]


def test_fetch_stored_copy_only_never_reads_live(kn):
    # A path nobody has crawled has no stored copy, and -1 never reads it live.
    url = f"https://example.com/{e2e_name()}"
    res = kn("fetch", url, "--max-age-hours", "-1")
    assert res.code == 8, res.out
    data = res.yaml()
    assert data["code"] == "not_stored", data
    # The CLI has no hint of its own for this 404, so the hint is the server's
    # fix as sent. Its wording is the backend's: on 2026-11-28 it changed from
    # "send max_age_hours 0" to "use another URL or search result", which a
    # check on the text would treat as a CLI failure.
    assert data["fix"], data
    assert data["hint"] == data["fix"], data


@pytest.mark.semantic  # asserts live LLM extraction output
def test_fetch_prompt(kn):
    # Ask for something the page text literally states. The original prompt asked
    # for the domain name, which appears nowhere in the markdown — the model has
    # to infer it from the URL, and once answered "The content does not contain
    # the page's domain name." That reply was still valid extraction output, so
    # the test failed on a detail it was never meant to pin down. The page title
    # went the same way once example.com dropped its <h1>: the model no longer
    # sees it and answered "The page content does not contain a title."
    res = kn("fetch", "https://example.com", "--prompt", "What does the page say not to rely on it for? Answer in a few words.")
    assert res.code == 0
    data = res.yaml()
    parsed_url = urlparse(data["url"])
    assert parsed_url.scheme == "https"
    assert parsed_url.hostname == "example.com"
    # LLM extraction replaces the full page with the instruction's output. The
    # last assert is the load-bearing one: a stale daemon that drops `prompt`
    # returns the full page with exit code 0.
    assert "testing" in data["content"].lower()
    assert "monitoring" in data["content"].lower()
    assert EXAMPLE_BODY not in data["content"]


def test_fetch_max_chars(kn):
    res = kn("fetch", "https://example.com", "--max-chars", "50")
    assert res.code == 0
    data = res.yaml()
    # The cap is the load-bearing assert: a stale daemon that drops
    # `max_chars` returns the full page with exit code 0. The API cuts to at
    # most `max_chars` characters ending in "..." (keenable-backend-ts#691).
    content = data["content"]
    assert data["truncated"] is True
    assert len(content) <= 50
    assert content.endswith("...")
    assert data["total_chars"] > 50


def test_fetch_max_chars_rejects_zero(kn):
    res = kn("fetch", "https://example.com", "--max-chars", "0")
    assert res.code == 2
    assert "invalid value" in res.err


def test_pretty_fetch(kn):
    res = kn("fetch", "https://example.com", "-p")
    assert_pretty_on_stdout(res)
    assert "Example Domain" in res.out
    assert EXAMPLE_BODY in res.out
    assert "Example Domain" not in res.err


def test_json_fetch(kn):
    res = kn("fetch", "https://example.com", "--json")
    assert res.code == 0, res.err
    data = res.json()
    assert data["title"] == "Example Domain"
    assert EXAMPLE_BODY in data["content"]
    assert res.err == ""
    assert list(data) == list(kn("fetch", "https://example.com").yaml())


@pytest.mark.offline
def test_json_fetch_conflicts_with_pretty(kn):
    res = kn("fetch", "https://example.com", "--json", "-p", key=False)
    assert res.code == 2
    assert res.out == ""


def test_json_fetch_error_has_the_yaml_keys(kn):
    bad = {"KEENABLE_API_KEY": "keen_bad"}
    yaml_res = kn("fetch", "https://example.com", key=False, env=bad)
    json_res = kn("fetch", "https://example.com", "--json", key=False, env=bad)
    assert yaml_res.code == json_res.code == 3  # authentication
    data = json_res.json()
    assert data["error"] == "Authentication failed"
    assert set(data) == set(yaml_res.yaml())
    assert json_res.err.startswith("error: ")


def test_live_flag_is_a_deprecated_alias(kn):
    # Removed in 0.6.1, back as a hidden alias of --max-age-hours 0.
    res = kn("fetch", "https://example.com", "--live")
    assert res.code == 0
    assert "warning: --live is deprecated; use --max-age-hours 0" in res.err
    assert res.yaml()["title"] == "Example Domain"


@pytest.mark.offline
def test_live_flag_with_max_age_hours_is_a_usage_error(kn_fresh):
    res = kn_fresh("fetch", "https://example.com", "--live", "--max-age-hours", "24", key=False)
    assert res.code == 2
    assert "send only --max-age-hours" in res.err


@pytest.mark.offline
def test_live_conflict_comes_before_the_api_url_check(kn_fresh):
    res = kn_fresh(
        "fetch", "-", "--live", "--max-age-hours", "0", key=False,
        env={"KEENABLE_API_URL": "not a url"}, input="https://example.com\n",
    )
    assert res.code == 2, res.err
    assert "send only --max-age-hours" in res.err
    assert res.out == ""


def test_multiple_urls(kn):
    res = kn("fetch", "https://example.com", "https://www.iana.org/nonexistent-xyz-12345")
    # One page read, one failed: the call succeeds and lists both, in order.
    assert res.code == 0
    results = res.yaml()["results"]
    assert len(results) == 2
    assert results[0]["title"] == "Example Domain"
    assert EXAMPLE_BODY in results[0]["content"]
    assert results[1]["url"] == "https://www.iana.org/nonexistent-xyz-12345"
    assert results[1]["error"]["status"] == 404


def test_multiple_urls_pretty(kn):
    res = kn("fetch", "https://example.com", "https://example.org", "-p")
    assert_pretty_on_stdout(res)
    assert "[1/2]" in res.out and "[2/2]" in res.out
    assert "keenable fetch (2 URLs)" in res.err


def test_multiple_urls_pretty_failed_page(kn):
    bad = "https://www.iana.org/nonexistent-xyz-12345"
    res = kn("fetch", "https://example.com", bad, "-p")
    assert res.code == 0, res.err
    assert "\x1b" not in res.out
    # `-p > file` names the failed URL under its label; details stay on stderr.
    assert "[2/2]" in res.out
    assert f"{bad}: failed" in res.out
    assert bad in res.err


def test_multiple_urls_json(kn):
    res = kn("fetch", "https://example.com", "https://www.iana.org/nonexistent-xyz-12345", "--json")
    assert res.code == 0, res.err
    results = res.json()["results"]
    assert len(results) == 2
    assert results[0]["title"] == "Example Domain"
    assert results[1]["error"]["status"] == 404
    assert res.err == ""


def test_every_url_failed(kn):
    res = kn("fetch", "https://www.iana.org/nonexistent-xyz-1", "https://www.iana.org/nonexistent-xyz-2")
    assert res.code == 6  # the most common page error: not found
    results = res.yaml()["results"]
    assert [r["error"]["status"] for r in results] == [404, 404]
    assert "all 2 URLs failed" in res.err


@pytest.mark.parametrize("flags", [["--fields", "url,title"], ["--jq", ".results[].content | ascii_downcase"]])
def test_every_url_failed_is_unfiltered_with_fields_or_jq(kn, flags):
    res = kn("fetch", "https://www.iana.org/nonexistent-xyz-1",
             "https://www.iana.org/nonexistent-xyz-2", *flags)
    # The fetch's own exit code, not a jq error's 1; the errors in full.
    assert res.code == 6, res.err
    results = res.json()["results"]
    assert [r["error"]["status"] for r in results] == [404, 404]
    assert "all 2 URLs failed" in res.err


def test_more_than_20_urls_rejected(kn):
    urls = [f"https://example.com/{i}" for i in range(21)]
    res = kn("fetch", *urls)
    assert res.code == 2


def test_duplicate_url_fails_only_its_own_page(kn):
    # Since KEE-2082 the API no longer refuses the whole call for a URL sent
    # twice: the first copy is fetched and the repeat is that page's error.
    # One URL succeeded, so the CLI exits 0; it never checked duplicates itself.
    res = kn("fetch", "https://example.com", "https://example.com")
    assert res.code == 0, res.err
    first, repeat = res.yaml()["results"]
    assert "error" not in first, first
    assert EXAMPLE_BODY in first["content"]
    assert repeat["url"] == "https://example.com"
    assert repeat["error"]["code"] == "invalid_parameter", repeat
    assert "send each URL once" in repeat["error"]["fix"]


def test_fetch_links_and_max_age(kn):
    res = kn("fetch", "https://www.iana.org/", "--links", "5", "--max-age-hours", "24")
    assert res.code == 0
    data = res.yaml()
    assert 0 < len(data["links"]) <= 5
    assert all("url" in link for link in data["links"])
    assert isinstance(data["stale"], bool)


@pytest.mark.semantic  # asserts live LLM structured output
def test_fetch_schema(kn, tmp_path):
    schema = tmp_path / "schema.json"
    schema.write_text('{"type": "object", "properties": {"title": {"type": "string"}}, "required": ["title"]}')
    res = kn("fetch", "https://example.com", "--schema", f"@{schema}")
    assert res.code == 0
    data = res.yaml()
    assert "example" in data["structured"]["title"].lower(), data


def test_fetch_schema_must_be_an_object(kn):
    res = kn("fetch", "https://example.com", "--schema", "[1]")
    assert res.code == 2
    assert "JSON object" in res.err


# Refused before any request (exit 2), even with a bad KEENABLE_API_URL.
@pytest.mark.offline
@pytest.mark.parametrize("arg, why", [
    ("not-a-url", "not a valid URL"),
    ("example.com/page", "did you mean https://example.com/page?"),
    ("ftp://example.com/x", "not an http or https URL"),
])
def test_a_non_url_is_a_usage_error(kn_fresh, arg, why):
    res = kn_fresh("fetch", "https://example.com", arg, key=False,
                   env={"KEENABLE_API_URL": "not a url"})
    assert res.code == 2, res.err
    assert why in res.err
    assert res.out == ""


@pytest.mark.offline
@pytest.mark.parametrize("stdin", [False, True])
@pytest.mark.parametrize("url, shown", [
    ("ftp://alice:secret@example.com/file", "ftp://***@example.com/file"),
    ("//alice:secret@example.com/file", "//***@example.com/file"),
])
def test_credentials_in_a_rejected_url_are_not_shown(kn_fresh, stdin, url, shown):
    args, inp = (["-"], url + "\n") if stdin else ([url], None)
    res = kn_fresh("fetch", *args, key=False, input=inp)
    assert res.code == 2, res.err
    assert shown in res.err
    assert "secret" not in res.err and "alice" not in res.err


@pytest.mark.offline
def test_a_non_url_from_stdin_is_a_usage_error(kn_fresh):
    res = kn_fresh("fetch", "-", key=False, input="https://example.com\nnot-a-url\n")
    assert res.code == 2, res.err
    assert '"not-a-url" is not a valid URL' in res.err
    assert "(read from stdin)" in res.err
    assert res.out == ""


def test_dead_page(kn):
    # Not example.com: since Oct 2026 it serves its page on every path,
    # so a made-up path there is no longer a dead page.
    res = kn("fetch", "https://www.iana.org/nonexistent-xyz-12345")
    assert res.code == 6  # the page failed, not the request
    data = res.yaml()
    assert data["error"] == "Not found"


def test_invalid_key_on_fetch(kn):
    res = kn("fetch", "https://example.com", key=False, env={"KEENABLE_API_KEY": "keen_bad"})
    assert res.code == 3  # authentication
    data = res.yaml()
    assert data["error"] == "Authentication failed"
    # Server distinguishes malformed keys from well-formed-but-unknown ones.
    assert data["message"] in ("Invalid API key", "Malformed API key")


def test_no_url_arg(kn):
    res = kn("fetch")
    assert res.code == 2
    assert "the following required arguments were not provided" in res.err
    assert "<URL>" in res.err
