"""monitors-v1 and monitors — the Monitors API (/v1/monitors and /v2/monitors) through the CLI, against the live API.

Read-only calls (list, stats, an unknown id), the keyless refusal, and two
lifecycles. v1: create → get → results → pause → resume → delete; the monitor
has no schedule and no webhook, so it never runs or sends anything. v2: create
with --live and a numeric --snippet-max-length → get → update the length to
`default` → get → delete; it has no webhook, and its query names no real topic,
so a delivery it makes has no results (only a delivery with results is paid).
Both are deleted at the end. An organization's active monitors are capped (v1
and v2 together), so each test frees what it made. Monitors left behind by an
interrupted run are deleted before the next create: v1 ones by name prefix,
v2 ones only when tagged with the suite's owner metadata or named and queried
exactly as the suite makes them.
"""

import re
import time

import pytest

from conftest import E2E_PREFIX, assert_pretty_on_stdout, e2e_name


def test_monitors_need_a_key(kn_fresh):
    # No stored key, no --api-key: refused before any request.
    res = kn_fresh("monitors-v1", "list", key=False)
    assert res.code == 3, (res.out, res.err)
    data = res.yaml()
    assert data["type"] == "authentication_error"
    assert "keenable login" in data["hint"]
    assert res.err.startswith("error: ")


@pytest.mark.offline
def test_monitors_need_a_key_json(kn_fresh):
    res = kn_fresh("monitors-v1", "list", "--json", key=False)
    assert res.code == 3, (res.out, res.err)
    data = res.json()
    assert data["type"] == "authentication_error"
    assert "keenable login" in data["hint"]
    assert set(data) == set(kn_fresh("monitors-v1", "list", key=False).yaml())
    assert res.err.startswith("error: ")


@pytest.mark.offline
def test_monitors_json_conflicts_with_pretty(kn_fresh):
    # -p and --json are global on `monitors`: refused on either level.
    for args in (["list", "--json", "-p"], ["--json", "list", "-p"], ["-p", "stats", "--json"]):
        res = kn_fresh("monitors-v1", *args, key=False)
        assert res.code == 2, args
        assert res.out == ""


@pytest.mark.offline
def test_monitors_v1_commands_and_flags_name_their_replacement(kn_fresh):
    cases = [
        (["results", "mon_1"], ["keenable monitors deliveries <ID>", "keenable monitors-v1 results"]),
        (["stats"], ["keenable monitors list", "keenable monitors-v1 stats"]),
        (["create", "q", "--every", "1d"], ["use --interval", "keenable monitors-v1 create"]),
        (["create", "q", "--once", "2h"], ["no one-time schedule", "keenable monitors-v1 create"]),
        (["update", "mon_1", "--include-domain", "x.com"], ["--exclude-domain", "keenable monitors-v1 update"]),
    ]
    for args, expected in cases:
        res = kn_fresh("monitors", *args, key=False)
        assert res.code == 2, (args, res.err)
        assert res.out == "", args
        for text in expected:
            assert text in res.err, (args, res.err)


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
    res = kn("monitors-v1", "list", "--limit", "5")
    assert res.code == 0, res.err
    data = res.yaml()
    assert isinstance(data["data"], list)
    assert len(data["data"]) <= 5
    assert "has_more" in data
    for m in data["data"]:
        assert m["id"].startswith("mon_"), m
        assert m["object"] == "monitor"


def test_monitors_list_fields_and_jq(kn):
    res = kn("monitors-v1", "list", "--limit", "5", "--fields", "id,object")
    assert res.code == 0, res.err
    data = res.json()  # --fields implies --json
    assert "has_more" in data  # top-level keys stay
    for m in data["data"]:
        assert list(m) == ["id", "object"], m
    res = kn("monitors-v1", "list", "--limit", "5", "--jq", ".data[].id")
    assert res.code == 0, res.err
    for line in res.out.splitlines():
        assert line.startswith("mon_"), line  # raw strings, no quotes


def test_monitors_stats_fields(kn):
    # stats is one object: --fields keeps its own keys.
    res = kn("monitors-v1", "stats", "--fields", "total")
    assert res.code == 0, res.err
    assert list(res.json()) == ["total"]


def test_monitors_stats(kn):
    res = kn("monitors-v1", "stats")
    assert res.code == 0, res.err
    data = res.yaml()
    assert isinstance(data["total"], int)
    assert set(data["by_status"]) >= {"active", "paused"}
    assert isinstance(data["by_schedule"], dict)


