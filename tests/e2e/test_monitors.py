"""monitors: Live Monitors (/v2/monitors) through the CLI, against the live API.

Read-only calls (list, an unknown id), the keyless refusal, the hints for
removed v1 commands, and two lifecycles. One: create with --live and a
numeric --snippet-max-length → get → update the length to `default` → get →
delete. Two: create with --interval 1d → trigger → read and page the
deliveries → delete → deleted list → restore → delete. Neither has a webhook,
and their queries name no real topic, so a delivery has no results (only a
delivery with results is paid). An organization's active monitors are capped,
so each test frees what it made. Monitors left behind by an interrupted run
are deleted before the next create, only when tagged with the suite's owner
metadata or named and queried exactly as the suite makes them.
"""

import ipaddress
import json
import os
import re
import subprocess
import time
import urllib.error
import urllib.parse
import urllib.request

import pytest

from conftest import E2E_PREFIX, Result, assert_pretty_on_stdout, e2e_name


def test_monitors_need_a_key(kn_fresh):
    # No stored key, no --api-key: refused before any request.
    res = kn_fresh("monitors", "list", key=False)
    assert res.code == 3, (res.out, res.err)
    data = res.yaml()
    assert data["type"] == "authentication_error"
    assert "keenable login" in data["hint"]
    assert res.err.startswith("error: ")


@pytest.mark.offline
def test_monitors_need_a_key_json(kn_fresh):
    res = kn_fresh("monitors", "list", "--json", key=False)
    assert res.code == 3, (res.out, res.err)
    data = res.json()
    assert data["type"] == "authentication_error"
    assert "keenable login" in data["hint"]
    assert set(data) == set(kn_fresh("monitors", "list", key=False).yaml())
    assert res.err.startswith("error: ")


@pytest.mark.offline
def test_monitors_json_conflicts_with_pretty(kn_fresh):
    # -p and --json are global on `monitors`: refused on either level.
    for args in (["list", "--json", "-p"], ["--json", "list", "-p"], ["-p", "get", "mon_1", "--json"]):
        res = kn_fresh("monitors", *args, key=False)
        assert res.code == 2, args
        assert res.out == ""


@pytest.mark.offline
def test_monitors_v1_commands_and_flags_name_their_replacement(kn_fresh):
    cases = [
        (["results", "mon_1"], ["keenable monitors deliveries <ID>", "/v1/monitors"]),
        (["stats"], ["keenable monitors list", "/v1/monitors"]),
        (["create", "q", "--every", "1d"], ["use --interval", "/v1/monitors"]),
        (["create", "q", "--once", "2h"], ["no one-time schedule", "/v1/monitors"]),
        (["update", "mon_1", "--include-domain", "x.com"], ["--exclude-domain", "/v1/monitors"]),
    ]
    for args, expected in cases:
        res = kn_fresh("monitors", *args, key=False)
        assert res.code == 2, (args, res.err)
        assert res.out == "", args
        for text in expected:
            assert text in res.err, (args, res.err)
        assert "monitors-v1" not in res.err, (args, res.err)


@pytest.mark.offline
def test_monitors_v1_command_is_gone(kn_fresh):
    # Removed in 0.13.1: clap's unknown-subcommand error, exit 2.
    res = kn_fresh("monitors-v1", "list", key=False)
    assert res.code == 2, (res.out, res.err)
    assert res.out == ""
    assert "monitors-v1" not in kn_fresh("--help", key=False).out


@pytest.mark.offline
def test_monitors_v1_hint_leaves_help_and_values_to_clap(kn_fresh):
    # Help wins over a v1 flag after it, as clap decides.
    res = kn_fresh("monitors", "create", "--help", "--every", "1d", key=False)
    assert res.code == 0, res.err
    assert "--interval" in res.out
    # `--text` here is the value of --jq, not the v1 flag.
    res = kn_fresh("monitors", "create", "q", "--jq", "--text", key=False)
    assert "v1 flag" not in res.err, res.err
    # After `--`, a v1 flag's spelling is an extra argument, not a flag.
    res = kn_fresh("monitors", "create", "q", "--", "--text", key=False)
    assert res.code == 2
    assert "v1 flag" not in res.err, res.err
    # An unknown flag that never existed keeps clap's own error.
    res = kn_fresh("monitors", "create", "q", "--bogus", key=False)
    assert res.code == 2
    assert "v1" not in res.err, res.err


