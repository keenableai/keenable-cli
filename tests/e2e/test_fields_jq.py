"""--fields and --jq: trim the JSON output of search, fetch and monitors.

The usage-error checks (an empty field name, a filter that does not compile,
either flag with -p) fail before any request, so they run without a key.
"""

import json

import pytest

from conftest import SEARCH_QUERY, results_of


# --- search ---

def test_search_fields_keep_only_those_keys(kn):
    res = kn("search", SEARCH_QUERY, "--max-results", "3", "--fields", "title,url")
    assert res.code == 0, res.err
    data = res.json()  # --fields implies --json: one line of JSON
    assert data["query"] == SEARCH_QUERY  # other top-level keys stay
    results = results_of(data)
    assert results
    for r in results:
        assert list(r) == ["title", "url"], r
    assert res.err == ""


def test_search_fields_repeat_and_fail_on_an_unknown_field(kn):
    # A field no result has is a typo: exit 2, after the output.
    res = kn("search", SEARCH_QUERY, "--max-results", "2",
             "--fields", "url", "--fields", "no_such_field")
    assert res.code == 2, res.err
    for r in results_of(res.json()):
        assert list(r) == ["url"], r
    assert res.err == 'error: field "no_such_field" is not in any result\n'


def test_search_jq_prints_urls_one_per_line(kn):
    res = kn("search", SEARCH_QUERY, "--max-results", "3", "--jq", ".results[].url")
    assert res.code == 0, res.err
    lines = res.out.splitlines()
    assert lines
    for line in lines:
        # Strings print raw: no JSON quotes.
        assert line.startswith("http"), line
    assert res.err == ""


def test_search_jq_prints_other_values_as_compact_json(kn):
    res = kn("search", SEARCH_QUERY, "--max-results", "2",
             "--fields", "title,url", "--jq", ".results[0], (.results | length)")
    assert res.code == 0, res.err
    first, count = res.out.splitlines()
    assert list(json.loads(first)) == ["title", "url"]
    assert int(count) >= 1


def test_jq_runtime_error_exits_1(kn):
    res = kn("search", SEARCH_QUERY, "--max-results", "1", "--jq", ".query | keys")
    assert res.code == 1
    assert res.out == ""
    assert res.err.startswith("error: jq: ")
    assert len(res.err.strip().splitlines()) == 1


def test_api_errors_are_not_filtered(kn):
    res = kn("search", "rust", "--jq", ".results[].url", "--fields", "url",
             key=False, env={"KEENABLE_API_KEY": "keen_bad"})
    assert res.code == 3  # authentication
    data = res.json()  # the usual JSON error object, untouched by --jq
    assert data["error"] == "Authentication failed"
    assert "keenable login" in data["hint"]
    assert res.err.startswith("error: ")


# --- fetch ---

def test_fetch_fields_apply_to_the_page(kn):
    res = kn("fetch", "https://example.com", "--fields", "url,title")
    assert res.code == 0, res.err
    data = res.json()
    assert list(data) == ["url", "title"]
    assert data["title"] == "Example Domain"


def test_fetch_jq_prints_raw_text(kn):
    res = kn("fetch", "https://example.com", "--jq", ".title")
    assert res.code == 0, res.err
    assert res.out == "Example Domain\n"


def test_fetch_fields_apply_to_each_page(kn):
    res = kn("fetch", "https://example.com", "https://www.iana.org/nonexistent-xyz-12345",
             "--fields", "url,title")
    assert res.code == 0, res.err
    results = res.json()["results"]
    assert len(results) == 2
    assert list(results[0]) == ["url", "title"]
    # The failed entry is kept whole: errors are never filtered.
    assert "error" in results[1]
    assert results[1]["error"].get("status") == 404


# --- usage errors: exit 2 before any request (no key needed) ---

@pytest.mark.parametrize("args", [
    ["search", "rust", "--jq", ".results["],
    ["search", "rust", "--jq", "no_such_function"],
    ["fetch", "https://example.com", "--jq", "{"],
    ["monitors", "list", "--jq", ".data["],
])
@pytest.mark.offline
def test_a_filter_that_does_not_compile_is_a_usage_error(kn_fresh, args):
    res = kn_fresh(*args, key=False)
    assert res.code == 2, (res.out, res.err)
    assert res.out == ""
    assert "--jq" in res.err


@pytest.mark.offline
@pytest.mark.parametrize("value", ["title,,url", "", ","])
def test_an_empty_field_name_is_a_usage_error(kn_fresh, value):
    res = kn_fresh("search", "rust", "--fields", value, key=False)
    assert res.code == 2, (res.out, res.err)
    assert res.out == ""
    assert "empty field name" in res.err


@pytest.mark.parametrize("args", [
    ["search", "rust", "--jq", ".", "-p"],
    ["search", "rust", "--fields", "url", "--pretty"],
    ["fetch", "https://example.com", "-p", "--jq", ".title"],
    ["monitors", "list", "--fields", "id", "-p"],
    ["monitors", "--jq", ".", "list", "-p"],
    ["monitors", "-p", "get", "mon_1", "--fields", "id"],
])
@pytest.mark.offline
def test_fields_and_jq_conflict_with_pretty(kn_fresh, args):
    res = kn_fresh(*args, key=False)
    assert res.code == 2, (res.out, res.err)
    assert res.out == ""
    assert "cannot be used with" in res.err