def test_monitors_stats_json_and_pretty(kn):
    res = kn("monitors-v1", "stats", "--json")
    assert res.code == 0, res.err
    assert isinstance(res.json()["total"], int)
    assert res.err == ""

    pretty = kn("monitors-v1", "stats", "-p")
    assert_pretty_on_stdout(pretty)
    assert "total" in pretty.out


def test_monitors_get_unknown_id(kn):
    res = kn("monitors-v1", "get", "mon_000000000000000000000000")
    assert res.code == 8, (res.out, res.err)  # invalid request
    data = res.yaml()
    assert data["code"] == "not_found"
    assert data["request_id"]


def _delete_leftovers(kn):
    """Delete monitors an interrupted earlier run left behind."""
    res = kn("monitors-v1", "list", "--name", E2E_PREFIX, "--limit", "100")
    assert res.code == 0, res.err
    for m in res.yaml()["data"]:
        if (m.get("name") or "").startswith(E2E_PREFIX):
            gone = kn("monitors-v1", "delete", m["id"], "--yes")
            assert gone.code == 0, (m["id"], gone.out, gone.err)


@pytest.fixture(scope="module")
def no_leftovers(kn):
    """Free the slots of v1 and v2 monitors an interrupted run left, before either lifecycle creates one."""
    _delete_leftovers(kn)
    _delete_live_leftovers(kn)


def test_monitor_lifecycle(kn, no_leftovers):

    name = e2e_name()
    res = kn("monitors-v1", "create", "new Rust compiler releases", "--name", name,
             "--max-results", "3")
    # A full organization fails loudly instead of skipping: a silent skip would
    # hide that the lifecycle stopped being tested. Free some monitors (pause or
    # delete leftovers) in the organization that owns KEENABLE_API_KEY.
    assert "monitor_limit_reached" not in res.out, (
        "the organization behind KEENABLE_API_KEY is at its active-monitor limit "
        "(v1 and v2 monitors count together); pause or delete unused monitors there")
    assert res.code == 0, (res.out, res.err)
    created = res.yaml()
    mon_id = created["id"]
    try:
        assert mon_id.startswith("mon_")
        assert created["name"] == name
        assert created["status"] == "active"
        assert created["search"]["query"] == "new Rust compiler releases"
        assert created["search"]["max_results"] == 3
        assert created["schedule"] is None

        got = kn("monitors-v1", "get", mon_id)
        assert got.code == 0, got.err
        assert got.yaml()["id"] == mon_id
        for gone_field in ("agent_run_id", "backfill", "memory_scope",
                           "estimated_cost_usd", "cost_this_month_usd"):
            assert gone_field not in got.yaml(), gone_field

        got_json = kn("monitors-v1", "get", mon_id, "--json")
        assert got_json.code == 0, got_json.err
        # Same fields, in the same order (YAML parses the timestamps, so
        # compare the keys and the id rather than whole values).
        assert list(got_json.json()) == list(got.yaml())
        assert got_json.json()["id"] == mon_id
        assert got_json.err == ""
        got_pretty = kn("monitors-v1", "get", mon_id, "-p")
        assert_pretty_on_stdout(got_pretty)
        assert name in got_pretty.out and mon_id in got_pretty.out

        # A new monitor has no results yet; the list shape is still there.
        results = kn("monitors-v1", "results", mon_id)
        assert results.code == 0, (results.out, results.err)
        assert results.yaml()["data"] == []
        assert results.yaml()["has_more"] is False

        paused = kn("monitors-v1", "pause", mon_id)
        assert paused.code == 0, paused.err
        assert paused.yaml()["status"] == "paused"

        resumed = kn("monitors-v1", "resume", mon_id)
        assert resumed.code == 0, resumed.err
        assert resumed.yaml()["status"] == "active"
    finally:
        deleted = kn("monitors-v1", "delete", mon_id, "--yes")
        assert deleted.code == 0, (deleted.out, deleted.err)

    gone = kn("monitors-v1", "get", mon_id)
    assert gone.code == 8, (gone.out, gone.err)
    assert gone.yaml()["code"] == "not_found"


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
    listed = kn("monitors", "list", "--status", "deleted", "--name", name)
    assert listed.code == 0, (listed.out, listed.err)
    deleted = [m for m in listed.yaml()["data"] if m["id"] == mon_id]
    assert deleted and deleted[0]["status"] == "deleted", listed.out


def _deliveries(kn, mon_id, *args):
    res = kn("monitors", "deliveries", mon_id, *args)
    assert res.code == 0, (res.out, res.err)
    return res.yaml()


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