def test_monitors_list(kn):
    res = kn("monitors", "list", "--limit", "5")
    assert res.code == 0, res.err
    data = res.yaml()
    assert isinstance(data["data"], list)
    assert len(data["data"]) <= 5
    assert "has_more" in data
    for m in data["data"]:
        assert m["id"].startswith("mon_"), m


def test_monitors_list_fields_and_jq(kn):
    res = kn("monitors", "list", "--limit", "5", "--fields", "id,status")
    assert res.code == 0, res.err
    data = res.json()  # --fields implies --json
    assert "has_more" in data  # top-level keys stay
    for m in data["data"]:
        assert list(m) == ["id", "status"], m
    res = kn("monitors", "list", "--limit", "5", "--jq", ".data[].id")
    assert res.code == 0, res.err
    for line in res.out.splitlines():
        assert line.startswith("mon_"), line  # raw strings, no quotes


def test_monitors_list_pretty(kn):
    pretty = kn("monitors", "list", "--limit", "5", "-p")
    assert_pretty_on_stdout(pretty)


def test_monitors_get_unknown_id(kn):
    res = kn("monitors", "get", "mon_000000000000000000000000")
    assert res.code == 8, (res.out, res.err)  # invalid request
    data = res.yaml()
    assert data["code"] == "not_found"
    assert data["request_id"]


# The only query the v1 lifecycle of CLI 0.10.0 to 0.13.0 created monitors with.
V1_SUITE_QUERY = "new Rust compiler releases"


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    """urllib copies X-API-Key onto a redirect to any host; never follow one."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise AssertionError(f"v1 cleanup: the API redirected ({code}); not following it with the key")


_V1_OPENER = urllib.request.build_opener(_NoRedirect)


def _v1_base():
    """The API base by the CLI's rule (blank is production; https, or http to
    localhost or a loopback IP; no user, password, query or fragment): the key goes there."""
    base = (os.environ.get("KEENABLE_API_URL") or "").strip().rstrip("/") or "https://api.keenable.ai"
    url = urllib.parse.urlsplit(base)
    host = url.hostname or ""
    try:
        loopback = host == "localhost" or ipaddress.ip_address(host).is_loopback
    except ValueError:
        loopback = False
    ok = (url.username is None and url.password is None and not url.query and not url.fragment
          and ((url.scheme == "https" and host) or (url.scheme == "http" and loopback)))
    assert ok, "KEENABLE_API_URL must be https, or http to localhost or a loopback IP, without a user or password"
    return base


def _v1(method, path):
    """A direct call to the v1 Monitors API, which the CLI no longer has a command for."""
    req = urllib.request.Request(_v1_base() + path, method=method,
                                 headers={"X-API-Key": os.environ["KEENABLE_API_KEY"]})
    with _V1_OPENER.open(req, timeout=30) as resp:
        body = resp.read()
    return json.loads(body) if body else None


def _v1_suite_leftovers(monitors):
    """Ids of v1 monitors the suite made: an e2e_name() name and the suite's query.

    Anything else, a suite name with another query included, is left alone:
    v1 has no restore."""
    ids = []
    for m in monitors:
        name = m.get("name") or ""
        query = ((m.get("search") or {}).get("query")) or m.get("query") or ""
        if (name.startswith(E2E_PREFIX)
                and re.fullmatch(r"[0-9a-f]{12}", name[len(E2E_PREFIX):])
                and query == V1_SUITE_QUERY):
            ids.append(m["id"])
    return ids


class _V1Retired(Exception):
    """The first v1 list was a 404 or 410: the endpoint is gone."""


def _v1_pages(get):
    """Every page of the name-filtered v1 list, following next_cursor.

    Only the first request's 404/410 means v1 is retired (_V1Retired); a
    later one, or has_more without a new cursor, fails."""
    path = "/v1/monitors?limit=100&name=" + urllib.parse.quote(E2E_PREFIX)
    cursor, seen = None, set()
    while True:
        try:
            page = get(path + ("&cursor=" + urllib.parse.quote(cursor) if cursor else ""))
        except urllib.error.HTTPError as e:
            if cursor is None and e.code in (404, 410):
                raise _V1Retired() from None
            raise
        yield page.get("data") or []
        if not page.get("has_more"):
            return
        cursor = page.get("next_cursor")
        assert cursor and cursor not in seen, "v1 list: has_more without a new next_cursor"
        seen.add(cursor)


def _delete_v1_leftovers():
    """Delete v1 monitors that an interrupted release leg (CLI 0.13.0 and
    earlier still runs the v1 lifecycle) left with this key: v1 and v2
    monitors count toward the same active-monitor limit. All pages are read
    before anything is deleted, so deleting can't shift the cursor. Once
    /v1/monitors is retired (404 or 410 on the first list), there is nothing
    left to clean; any other error fails the test."""
    if not os.environ.get("KEENABLE_API_KEY"):
        return
    try:
        ids = [i for page in _v1_pages(lambda p: _v1("GET", p)) for i in _v1_suite_leftovers(page)]
    except _V1Retired:
        return
    for mid in ids:
        _v1("DELETE", "/v1/monitors/" + urllib.parse.quote(mid, safe=""))


@pytest.mark.offline
def test_v1_cleanup_takes_only_suite_monitors_across_pages():
    name = E2E_PREFIX + "0123456789ab"
    pages = {
        None: {"data": [{"id": "mon_a", "name": name, "search": {"query": V1_SUITE_QUERY}},
                        {"id": "mon_b", "name": name, "search": {"query": "a real topic"}}],
               "has_more": True, "next_cursor": "c2"},
        "c2": {"data": [{"id": "mon_c", "name": name, "query": V1_SUITE_QUERY},
                        {"id": "mon_d", "name": E2E_PREFIX + "mine", "search": {"query": V1_SUITE_QUERY}}],
               "has_more": False, "next_cursor": None},
    }

    def get(path):
        q = urllib.parse.parse_qs(urllib.parse.urlsplit(path).query)
        return pages[q.get("cursor", [None])[0]]

    ids = [i for page in _v1_pages(get) for i in _v1_suite_leftovers(page)]
    assert ids == ["mon_a", "mon_c"]


def _http_error(code):
    return urllib.error.HTTPError("https://api.keenable.ai/v1/monitors", code, "x", {}, None)


@pytest.mark.offline
def test_v1_cleanup_stops_only_on_a_retired_first_page():
    def gone(path):
        raise _http_error(410)
    with pytest.raises(_V1Retired):
        list(_v1_pages(gone))

    calls = []

    def later_404(path):
        calls.append(path)
        if len(calls) == 1:
            return {"data": [], "has_more": True, "next_cursor": "c2"}
        raise _http_error(404)
    with pytest.raises(urllib.error.HTTPError):
        list(_v1_pages(later_404))

    def stuck(path):
        return {"data": [], "has_more": True, "next_cursor": None}
    with pytest.raises(AssertionError):
        list(_v1_pages(stuck))


@pytest.mark.offline
def test_v1_cleanup_base_follows_the_cli_rule(monkeypatch):
    for ok, base in [("https://api.keenable.ai", ""), ("https://api.keenable.ai", "  "),
                     ("http://127.0.0.1:8080", "http://127.0.0.1:8080/"), ("http://[::1]:9", "http://[::1]:9")]:
        monkeypatch.setenv("KEENABLE_API_URL", base)
        assert _v1_base() == ok
    for bad in ["http://127.evil.example", "http://api.keenable.ai", "https://u:p@api.keenable.ai", "https://api.keenable.ai/?x=1"]:
        monkeypatch.setenv("KEENABLE_API_URL", bad)
        with pytest.raises(AssertionError):
            _v1_base()


@pytest.fixture(scope="module")
def no_leftovers(kn):
    """Free the slots of monitors an interrupted run left, before a lifecycle creates one."""
    _delete_v1_leftovers()
    _delete_live_leftovers(kn)


E2E_OWNER = ("owner", "keenable-cli-e2e")
PLACEHOLDER_QUERY = "keenable cli e2e placeholder topic "


def _made_by_this_suite(m) -> bool:
    """A v2 monitor this suite created: tagged with E2E_OWNER, or (from runs
    before the tag) the exact name e2e_name() makes with its matching
    placeholder query. A name prefix alone is not proof: the organization
    behind the key may own monitors that merely start with it."""
    key, value = E2E_OWNER
    if (m.get("metadata") or {}).get(key) == value:
        return True
    name = m.get("name") or ""
    suffix = name[len(E2E_PREFIX):]
    return (
        name.startswith(E2E_PREFIX)
        and re.fullmatch(r"[0-9a-f]{12}", suffix) is not None
        and (m.get("search") or {}).get("query") == PLACEHOLDER_QUERY + suffix
    )


def _delete_live_leftovers(kn):
    """Delete v2 monitors an interrupted earlier run left behind."""
    for status in ("active", "paused"):
        cursor = None
        for _ in range(20):
            args = ["monitors", "list", "--status", status, "--limit", "100"]
            if cursor:
                args += ["--cursor", cursor]
            res = kn(*args)
            assert res.code == 0, (res.out, res.err)
            page = res.yaml()
            for m in page["data"]:
                if _made_by_this_suite(m):
                    gone = kn("monitors", "delete", m["id"], "--yes")
                    assert gone.code == 0, (m["id"], gone.out, gone.err)
            cursor = page.get("next_cursor")
            if not page.get("has_more") or not cursor:
                break


@pytest.mark.offline
@pytest.mark.parametrize("monitor, selected", [
    ({"name": "anything", "metadata": {"owner": "keenable-cli-e2e"}}, True),
    ({"name": E2E_PREFIX + "0123456789ab",
      "search": {"query": PLACEHOLDER_QUERY + "0123456789ab"}}, True),
    ({"name": E2E_PREFIX + "dashboard",
      "search": {"query": PLACEHOLDER_QUERY + "dashboard"}}, False),
    ({"name": E2E_PREFIX + "0123456789ab",
      "search": {"query": "the team's real topic"}}, False),
    ({"name": E2E_PREFIX + "0123456789ab",
      "search": {"query": PLACEHOLDER_QUERY + "ba9876543210"}}, False),
    ({"name": E2E_PREFIX + "0123456789ab",
      "metadata": {"owner": "someone-else"}}, False),
    ({"name": None, "search": None, "metadata": None}, False),
])
def test_cleanup_deletes_only_monitors_this_suite_made(monitor, selected):
    assert _made_by_this_suite(monitor) is selected


def test_live_monitor_lifecycle(kn, no_leftovers):

    name = e2e_name()
    query = PLACEHOLDER_QUERY + name[len(E2E_PREFIX):]
    res = kn("monitors", "create", query, "--name", name, "--live",
             "--snippet-max-length", "300", "--metadata", "=".join(E2E_OWNER))
    assert "monitor_limit_reached" not in res.out, (
        "the organization behind KEENABLE_API_KEY is at its active-monitor limit "
        "(v1 and v2 monitors count together); pause or delete unused monitors there")
    assert res.code == 0, (res.out, res.err)
    created = res.yaml()
    mon_id = created["id"]
    try:
        assert created["name"] == name
        assert created["search"]["query"] == query
        assert created["schedule"] == "live"
        assert created["metadata"] == dict([E2E_OWNER])
        assert created["snippet_max_length"] == 300

        got = kn("monitors", "get", mon_id)
        assert got.code == 0, (got.out, got.err)
        got = got.yaml()
        assert got["id"] == mon_id
        assert got["schedule"] == "live"
        assert got["snippet_max_length"] == 300

        reset = kn("monitors", "update", mon_id, "--snippet-max-length", "default")
        assert reset.code == 0, (reset.out, reset.err)
        assert reset.yaml()["snippet_max_length"] is None

        got = kn("monitors", "get", mon_id)
        assert got.code == 0, (got.out, got.err)
        got = got.yaml()
        assert got["snippet_max_length"] is None
        assert got["schedule"] == "live"
    finally:
        deleted = kn("monitors", "delete", mon_id, "--yes")
        assert deleted.code == 0, (deleted.out, deleted.err)

    # A deleted monitor is a 404 that names its restore window; the deleted
    # list still shows it.
    gone = kn("monitors", "get", mon_id)
    assert gone.code == 8, (gone.out, gone.err)
    assert gone.yaml()["code"] == "not_found"
    assert "restore" in gone.yaml()["message"], gone.out
    assert f"keenable monitors restore {mon_id}" in gone.yaml()["hint"], gone.out
    listed = kn("monitors", "list", "--status", "deleted", "--name", name)
    assert listed.code == 0, (listed.out, listed.err)
    deleted = [m for m in listed.yaml()["data"] if m["id"] == mon_id]
    assert deleted and deleted[0]["status"] == "deleted", listed.out


def _deliveries(kn, mon_id, *args, attempts=3):
    # A read, so a transient `monitors_unavailable` (HTTP 503, exit 9: the
    # Monitors service did not answer) is retried after its retry_after, a few
    # times. Any other error, or the same one every time, still fails.
    for attempt in range(attempts):
        res = kn("monitors", "deliveries", mon_id, *args)
        if not _monitors_unavailable(res) or attempt == attempts - 1:
            break
        time.sleep(min(res.yaml().get("retry_after", 5), 30))
    assert res.code == 0, (res.out, res.err)
    return res.yaml()


def _monitors_unavailable(res):
    if res.code != 9:
        return False
    err = res.yaml()
    return err.get("code") == "monitors_unavailable" and err.get("status") == 503


_OK = (0, "data: []\n")
_UNAVAILABLE = (9, "error: Monitors temporarily unavailable\ncode: monitors_unavailable\n"
                   "retry_after: 5\nstatus: 503\n")
_UNAVAILABLE_NOW = (9, "error: Monitors temporarily unavailable\ncode: monitors_unavailable\n"
                       "retry_after: 0\nstatus: 503\n")
_UNAVAILABLE_500 = (9, "error: Internal error\ncode: monitors_unavailable\nstatus: 500\n")
_SERVER_ERROR = (9, "error: Service unavailable\ntype: api_error\ncode: search_unavailable\nstatus: 503\n")


@pytest.mark.offline
@pytest.mark.parametrize(
    ("answers", "reads", "sleeps", "ok"),
    [
        pytest.param([_OK], 1, [], True, id="first-read-ok"),
        pytest.param([_UNAVAILABLE, _OK], 2, [5], True, id="transient-503-then-ok"),
        pytest.param([_UNAVAILABLE_NOW, _OK], 2, [0], True, id="retry-after-zero-waits-zero"),
        pytest.param([_UNAVAILABLE] * 3, 3, [5, 5], False, id="503-every-time-fails"),
        pytest.param([_SERVER_ERROR, _OK], 1, [], False, id="other-503-fails-at-once"),
        pytest.param([_UNAVAILABLE_500, _OK], 1, [], False, id="unavailable-code-without-503-fails"),
    ],
)
def test_deliveries_read_retries_only_a_transient_503(monkeypatch, answers, reads, sleeps, ok):
    # The retry policy of the polling helper, without the API: scripted
    # answers stand in for `keenable monitors deliveries`.
    calls, slept = [], []
    script = iter(answers)

    def fake_kn(*args):
        calls.append(args)
        code, out = next(script)
        return Result(subprocess.CompletedProcess(list(args), code, out, ""))

    monkeypatch.setattr(time, "sleep", slept.append)
    if ok:
        assert _deliveries(fake_kn, "mon_x") == {"data": []}
    else:
        with pytest.raises(AssertionError):
            _deliveries(fake_kn, "mon_x")
    assert len(calls) == reads
    assert slept == sleeps


def _wait_for_delivery(kn, mon_id, *args, timeout=180):
    """The first delivery the feed returns (with `args`, such as --after), polled until one comes."""
    deadline = time.monotonic() + timeout
    while True:
        feed = _deliveries(kn, mon_id, *args)
        if feed["data"]:
            return feed["data"][0]
        assert time.monotonic() < deadline, f"no delivery within {timeout}s ({args}): {feed}"
        time.sleep(10)


def _assert_search_ran(delivery):
    # An empty delivery with a `reason` (such as insufficient_credits) did
    # not run its search; one that ran has a `results` list and no reason.
    assert isinstance(delivery.get("results"), list), delivery
    assert not delivery.get("reason"), delivery


def test_live_monitor_trigger_deliveries_and_restore(kn, no_leftovers):
    # The release smoke check against the deployed API: trigger and restore
    # (POSTs with no body), the delivery feed and its paging, delete, the
    # deleted list and restore. The query matches nothing, so every delivery
    # is empty and free; the daily interval keeps it from delivering again.
    name = e2e_name()
    query = PLACEHOLDER_QUERY + name[len(E2E_PREFIX):]
    res = kn("monitors", "create", query, "--name", name, "--interval", "1d",
             "--metadata", "=".join(E2E_OWNER))
    assert "monitor_limit_reached" not in res.out, (
        "the organization behind KEENABLE_API_KEY is at its active-monitor limit "
        "(v1 and v2 monitors count together); pause or delete unused monitors there")
    assert res.code == 0, (res.out, res.err)
    mon_id = res.yaml()["id"]
    restored = False
    try:
        # A: the delivery every create makes at once.
        first = _wait_for_delivery(kn, mon_id)
        assert isinstance(first["id"], str), first
        _assert_search_ran(first)

        # B: the delivery the trigger makes, after A.
        trig = kn("monitors", "trigger", mon_id)
        assert trig.code == 0, (trig.out, trig.err)
        second = _wait_for_delivery(kn, mon_id, "--after", first["id"])
        assert second["id"] != first["id"], (first, second)
        _assert_search_ran(second)

        # Paging over A and B: one per page, then the next page.
        page = _deliveries(kn, mon_id, "--limit", "1")
        assert [d["id"] for d in page["data"]] == [first["id"]], page
        assert page["has_more"] is True, page
        nxt = _deliveries(kn, mon_id, "--limit", "1", "--after", first["id"])
        assert [d["id"] for d in nxt["data"]] == [second["id"]], nxt
        for delivery in (first, second):
            if delivery.get("next_cursor"):
                more = kn("monitors", "delivery-page", mon_id, delivery["id"],
                          "--cursor", delivery["next_cursor"])
                assert more.code == 0, (more.out, more.err)

        deleted = kn("monitors", "delete", mon_id, "--yes")
        assert deleted.code == 0, (deleted.out, deleted.err)
        listed = kn("monitors", "list", "--status", "deleted", "--name", name)
        assert listed.code == 0, (listed.out, listed.err)
        assert mon_id in [m["id"] for m in listed.yaml()["data"]], listed.out

        back = kn("monitors", "restore", mon_id)
        assert back.code == 0, (back.out, back.err)
        assert back.yaml()["status"] != "deleted", back.out
        restored = True
        got = kn("monitors", "get", mon_id)
        assert got.code == 0, (got.out, got.err)
        assert got.yaml()["status"] != "deleted"
    finally:
        final = kn("monitors", "delete", mon_id, "--yes")
        if restored:
            # The monitor is live again: this delete must work.
            assert final.code == 0, (final.out, final.err)
        elif final.code != 0:
            # After an earlier failure the monitor may already be deleted:
            # check the deleted list, never the error text.
            listed = kn("monitors", "list", "--status", "deleted", "--name", name)
            assert listed.code == 0, (listed.out, listed.err)
            assert mon_id in [m["id"] for m in listed.yaml()["data"]], (final.out, listed.out)
