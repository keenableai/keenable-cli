/// `eprintln!` that never panics: when stderr's reader is gone (`2>&1 | head`)
/// the rest of the human output is dropped instead of crashing with exit 101.
macro_rules! eprintln {
    () => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr());
    }};
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

/// One line of pretty result text on stdout (`ui::out`), formatted like
/// `eprintln!`; `outln!()` prints an empty line. Pretty results go here,
/// everything else people read (headers, hints, errors) to `eprintln!`.
macro_rules! outln {
    () => {
        $crate::ui::out("")
    };
    ($($arg:tt)*) => {
        $crate::ui::out(&format!($($arg)*))
    };
}

/// `eprint!` that never panics (see `eprintln!`).
macro_rules! eprint {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = write!(std::io::stderr(), $($arg)*);
    }};
}

mod api;
mod commands;
mod config;
mod constants;
mod daemon;
mod env;
mod filter;
mod net;
mod output;
mod retry;
mod ui;
mod update;

use clap::{Parser, Subcommand};
use output::Output;

#[derive(Parser)]
#[command(
    name = "keenable",
    about = "Keenable CLI: web search, page fetch and monitors for AI agents, from your terminal or over MCP",
    version,
    after_help = "Get started:\n  keenable search \"query\"                  Search the web (works without login)\n  keenable search \"query\" -p               Same, but pretty-printed for humans\n  keenable search \"query\" --json           Same, as compact JSON (for scripts)\n  keenable search \"query\" --jq '.results[].url'   Just the URLs, one per line\n  keenable fetch https://example.com -p    Read a page as markdown (works without login)\n  keenable login                           Authenticate (agent-friendly device flow)\n  keenable status                          Show the account, key and balance in use\n  keenable doctor                          Check the setup: network, key, daemon, MCP clients\n  printenv KEENABLE_API_KEY | keenable login --api-key -\n                                           Save an API key (CI, servers)\n  keenable configure-mcp --all             Configure Keenable MCP in all detected clients\n  keenable setup skills                    Install the agent skills in detected coding agents\n  keenable monitors create \"topic\" --every 1d   Watch the web for news (needs login)\n  keenable completion <SHELL>              Tab completion for bash, zsh, fish, PowerShell, elvish\n  keenable docs [topic]                    Open the docs (e.g. keenable docs errors invalid_api_key)\n\nEnvironment (headless agents, CI):\n  KEENABLE_API_KEY              API key for search, fetch and monitors (overrides the saved key)\n  KEENABLE_YES=1                Act as --yes for configure-mcp, reset and setup skills (not monitors delete)\n  KEENABLE_NON_INTERACTIVE=1    Make `keenable login` run as `keenable login --non-interactive`\n\nNetwork:\n  Trusts the bundled Mozilla roots plus your OS certificate store.\n  SSL_CERT_FILE / SSL_CERT_DIR  PEM CA certificates to trust instead of the OS store\n                                (e.g. your TLS-inspecting proxy's CA)\n  HTTPS_PROXY / ALL_PROXY       Proxy URL (http://user:password@host:port); NO_PROXY to bypass\n  keenable search \"query\" -p -v            Show the proxy, trusted CAs and the full error chain\n\nDocs: https://docs.keenable.ai/cli (or run `keenable docs`)\nReport a bug: https://github.com/keenableai/keenable-cli/issues/new/choose"
)]
struct Cli {
    /// Show network details: proxy in use, trusted CA sources, and the full
    /// error chain on failure (also bypasses the background daemon)
    #[arg(short = 'v', long, global = true)]
    verbose: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum ConfigAction {
    /// Set a config value
    Set {
        /// Config key
        key: String,
        /// Config value
        value: String,
    },
    /// Get a config value
    Get {
        /// Config key
        key: String,
    },
    /// Remove a config value
    Unset {
        /// Config key
        key: String,
    },
}

#[derive(Subcommand)]
enum Commands {
    /// Authenticate with Keenable and provision an API key
    #[command(
        after_help = "Agent-friendly device flow: shows a code for the user to approve.\nWorks on local machines, remote servers, and agent environments.\n\nWith --api-key, saves the key directly (useful for CI and servers).\n\nAgents that can't wait on one command can log in in two steps:\n  1. keenable login --non-interactive prints one line of JSON and exits:\n     {\"browser_url\": ..., \"verification_code\": ..., \"expires_in\": 600, \"interval\": 5,\n      \"next_step\": [\"keenable\", \"login\", \"--complete\", \"<DEVICE_CODE>\",\n                   \"--interval\", \"5\", \"--expires-at\", \"<UNIX_TIME>\"]}\n     Show the person browser_url and verification_code. Run next_step as argv\n     (not through a shell). The device code appears only there, never on stderr.\n  2. Run next_step: it waits for the approval until the code expires, saves the\n     key and prints {\"ok\":true}, plus org_id, key_id and label when the API sends them.\n  To keep the code out of the process list, replace it with - and pipe it in:
    printf '%s\\n' \"$DEVICE_CODE\" | keenable login --complete - --interval 5 --expires-at ...
  The device code is short-lived (expires_in seconds) and single-use: a code that\n  expired or was already used needs a new --non-interactive.\n  On failure, both steps print a JSON error ({\"error\", \"message\", \"hint\", ...}) on\n  stdout and a one-line summary on stderr. Exit codes: 1 expired, denied or invalid\n  code, or a local error; 7 network; 9 the login service keeps failing (the code\n  is still valid: run the same --complete again later). When the API refuses the\n  code request, --non-interactive exits like search and fetch: 3 auth, 4 rate\n  limited, 5 out of credits, 6 not found (e.g. a wrong KEENABLE_API_URL path),\n  8 invalid request, 9 server error.\n  With KEENABLE_NON_INTERACTIVE=1 in the environment, a plain `keenable login` runs as\n  `keenable login --non-interactive` (--api-key and --complete are unchanged).\n\nAfter login, run: keenable configure-mcp --all (or keenable setup skills)\n\nExamples:\n  keenable login                             Device flow (agent-friendly)\n  keenable login --non-interactive           Agent step 1: print the link and code as JSON\n  KEENABLE_NON_INTERACTIVE=1 keenable login  Same as --non-interactive\n  keenable login --complete <DEVICE_CODE>    Agent step 2 (run next_step): wait for approval, save the key\n  printenv KEENABLE_API_KEY | keenable login --api-key -\n                                             Save a key from stdin (stays out of\n                                             the process list and shell history)\n  keenable login --api-key \"$KEY\"            Save API key directly (visible to other\n                                             processes; an empty key is refused, exit 1)\n  keenable login -v                          Show proxy, trusted CAs and full errors\n\nBehind a corporate proxy: set HTTPS_PROXY, and SSL_CERT_FILE to your company's CA bundle\nif it inspects TLS."
    )]
    Login {
        /// API key to save directly (skips browser login); `-` reads it from stdin
        #[arg(long = "api-key")]
        api_key: Option<String>,
        /// Request a device code, print it as one line of JSON and exit (agent step 1)
        #[arg(long = "non-interactive", conflicts_with_all = ["api_key", "complete"])]
        non_interactive: bool,
        /// Wait for approval of this device code and save the key (agent step 2); `-` reads the code from stdin
        #[arg(
            long = "complete",
            value_name = "DEVICE_CODE",
            conflicts_with = "api_key",
            allow_hyphen_values = true
        )]
        complete: Option<String>,
        /// Seconds between polls, from next_step (default 5)
        #[arg(long, value_name = "SECS", requires = "complete")]
        interval: Option<u64>,
        /// When the device code expires, in Unix seconds, from next_step (default: wait 10 minutes)
        #[arg(long = "expires-at", value_name = "UNIX_TIME", requires = "complete")]
        expires_at: Option<u64>,
    },

    /// Show who the CLI calls the API as: account, key, balance
    #[command(
        after_help = "Shows where the API key comes from (--api-key, KEENABLE_API_KEY or the saved key), the\nuser and organization it belongs to, the organization's balance, the API address and the\nsearch mode set in keenable config. Keys are shown masked (keen_…wxyz). Without a key, says so\nand exits 0 without calling the API. The key is checked with GET /v1/auth/user and the balance\nread with GET /v1/billing (both free). The report goes to stdout, warnings and hints to stderr.\n\nExamples:\n  keenable status                         Account at a glance (for humans)\n  keenable status --json                  The same as compact JSON (for scripts and agents)\n  KEENABLE_API_KEY=\"$KEY\" keenable status   Check a specific key (or --api-key)\n  keenable status -v                      Show proxy, trusted CAs and full errors\n\nNot logged in? Run: keenable login\n\nExit codes:\n  0 success, also without a key   1 other error   2 invalid arguments\n  3 the key was rejected   4 rate limited   5 out of credits   6 not found (check\n  KEENABLE_API_URL)   7 network   8 invalid request   9 server error (retry later)\nIf only the balance can't be read, it is left out with a warning, and the exit code is 0.\nWith --json, an error is printed as JSON on stdout plus a one-line summary on stderr."
    )]
    Status {
        /// Print compact JSON on stdout instead of text
        #[arg(long)]
        json: bool,

        /// API key to check (overrides the stored key)
        #[arg(long = "api-key")]
        api_key: Option<String>,
    },

    /// Check the CLI's setup: version, network, API key, daemon and MCP clients
    #[command(
        after_help = "Runs local and remote health checks and reports each as ok, warn or fail, with the fix:\n  cli_version    this version, and whether a newer release is out\n  api_url        KEENABLE_API_URL, when set, is a valid API address\n  certificates   SSL_CERT_FILE / SSL_CERT_DIR are usable; which CAs are trusted\n  proxy          the proxy requests go through (passwords are never shown)\n  api_reachable  the API answers (keyless GET /v1/billing, free)\n  api_key        where the key comes from and whether the API accepts it (GET /v1/auth/user, free)\n  daemon         whether the background daemon runs, and is this binary's version and build\n  mcp_clients    each detected AI client: configured or not, and any issues\nChanges nothing: no config is written, and the daemon is neither started nor stopped.\nThe stored key is sent only to the API address it was saved for.\n\nExamples:\n  keenable doctor                          Checks at a glance (for humans)\n  keenable doctor --json                   {\"ok\": bool, \"checks\": [...]} on stdout (for scripts)\n  KEENABLE_API_KEY=\"$KEY\" keenable doctor   Check a specific key (or --api-key)\n  keenable doctor -v                       Also show the proxy, trusted CAs and full errors\n\nThen fix what it reports, e.g.: keenable login, keenable configure-mcp --all\n\nExit codes:\n  0 no check failed (warnings allowed)   1 at least one check failed   2 invalid arguments"
    )]
    Doctor {
        /// Print compact JSON on stdout instead of text
        #[arg(long)]
        json: bool,

        /// API key to check (overrides the stored key)
        #[arg(long = "api-key")]
        api_key: Option<String>,
    },

    /// Remove stored credentials and API key
    #[command(
        after_help = "Removes the API key saved for the current API address from ~/.keenable/ and stops the\nbackground daemon. Client MCP configs keep their copy of the key: remove it with\n`keenable reset --all`.\n\nExamples:\n  keenable logout                 Remove the saved key\n  keenable reset --all            Also remove Keenable (and its key) from your AI clients"
    )]
    Logout,

    /// Configure Keenable MCP in your AI clients
    #[command(
        name = "configure-mcp",
        after_help = "Without flags, shows which clients are detected and configured.\nWith client flags, configures the selected clients.\n\nSupported clients:\n  --claude-code, --cursor, --devin (Devin Desktop),\n  --windsurf (legacy Windsurf path), --codex, --opencode\n\nExamples:\n  keenable configure-mcp                  Show status of all detected clients\n  keenable configure-mcp --cursor         Configure Cursor only\n  keenable configure-mcp --all            Configure all detected clients\n  keenable configure-mcp --claude-code --cursor   Configure specific clients\n  keenable configure-mcp --all --yes      Configure without confirmation (CI; agents: ask the user first)\n  KEENABLE_YES=1 keenable configure-mcp --all   Same, set once in the environment\n  keenable configure-mcp --claude-code --keep-builtin-tools   Add Keenable, keep WebSearch/WebFetch on\n  keenable configure-mcp --all --yes --verify   Configure, then check that a search works\n  keenable configure-mcp --verify         Check without configuring anything\n\nBefore changing anything it lists each client, the files it writes, and the project\n.claude/settings.local.json files whose allow lists lose WebSearch/WebFetch (also with --yes).\nWithout a terminal on stdin it needs --yes or KEENABLE_YES=1 (it writes your clients' configs),\nunless you chose \"Proceed and don't ask again\" at an earlier prompt (undo it with\n`keenable config unset skip_setup_confirmation`). Run inside Claude Code (CLAUDECODE=1), a run\nthat changes Claude Code's own tool permissions needs --yes on the command line: KEENABLE_YES\nand \"don't ask again\" don't count for it.\n\nEvery file it changes is logged in ~/.keenable/changes.jsonl (keys added and removed, with the\nprevious value; MCP entries by name only). `keenable reset` undoes the changes, putting back the\nallow entries it removed.\n\n--verify runs one search (\"keenable\", 1 result) against https://api.keenable.ai, the API\nclient configs point at, with the key they get (keyless without one), and prints\n`Verify: search ok (87 ms)`. Alone, it searches once with each key the configured clients\nhold (`Verify (Cursor): …`). If a search fails, or a client can't be checked (its entry points\nat another server, or its config can't be read), configure-mcp exits 1.\n\nTo check the whole setup (network, key, daemon, clients), run: keenable doctor"
    )]
    ConfigureMcp(ConfigureMcpArgs),

    /// Install Keenable agent skills and MCP in your coding agents
    #[command(
        after_help = "Without a subcommand, shows which agents have the Keenable skills and whether they are\nup to date, and points at the next step.\n\nSkills teach coding agents (Claude Code, Codex, Cursor, Gemini CLI, OpenCode, Windsurf,\nDevin, GitHub Copilot) to search and read the web with `keenable search` and `keenable fetch`.\nThey are built into this binary, so the installed skills always match the installed CLI.\nMCP is the other way in: the agent calls Keenable's hosted MCP server instead of the CLI.\n\nExamples:\n  keenable setup                          Show skills status for detected agents\n  keenable setup skills                   Install the skills for every detected agent (asks first)\n  keenable setup skills --agent claude-code,codex   Only these agents\n  keenable setup skills --project         Into this project (.claude/skills, .agents/skills, ...)\n  keenable setup skills --dry-run         List what would change, change nothing\n  keenable setup skills --yes             Without confirmation (CI; agents: ask the user first)\n  keenable setup skills --remove          Remove the skills this command installed\n  keenable setup mcp --all                Same as keenable configure-mcp --all\n\nAlso available without the CLI: npx skills add keenableai/keenable-cli\nDocs: https://docs.keenable.ai/cli#agent-skills"
    )]
    Setup {
        #[command(subcommand)]
        action: Option<SetupAction>,
    },

    /// Remove Keenable MCP from your AI clients and restore defaults
    #[command(
        after_help = "Without flags, shows which clients have Keenable configured.\nWith client flags, removes Keenable MCP and restores default settings.\n\nSupported clients:\n  --claude-code, --cursor, --devin (Devin Desktop),\n  --windsurf (legacy Windsurf path), --codex, --opencode\n\nExamples:\n  keenable reset                  Show which clients can be reset\n  keenable reset --cursor         Reset Cursor only\n  keenable reset --all            Reset all configured clients\n  keenable reset --all --yes      Reset without confirmation (CI, agents)\n  KEENABLE_YES=1 keenable reset --all   Same, set once in the environment\n\nWithout a terminal on stdin it needs --yes or KEENABLE_YES=1."
    )]
    Reset {
        /// Reset all configured clients
        #[arg(long)]
        all: bool,

        /// Skip the confirmation prompt (for CI and non-interactive use; KEENABLE_YES=1 does the same)
        #[arg(short, long)]
        yes: bool,

        /// Reset Claude Code
        #[arg(long)]
        claude_code: bool,

        /// Reset Cursor
        #[arg(long)]
        cursor: bool,

        /// Reset Devin Desktop (~/.config/devin/mcp_config.json)
        #[arg(long)]
        devin: bool,

        /// Reset Windsurf (legacy ~/.codeium/windsurf/mcp_config.json)
        #[arg(long)]
        windsurf: bool,

        /// Reset Codex
        #[arg(long)]
        codex: bool,

        /// Reset OpenCode
        #[arg(long)]
        opencode: bool,
    },

    /// View or modify CLI configuration
    #[command(
        after_help = "View all settings:\n  keenable config\n\nSet a value:\n  keenable config set <key> <value>\n\nGet a single value:\n  keenable config get <key>\n\nRemove a value:\n  keenable config unset <key>\n\nRun `keenable config` to see the available keys and their allowed values.\n\nskip_setup_confirmation (true/false) is set when you pick \"Proceed and don't ask again\" at the\nconfigure-mcp prompt; turn the question back on with:\n  keenable config unset skip_setup_confirmation"
    )]
    Config {
        #[command(subcommand)]
        action: Option<ConfigAction>,
    },

    /// Search the web (outputs YAML by default, use -p for pretty output or --json for JSON)
    #[command(
        after_help = "Works without login (free tier). Log in for higher rate limits.\n\nExamples:\n  keenable search \"rust async\"                                    YAML output (for agents)\n  keenable search \"rust async\" -p                                 Pretty output (for humans)\n  keenable search \"rust async\" --json                             Compact JSON output (for scripts)\n  echo \"rust async\" | keenable search -                          Read the query from stdin\n  keenable search --batch \"rust async\" \"tokio select\"           One search per query, one JSON line each\n  cat queries.txt | keenable search --batch -                    One query per line from stdin (up to 100)\n  keenable search --batch \"rust async\" \"tokio select\" -p        Each query's results under its own label\n  keenable search \"rust async\" --jsonl                           One JSON line: {\"query\": ..., plus the response}\n  keenable search \"rust async\" --fields title,url                 Only these keys of each result (JSON)\n  keenable search \"rust async\" --jq '.results[].url'              jq filter: one URL per line\n  keenable search \"rust async\" --fields title,url --jq '.results[] | \"\\(.title): \\(.url)\"'\n                                                                  Both: --fields first, then --jq\n  keenable search \"AI news\" --mode realtime                       Fastest response (default mode: pro)\n  keenable search \"AI news\" --site techcrunch.com                 Restrict to site\n  keenable search \"AI news\" --exclude-domain spam.com,ads.net     Never these domains (repeatable)\n  keenable search \"tax forms\" --exclude-domain .gov               Never any host under .gov\n  keenable search \"dodgers braves\" --published-after 2026-01-01   Date filter (YYYY-MM-DD)\n  keenable search \"AI news\" --acquired-after 7d                   Relative date (min, h, d, w, mo, y)\n  keenable search \"AI news\" --acquired-after 2026-01-15T10:30:00Z ISO 8601 datetime\n  keenable search \"rust async\" --snippet-max-length 2000          Longer snippets (180-10000)\n  keenable search \"rust async\" --max-results 25                   More results (1-50, default 10)\n  keenable search \"AI news\" --query-time 2026-01-01T00:00:00Z     Point-in-time search\n  keenable search \"rust async\" --session-id agent-run-42           Group related calls in a session\n  keenable search \"rust async\" --objective \"Find the tokio docs page on spawn_blocking\"   Say what the search is for (used in ranking)\n  keenable search \"query\" --moderation strict                     Remove unsafe results (moderate or strict)\n  KEENABLE_API_KEY=\"$KEY\" keenable search \"rust async\"          Use a specific API key (or --api-key)\n  keenable search \"rust async\" -p -v                              Show proxy, trusted CAs and full errors\n  keenable search \"rust async\" -q                                 Quiet: no warnings, hints or header on stderr (errors stay)\n  keenable search \"rust async\" --timeout 10 --retries 4          Fail an attempt after 10s; retry up to 4 times\n\nRetries: a rate limit (429, waiting for its Retry-After up to 30s), a server error (5xx) or a\nnetwork error is retried twice by default, with backoff (1s, 2s, 4s); each retry prints a\n`warning: ... retrying` line on stderr. A timeout is not retried. --retries 0 turns retries off.\n\nA query of \"-\" reads the query from stdin: all of it, trimmed, its lines joined by single spaces\n(with several lines, a warning on stderr points at --batch).\n\nBatch: --batch runs one search per query (up to 100, at most 4 in flight; retries apply to each).\nWith --batch, \"-\" reads one query per line (trimmed; blank lines and lines starting with # skipped).\nOutput is JSON Lines on stdout (--jsonl, implied): one compact object per query, in input order,\n{\"query\": ..., plus the search response} or {\"query\": ..., \"error\": {the error a single search\nprints}}. --fields and --jq apply to each successful line; error lines print whole. -p prints each\nquery's results under its own label. The run fails only when every query failed (exit code of the\nmost common error); otherwise it exits 0, with an `error: \"<query>\": ...` line on stderr per failure.\n\nOutput: YAML on stdout by default. --json prints the same data as compact one-line JSON.\n--fields a,b keeps only those keys in each result; other top-level keys stay. --jq EXPR runs a\njq filter over the JSON and prints each value on its own line, strings without quotes. Both imply\n--json; a field no result has is a warning on stderr. Errors print the JSON error, unfiltered.\n-p prints the results on stdout; the header, warnings, hints and errors go to stderr.\n\nExit codes:\n  0 success   1 other error   2 invalid arguments   3 authentication or permission\n  4 rate limited   5 out of credits   6 the page or site failed (fetch)   7 network\n  8 invalid request   9 server error (retry later)\nOn an error, YAML mode prints the structured error on stdout and a one-line summary on stderr\n(--json: the same error as JSON)."
    )]
    Search(Box<SearchArgs>),

    /// Fetch pages as markdown (outputs YAML by default, use -p for pretty output or --json for JSON)
    #[command(
        after_help = "Without a key, fetch takes the same URLs (up to 20) and options as with one (free tier);\nthe call counts once toward the keyless per-second limit, and each URL once toward the hourly limit.\nWith a key, each URL is billed as one fetch; the call counts as one request toward the rate limit.\n\nExamples:\n  keenable fetch https://example.com                         YAML output\n  keenable fetch https://example.com -p                      Pretty output\n  keenable fetch https://example.com --json                  Compact JSON output\n  keenable fetch https://example.com --fields url,title      Only these keys of the page (JSON)\n  keenable fetch https://example.com --jq .content           The page text alone, as plain text\n  keenable fetch https://a.com https://b.com --fields url,title\n                                                             Each page's keys; a failed entry prints whole\n  keenable fetch https://a.com https://b.com                 Several pages in one call (up to 20)\n  keenable fetch https://a.com https://b.com --jsonl         One JSON line per page or {url, error}\n  printf \"https://a.com\\nhttps://b.com\\n\" | keenable fetch -   URLs from stdin, one per line\n  cat urls.txt | keenable fetch - -p                         Same (blank lines and # comments skipped)\n  keenable fetch https://example.com --max-age-hours 0       Read the live page\n  keenable fetch https://example.com --max-age-hours 24      Re-read the page if the stored copy is older\n  keenable fetch https://example.com --max-age-hours -1      Stored copy only, never the live page\n  keenable fetch https://example.com --prompt \"List all pricing tiers\"     Extract with an LLM\n  keenable fetch https://example.com --schema @plans.json    Typed answer in `structured` (JSON or @file)\n  keenable fetch https://example.com --links 50 --images 5   Links and images found on the page\n  keenable fetch https://example.com --max-chars 200000      Raise the 50000-char content cap\n  keenable fetch https://example.com --session-id agent-run-42   Group with related calls in a session\n  KEENABLE_API_KEY=\"$KEY\" keenable fetch https://example.com   Use a specific API key (or --api-key)\n  keenable fetch https://example.com -p -q                   Quiet: the page only, no header or hints (errors stay)\n  keenable fetch https://example.com -p -v                   Show proxy, trusted CAs and full errors\n  keenable fetch https://example.com --timeout 20 --retries 0   Fail after 20s, never retry\n\nRetries: like search, a 429, 5xx or network error is retried twice by default, with backoff. With a\nkey, only a 429 is retried: a keyed fetch bills every page, and a failure may come after billing.\n\nWith several URLs, YAML prints `results`: one page or `{url, error}` per URL, in order. The command\nfails only when the call fails or every URL failed (exit code of the most common error).\nA \"-\" among the URLs is replaced, in its place, by the URLs read from stdin: one per line, trimmed,\nblank lines and lines starting with # skipped. The total is still 1 to 20.\n--jsonl prints one compact JSON line per URL (the page, or `{url, error}`), in order, instead of\nthe `results` object; the call's other keys (such as `usage`) are not printed. With one URL it is\nthe same as --json.\n\nOutput: YAML on stdout by default. --json prints the same data as compact one-line JSON.\n--fields a,b keeps only those keys of the page (with several URLs: of each page in `results`;\na failed `{url, error}` entry is kept whole).\n--jq EXPR runs a jq filter over the JSON and prints each value on its own line, strings without\nquotes. Both imply --json; a field no page has is a warning on stderr. Errors print the JSON\nerror, unfiltered.\n-p prints the results on stdout; the header, warnings, hints and errors go to stderr.\n\nExit codes:\n  0 success   1 other error   2 invalid arguments   3 authentication or permission\n  4 rate limited   5 out of credits   6 the page or site failed (fetch)   7 network\n  8 invalid request   9 server error (retry later)\nOn an error, YAML mode prints the structured error on stdout and a one-line summary on stderr\n(--json: the same error as JSON)."
    )]
    Fetch(Box<FetchArgs>),

    /// Watch the web for news about a topic (outputs YAML by default, use -p for pretty output or --json for JSON)
    #[command(
        after_help = "A monitor is a standing query: every newly crawled page that is news about its topic is kept as a\nresult of that monitor, and sent to your webhook or returned in scheduled runs. Needs an API key\n(run `keenable login`). Monitors are free for now; an organization holds up to 100 active monitors.\n\nExamples:\n  keenable monitors create \"new open-weights LLM releases\" --every 1d     Daily runs\n  keenable monitors create \"EU AI Act enforcement\" --webhook https://example.com/hook\n                                                                          Each result to a webhook as it is found\n  keenable monitors list -p                                               Your organization's monitors\n  keenable monitors list --json                                           The same as compact JSON (for scripts)\n  keenable monitors list --fields id,name,status                          Only these keys of each monitor (JSON)\n  keenable monitors results mon_123 --jq '.data[].url'                    jq filter: one URL per line\n  keenable monitors results mon_123 --min-importance 4 -p                 The important results it found\n  keenable monitors pause mon_123                                         Stop it for a while\n  keenable monitors delete mon_123 --yes                                  Delete it and its results\n  keenable monitors list -q                                               Quiet: no warnings or hints on stderr (errors stay)\n\nOutput: YAML on stdout by default; --json prints compact one-line JSON; -p prints a readable\nview on stdout, with the header, hints and errors on stderr. --fields a,b keeps only those keys in\neach item of a list (`data`: monitors, results, runs, deliveries) or of the one object (a monitor,\na run); --jq EXPR runs a jq filter over the JSON and prints each value on its own line, strings\nwithout quotes. Both imply --json; errors print the JSON error, unfiltered.\n\nDocs: https://docs.keenable.ai/products/monitors\n\nExit codes:\n  0 success   1 other error   2 invalid arguments   3 authentication or permission\n  4 rate limited   7 network   8 invalid request   9 server error (retry later)\nOn an error, YAML mode prints the structured error on stdout and a one-line summary on stderr\n(--json: the same error as JSON)."
    )]
    Monitors(Box<MonitorsArgs>),

    /// Run a local stdio MCP server that forwards to Keenable's hosted MCP server
    #[command(
        after_help = "For MCP clients that start local servers over stdio only. Reads one JSON-RPC message per\nline on stdin, sends each to Keenable's hosted MCP server (/mcp with an API key, /mcp-public\nwithout) and writes every answer as one line of JSON on stdout. Nothing else goes to stdout;\n-v logs each request on stderr. It keeps the session the server opens (Mcp-Session-Id) and\nends it when stdin closes. A request the server can't be reached for gets a JSON-RPC error\nwith its id. No Node.js needed.\n\nThe key is --api-key, else KEENABLE_API_KEY, else the key `keenable login` saved; without\none it runs keyless (free tier). KEENABLE_API_URL changes the server like for every command.\n\nClient config (Claude Desktop's claude_desktop_config.json and other stdio-only clients):\n  {\n    \"mcpServers\": {\n      \"keenable\": { \"command\": \"keenable\", \"args\": [\"mcp\"] }\n    }\n  }\n\nWith a key that isn't saved by `keenable login`:\n  { \"command\": \"keenable\", \"args\": [\"mcp\"], \"env\": { \"KEENABLE_API_KEY\": \"keen_...\" } }\n\nExamples:\n  keenable mcp                  Serve on stdin/stdout (started by the MCP client)\n  keenable mcp -v               Also log each request on stderr\n\nClients that support remote (HTTP) MCP servers don't need this: run\n`keenable configure-mcp --all` to point them at the hosted server directly."
    )]
    Mcp {
        /// API key to send (overrides KEENABLE_API_KEY and the stored key)
        #[arg(long = "api-key")]
        api_key: Option<String>,
    },

    /// Open the docs page for a topic, or print its URL
    #[command(
        after_help = "Opens the page in your browser when stdout is a terminal. With --print, or when stdout is\npiped, prints only the URL on stdout, so scripts and agents can use it. No API call.\nAn error code that isn't in this CLI's catalog still gets a link, with a warning on stderr.\n\nExamples:\n  keenable docs                                   The CLI reference\n  keenable docs search                            The search section\n  keenable docs errors                            All API errors\n  keenable docs errors invalid_api_key            One error code's section\n  keenable docs errors invalid_api_key --print    Print the URL instead of opening it\n  keenable docs exit-codes --print | pbcopy       Copy a link\n\nAn unknown topic exits 2 and lists the topics. For a command's flags, run `keenable <command> --help`."
    )]
    Docs {
        /// What to read about (case-insensitive; default: the CLI reference)
        #[arg(value_enum, ignore_case = true)]
        topic: Option<commands::docs::Topic>,

        /// An error code, after the `errors` topic (e.g. invalid_api_key)
        #[arg(value_name = "CODE")]
        code: Option<String>,

        /// Print the URL on stdout instead of opening a browser
        #[arg(long)]
        print: bool,
    },

    /// Update keenable to the latest version
    #[command(
        after_help = "Downloads and installs the latest release from GitHub.\nWorks for installs made with the Keenable installer scripts.\nHomebrew installs: use `brew update && brew upgrade keenable-cli` instead.\n\nExamples:\n  keenable update                  Update to the latest version\n  keenable update --check          Show the current and latest versions, install nothing\n  keenable update --check --json   The same as one-line JSON (for scripts)\n  keenable --version               Show the current version\n\n--check prints the current and latest versions, how this binary was installed\n(installer, homebrew or other) and the command that updates it. It exits 0 whether\nor not an update exists, 7 when the latest version can't be fetched from GitHub.\n--json output: {\"current\":\"0.6.1\",\"latest\":\"0.7.0\",\"update_available\":true,\n\"install_method\":\"installer\",\"update_command\":\"keenable update\"}"
    )]
    Update {
        /// Check for a newer release without installing it
        #[arg(long)]
        check: bool,

        /// With --check: print the result as compact JSON on stdout
        #[arg(long, requires = "check")]
        json: bool,
    },

    /// Print a shell completion script (bash, zsh, fish, powershell, elvish)
    #[command(
        after_help = "Prints the script to stdout. Once your shell loads it, Tab completes keenable's subcommands\nand flags. Needs no login and no network.\n\nLoad it each time the shell starts (add the line to the file in brackets):\n  bash        eval \"$(keenable completion bash)\"                  (~/.bashrc)\n  zsh         source <(keenable completion zsh)                   (~/.zshrc, after compinit)\n  fish        keenable completion fish | source                   (~/.config/fish/config.fish)\n  PowerShell  keenable completion powershell | Out-String | Invoke-Expression   ($PROFILE)\n  elvish      eval (keenable completion elvish | slurp)           (~/.config/elvish/rc.elv)\n\nOr save it once, then start a new shell:\n  bash   mkdir -p ~/.local/share/bash-completion/completions\n         keenable completion bash > ~/.local/share/bash-completion/completions/keenable\n         (needs the bash-completion package)\n  zsh    mkdir -p ~/.zfunc && keenable completion zsh > ~/.zfunc/_keenable\n         (and in ~/.zshrc, before compinit: fpath=(~/.zfunc $fpath))\n  fish   mkdir -p ~/.config/fish/completions\n         keenable completion fish > ~/.config/fish/completions/keenable.fish\n\nA saved script lists the commands and flags of the version that wrote it: save it again after\n`keenable update`.\n\nExamples:\n  keenable completion bash              Print the bash script\n  keenable completion zsh > _keenable   Save the zsh script to a file"
    )]
    Completion {
        /// Shell to generate the script for
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },

    /// Print the keenable man page (internal: generates the pages in release archives)
    #[command(
        hide = true,
        after_help = "Without --dir, prints the top-level page (keenable.1, roff) to stdout. With --dir, writes\nkeenable.1 plus one page per subcommand (keenable-search.1, keenable-monitors-create.1, ...)\ninto DIR, creating it if needed. Needs no login and no network.\n\nThe repository commits these pages under man/man1; regenerate them after changing any help text.\n\nExamples:\n  keenable man > keenable.1 && man ./keenable.1   Read the page\n  keenable man --dir man/man1                     Regenerate the committed pages"
    )]
    Man {
        /// Write every page into this directory instead of printing keenable.1
        #[arg(long, value_name = "DIR")]
        dir: Option<std::path::PathBuf>,
    },

    /// Run the background daemon (internal, auto-started)
    #[command(hide = true)]
    Daemon,
}

#[derive(Subcommand)]
enum SetupAction {
    /// Install the Keenable agent skills (keenable, keenable-search, keenable-fetch, research, docs lookup)
    #[command(
        after_help = "Writes each skill (a folder with SKILL.md) into the skills directory of the selected\nagents. Without --agent, every detected agent; without --project, the user-level directory:\n\n  Agent        --agent       User level (default)          --project\n  Claude Code  claude-code   ~/.claude/skills              .claude/skills\n  Codex        codex         ~/.agents/skills              .agents/skills\n  Cursor       cursor        ~/.cursor/skills              .agents/skills\n  Gemini CLI   gemini        ~/.gemini/skills              .agents/skills\n  OpenCode     opencode      ~/.config/opencode/skills     .agents/skills\n  Windsurf     windsurf      ~/.codeium/windsurf/skills    .windsurf/skills\n  Devin        devin         ~/.config/devin/skills        .devin/skills\n  Copilot      copilot       ~/.copilot/skills             .agents/skills\n\nAn absolute CLAUDE_CONFIG_DIR moves Claude Code's user-level folder, and XDG_CONFIG_HOME\nOpenCode's and Devin's (~/.config), unless KEENABLE_HOME is set; --project folders don't move.\n\nBefore changing anything it lists every folder it writes. A skill folder that exists but was\nnot installed by this command (for example by `npx skills add`) is left alone unless --force.\nAfter `keenable update`, run the same command again (same --agent / --project) to update the\nskills; up-to-date skills are not rewritten.\n\nWithout a terminal on stdin it needs --yes or KEENABLE_YES=1. Run inside Claude Code\n(CLAUDECODE=1), installing into Claude Code needs --yes on the command line: the skills\npre-approve `keenable search` and `keenable fetch` (allowed-tools), so KEENABLE_YES doesn't count.\n\nIt never writes or deletes through a link: a link inside a skill folder, or a folder that\nnow resolves elsewhere than where it was installed, is left alone (--force replaces links\nin a folder it replaces). Every skill file it owns (writes, or takes over with --force) is recorded in\n~/.keenable/config.json, and each file it changes is logged in ~/.keenable/changes.jsonl;\n--remove deletes the recorded files.\n\nExamples:\n  keenable setup skills                         Every detected agent, user level\n  keenable setup skills --agent claude-code     Claude Code only\n  keenable setup skills --project --agent codex This project's .agents/skills\n  keenable setup skills --dry-run               Show the plan only\n  keenable setup skills --yes                   No prompt (CI; agents: ask the user first)\n  keenable setup skills --remove --yes          Remove what it installed\n\nAfter installing, start a new agent session so it loads the skills."
    )]
    Skills(SetupSkillsArgs),

    /// Configure Keenable MCP in your AI clients (same as `keenable configure-mcp`)
    #[command(
        after_help = "The same command as `keenable configure-mcp`, with the same flags; see\n`keenable configure-mcp --help`.\n\nExamples:\n  keenable setup mcp                  Show status of all detected clients\n  keenable setup mcp --all            Configure all detected clients\n  keenable setup mcp --cursor --yes   Configure Cursor without confirmation"
    )]
    Mcp(ConfigureMcpArgs),
}

#[derive(clap::Args)]
struct SetupSkillsArgs {
    /// Only these agents (comma list or repeatable); default: every detected agent
    #[arg(long, value_enum, value_delimiter = ',', value_name = "AGENT")]
    agent: Vec<commands::setup::SkillAgent>,

    /// Install into the current project instead of the user-level directories
    #[arg(long)]
    project: bool,

    /// List what would change and change nothing
    #[arg(long)]
    dry_run: bool,

    /// Skip the confirmation prompt (for CI and non-interactive use; KEENABLE_YES=1 does the same)
    #[arg(short, long)]
    yes: bool,

    /// Remove the skills this command installed (only the files it wrote)
    #[arg(long)]
    remove: bool,

    /// Replace skill folders that exist but were not installed by this command
    #[arg(long, conflicts_with = "remove")]
    force: bool,
}

/// `configure-mcp`'s flags, shared with `setup mcp` (its alias).
#[derive(clap::Args)]
struct ConfigureMcpArgs {
    /// Configure all detected clients
    #[arg(long)]
    all: bool,

    /// Skip the confirmation prompt (for CI and non-interactive use; KEENABLE_YES=1 does the same)
    #[arg(short, long)]
    yes: bool,

    /// After configuring, run one search against the production API to check it works
    #[arg(long)]
    verify: bool,

    /// Add Keenable but leave the built-in search tools on: don't deny WebSearch/WebFetch
    /// (Claude Code) or websearch (OpenCode), and don't touch any allow list
    #[arg(long)]
    keep_builtin_tools: bool,

    /// Configure Claude Code
    #[arg(long)]
    claude_code: bool,

    /// Configure Cursor
    #[arg(long)]
    cursor: bool,

    /// Configure Devin Desktop (~/.config/devin/mcp_config.json)
    #[arg(long)]
    devin: bool,

    /// Configure Windsurf (legacy ~/.codeium/windsurf/mcp_config.json)
    #[arg(long)]
    windsurf: bool,

    /// Configure Codex
    #[arg(long)]
    codex: bool,

    /// Configure OpenCode
    #[arg(long)]
    opencode: bool,
}

impl ConfigureMcpArgs {
    async fn run(self) {
        let flags = collect_client_flags(
            self.all,
            self.claude_code,
            self.cursor,
            self.devin,
            self.windsurf,
            self.codex,
            self.opencode,
        );
        commands::configure_mcp::configure_mcp(
            flags,
            self.yes,
            self.verify,
            self.keep_builtin_tools,
        )
        .await;
    }
}

#[derive(clap::Args)]
struct MonitorsArgs {
    #[command(subcommand)]
    action: MonitorsAction,

    #[command(flatten)]
    output: OutputArgs,

    /// API key (overrides stored key)
    #[arg(long = "api-key", global = true)]
    api_key: Option<String>,
}

#[derive(clap::Args)]
struct ScheduleFlags {
    /// Run at this interval, from 1h to 90d (e.g. 6h, 1d, 7d)
    #[arg(long, value_name = "INTERVAL", conflicts_with_all = ["cron", "once"])]
    every: Option<String>,

    /// Run on this five-field cron expression, at most hourly (e.g. "0 9 * * 1-5")
    #[arg(long, value_name = "EXPR", conflicts_with = "once")]
    cron: Option<String>,

    /// IANA time zone for --cron (default UTC)
    #[arg(long, value_name = "TZ", requires = "cron")]
    timezone: Option<String>,

    /// Run once: "now", a delay such as 2h, or a timestamp such as 2026-12-01T12:00:00Z
    #[arg(long, value_name = "WHEN")]
    once: Option<String>,
}

#[derive(clap::Args)]
struct MonitorFlags {
    /// A name for the monitor
    #[arg(long)]
    name: Option<String>,

    /// Results a run returns at most (1-100, default 10)
    #[arg(long = "max-results", value_parser = clap::value_parser!(u64).range(1..=100))]
    max_results: Option<u64>,

    /// Only results on these sites. Repeatable, or a comma list
    #[arg(long = "include-domain", value_name = "DOMAIN", value_delimiter = ',')]
    include_domains: Vec<String>,

    /// Never results on these sites. Repeatable, or a comma list
    #[arg(long = "exclude-domain", value_name = "DOMAIN", value_delimiter = ',')]
    exclude_domains: Vec<String>,

    /// Also return each result's page text (first 6,000 characters, kept 3 days)
    #[arg(long)]
    text: bool,

    #[command(flatten)]
    schedule: ScheduleFlags,

    /// Send events to this public HTTPS address
    #[arg(long, value_name = "URL")]
    webhook: Option<String>,

    /// Webhook events to send (default: the monitor.* and monitor.run.* events, monitor.result.found and monitor.result.changed, and monitor.page.changed once a page is attached; listing events sends only those). Repeatable, or a comma list
    #[arg(long = "event", value_name = "EVENT", value_delimiter = ',')]
    events: Vec<String>,

    /// Your own tag, echoed in every webhook (key=value, repeatable)
    #[arg(long, value_name = "KEY=VALUE", value_parser = commands::monitors::parse_metadata)]
    metadata: Vec<(String, String)>,
}

impl MonitorFlags {
    fn fields(
        self,
        query: Option<String>,
        remove_schedule: bool,
        remove_webhook: bool,
    ) -> commands::monitors::MonitorFields {
        let s = self.schedule;
        commands::monitors::MonitorFields {
            query,
            name: self.name,
            max_results: self.max_results,
            include_domains: self.include_domains,
            exclude_domains: self.exclude_domains,
            text: self.text,
            schedule: commands::monitors::ScheduleArg::from_flags(
                s.every,
                s.cron,
                s.timezone,
                s.once,
                remove_schedule,
            ),
            webhook: self.webhook,
            events: self.events,
            remove_webhook,
            metadata: self.metadata,
            status: None,
        }
    }
}

#[derive(Subcommand)]
enum MonitorsAction {
    /// Create a monitor
    #[command(
        after_help = "The monitor starts empty: it matches only pages crawled after it is created.\nWithout a schedule, runs happen only with `keenable monitors trigger`.\nThe answer carries webhook.secret (whsec_...) once: store it to check signatures.\n\nExamples:\n  keenable monitors create \"new open-weights LLM releases\" --every 1d\n  keenable monitors create \"Series A rounds in robotics\" --cron \"0 9 * * 1-5\" --timezone Europe/Paris\n  keenable monitors create \"Rust releases\" --include-domain blog.rust-lang.org --max-results 5\n  keenable monitors create \"CVE in OpenSSL\" --webhook https://example.com/hook      Each result as it is found\n  keenable monitors create \"q\" --idempotency-key run-42      Safe to retry: the same key returns the same monitor"
    )]
    Create {
        /// The topic in plain words, e.g. "new open-weights LLM releases"
        query: String,

        #[command(flatten)]
        flags: MonitorFlags,

        /// Make a retry safe: within 24 hours the same key and body return the monitor the first call created
        #[arg(long = "idempotency-key", value_name = "KEY")]
        idempotency_key: Option<String>,
    },

    /// List your organization's monitors, newest first
    #[command(
        after_help = "Examples:\n  keenable monitors list\n  keenable monitors list --status active -p\n  keenable monitors list --name robotics --limit 5"
    )]
    List {
        /// Only monitors with this status
        #[arg(long, value_parser = ["active", "paused", "disabled", "completed"])]
        status: Option<String>,

        /// Only monitors whose name contains this
        #[arg(long)]
        name: Option<String>,

        /// How many to return (1-100, default 50)
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=100))]
        limit: Option<u64>,

        /// next_cursor of the previous page
        #[arg(long)]
        cursor: Option<String>,
    },

    /// Show one monitor
    #[command(after_help = "Example:\n  keenable monitors get mon_123 -p")]
    Get {
        /// The monitor's id (mon_...)
        id: String,
    },

    /// Change a monitor's name, query, schedule, sites or webhook
    #[command(
        after_help = "Only the flags you pass change; the rest stays.\n\nExamples:\n  keenable monitors update mon_123 --query \"open-weights LLM releases and benchmarks\"\n  keenable monitors update mon_123 --every 6h\n  keenable monitors update mon_123 --no-schedule            Run only when triggered\n  keenable monitors update mon_123 --no-webhook             Stop sending events"
    )]
    Update {
        /// The monitor's id (mon_...)
        id: String,

        /// A new topic
        #[arg(long)]
        query: Option<String>,

        #[command(flatten)]
        flags: MonitorFlags,

        /// Remove the schedule: runs happen only with `keenable monitors trigger`
        #[arg(long = "no-schedule", conflicts_with_all = ["every", "cron", "once"])]
        no_schedule: bool,

        /// Remove the webhook
        #[arg(long = "no-webhook", conflicts_with_all = ["webhook", "events"])]
        no_webhook: bool,
    },

    /// Pause a monitor: it stops finding results until resumed
    #[command(after_help = "Example:\n  keenable monitors pause mon_123")]
    Pause {
        /// The monitor's id (mon_...)
        id: String,
    },

    /// Resume a paused monitor
    #[command(after_help = "Example:\n  keenable monitors resume mon_123")]
    Resume {
        /// The monitor's id (mon_...)
        id: String,
    },

    /// Delete a monitor and every result it found (cannot be undone)
    #[command(
        after_help = "Asks first, naming the monitor. Without a terminal it refuses (exit 1, code: confirmation_required)\nunless --yes is on the command line: KEENABLE_YES does not apply, since the delete cannot be undone.\nAgents: confirm with the user before passing --yes. To stop a monitor for a while, pause it instead.\n\nExamples:\n  keenable monitors delete mon_123\n  keenable monitors delete mon_123 --yes   After the user agreed\n  keenable monitors pause mon_123          Stop it without losing its results"
    )]
    Delete {
        /// The monitor's id (mon_...)
        id: String,

        /// Delete without asking (only this flag: KEENABLE_YES does not apply here)
        #[arg(short, long)]
        yes: bool,
    },

    /// Start a run now, outside the schedule
    #[command(
        after_help = "The run collects the results found since the previous run. Check it with `keenable monitors run <id> <run_id>`.\n\nExample:\n  keenable monitors trigger mon_123"
    )]
    Trigger {
        /// The monitor's id (mon_...)
        id: String,
    },

    /// List a monitor's runs, newest first
    #[command(
        after_help = "Examples:\n  keenable monitors runs mon_123 -p\n  keenable monitors runs mon_123 --limit 1"
    )]
    Runs {
        /// The monitor's id (mon_...)
        id: String,

        /// How many to return (1-100, default 50)
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=100))]
        limit: Option<u64>,

        /// next_cursor of the previous page
        #[arg(long)]
        cursor: Option<String>,
    },

    /// Show one run and its results
    #[command(after_help = "Example:\n  keenable monitors run mon_123 run_456 -p")]
    Run {
        /// The monitor's id (mon_...)
        id: String,

        /// The run's id
        run_id: String,
    },

    /// List the results a monitor found, newest first (its last 500)
    #[command(
        after_help = "One result per story: same_story counts the copies left out.\n\nExamples:\n  keenable monitors results mon_123 -p\n  keenable monitors results mon_123 --min-importance 4    Only the results not to be missed"
    )]
    Results {
        /// The monitor's id (mon_...)
        id: String,

        /// How many to return (1-100, default 50)
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=100))]
        limit: Option<u64>,

        /// next_cursor of the previous page
        #[arg(long)]
        cursor: Option<String>,

        /// Only results rated at least this important to the topic (1-5)
        #[arg(long = "min-importance", value_parser = clap::value_parser!(u8).range(1..=5))]
        min_importance: Option<u8>,
    },

    /// List a monitor's webhook deliveries of the last 7 days
    #[command(
        after_help = "The place to look when a webhook seems quiet.\n\nExample:\n  keenable monitors deliveries mon_123 -p"
    )]
    Deliveries {
        /// The monitor's id (mon_...)
        id: String,

        /// How many to return (1-100, default 50)
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=100))]
        limit: Option<u64>,

        /// next_cursor of the previous page
        #[arg(long)]
        cursor: Option<String>,
    },

    /// Count your organization's monitors by status and schedule
    #[command(after_help = "Example:\n  keenable monitors stats -p")]
    Stats,
}

#[derive(clap::Args)]
struct FetchArgs {
    /// URLs to fetch (1 to 20, each once, with or without an API key); "-" reads URLs from stdin, one per line
    // The 1-to-20 count is checked after "-" is expanded (`stdin_args::resolve_urls`).
    #[arg(value_name = "URL", required = true, num_args = 1..)]
    urls: Vec<String>,

    /// Truncate content at this many characters (default: 50000)
    #[arg(long = "max-chars", value_parser = clap::value_parser!(u64).range(1..))]
    max_chars: Option<u64>,

    /// Extraction instruction: an LLM reads the page and returns only
    /// this instruction's output instead of the full page (max 2000 chars)
    #[arg(long)]
    prompt: Option<String>,

    /// Oldest stored copy to accept, in hours (0 to 720, fractions allowed); 0 reads the live page,
    /// -1 reads only the stored copy, of any age, never the live page
    #[arg(
        long = "max-age-hours",
        value_name = "HOURS",
        allow_negative_numbers = true,
        value_parser = commands::search::parse_max_age_hours
    )]
    max_age_hours: Option<f64>,

    /// Deprecated alias of `--max-age-hours 0`, kept for scripts written for 0.6.0
    #[arg(long, hide = true)]
    live: bool,

    /// JSON Schema (root type object, inline or @file) for a typed answer in `structured`
    #[arg(long, value_name = "JSON|@FILE", value_parser = commands::search::parse_schema)]
    schema: Option<serde_json::Value>,

    /// Return up to N links found on the page (1 to 1000)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..=1000))]
    links: Option<u64>,

    /// Return up to N images from the page (0 to 25)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(0..=25))]
    images: Option<u64>,

    /// Session ID that groups related searches and fetches (e.g. one agent run)
    #[arg(long = "session-id", value_name = "ID")]
    session_id: Option<String>,

    /// With several URLs, print JSON Lines: one compact JSON object per URL (the page, or {url, error}) instead of the {results: [...]} object
    #[arg(long, conflicts_with = "pretty")]
    jsonl: bool,

    #[command(flatten)]
    request: RequestArgs,

    #[command(flatten)]
    output: OutputArgs,

    /// API key (overrides stored key)
    #[arg(long = "api-key")]
    api_key: Option<String>,
}

#[derive(clap::Args)]
struct SearchArgs {
    /// Search query; "-" reads the query from stdin (to search for "-" itself, pipe it in: echo - | keenable search -). With --batch: one or more queries, each its own search, and "-" reads one query per line from stdin
    // More than one only with --batch (`check_search_queries`).
    #[arg(value_name = "QUERY", value_parser = commands::search::parse_query, required = true, num_args = 1..)]
    query: Vec<String>,

    /// Run one search per query: each QUERY, or each line of stdin with "-" (blank and # lines skipped; up to 100 queries, at most 4 in flight). Prints JSON Lines (implies --jsonl); -p prints each query's results under its own label
    #[arg(long)]
    batch: bool,

    /// Print JSON Lines: one compact JSON object per query, {"query": ..., plus the search response} or {"query": ..., "error": {...}}. Implied by --batch
    #[arg(long, conflicts_with = "pretty")]
    jsonl: bool,

    /// Search mode: "pro" for deeper retrieval, or "realtime" for the fastest response.
    /// Without it, `keenable config` default_search_mode applies, then your organization's
    /// mode, then "pro". A forced_search_mode set with `keenable config` overrides this flag
    /// (a different --mode then prints a warning on stderr)
    #[arg(long, value_parser = commands::search::mode_value_parser())]
    mode: Option<String>,

    /// Restrict results to a specific site (e.g. "docs.rs")
    #[arg(long)]
    site: Option<String>,

    /// Never return results from this host or its subdomains. Repeatable, or a comma list (a.com,b.com); at most 1,000 distinct entries. A public suffix with a leading dot (.gov, .co.uk) excludes every host under it; a dot or wildcard on any other host (.un.org, *.un.org) and a bare suffix (com) are rejected, as are paths and IPs. Private-suffix hosts like github.io are accepted
    #[arg(long = "exclude-domain", value_name = "DOMAIN", value_delimiter = ',')]
    exclude_domains: Vec<String>,

    /// Filter to pages acquired/indexed after this date (YYYY-MM-DD, ISO 8601, or relative e.g. 7d, 3mo, 1y)
    #[arg(long)]
    acquired_after: Option<String>,

    /// Filter to pages acquired/indexed before this date (YYYY-MM-DD, ISO 8601, or relative e.g. 7d, 3mo, 1y)
    #[arg(long)]
    acquired_before: Option<String>,

    /// Filter to pages published after this date (YYYY-MM-DD, ISO 8601, or relative e.g. 7d, 3mo, 1y)
    #[arg(long)]
    published_after: Option<String>,

    /// Filter to pages published before this date (YYYY-MM-DD, ISO 8601, or relative e.g. 7d, 3mo, 1y)
    #[arg(long)]
    published_before: Option<String>,

    /// Maximum snippet length in characters (API accepts 180-10000)
    #[arg(long = "snippet-max-length")]
    snippet_max_length: Option<u64>,

    /// Maximum number of results (API accepts 1-50, default 10)
    #[arg(long = "max-results")]
    max_results: Option<u64>,

    /// Point-in-time search: only pages available on or before this timestamp (YYYY-MM-DD, ISO 8601, or relative e.g. 7d, 3mo, 1y)
    #[arg(long)]
    query_time: Option<String>,

    /// Session ID that groups related searches and fetches (e.g. one agent run)
    #[arg(long = "session-id", value_name = "ID")]
    session_id: Option<String>,

    /// What this search is for: what the query leaves out and what earlier searches found, in one to three sentences (at most 1,000 characters). Keenable uses it together with the query to rank results; use it for multi-step or ambiguous searches
    #[arg(long, value_name = "TEXT")]
    objective: Option<String>,

    /// Remove results a safety model judges unsafe: "moderate" or "strict" (stricter). Results are removed, never replaced, so a search can return fewer or none. Without it, or with an empty value, no moderation. Only in "pro" and "realtime" modes, and not for a URL query fetched as-is (the API rejects those, exit 8)
    #[arg(long, value_name = "LEVEL", value_parser = commands::search::parse_moderation_flag)]
    moderation: Option<commands::search::ModerationFlag>,

    #[command(flatten)]
    request: RequestArgs,

    #[command(flatten)]
    output: OutputArgs,

    /// API key (overrides stored key)
    #[arg(long = "api-key")]
    api_key: Option<String>,
}

impl SearchArgs {
    fn filters(&self) -> commands::search::SearchFilters {
        commands::search::SearchFilters {
            site: self.site.clone(),
            exclude_domains: commands::search::trim_domain_entries(self.exclude_domains.clone()),
            acquired_after: self.acquired_after.clone(),
            acquired_before: self.acquired_before.clone(),
            published_after: self.published_after.clone(),
            published_before: self.published_before.clone(),
            query_time: self.query_time.clone(),
        }
    }
}

fn collect_client_flags(
    all: bool,
    claude_code: bool,
    cursor: bool,
    devin: bool,
    windsurf: bool,
    codex: bool,
    opencode: bool,
) -> Vec<String> {
    let pairs: &[(bool, &str)] = &[
        (all, "all"),
        (claude_code, "claude-code"),
        (cursor, "cursor"),
        (devin, "devin"),
        (windsurf, "windsurf"),
        (codex, "codex"),
        (opencode, "opencode"),
    ];
    pairs
        .iter()
        .filter(|(set, _)| *set)
        .map(|(_, name)| name.to_string())
        .collect()
}

async fn run_monitors(action: MonitorsAction, output: Output, api_key: Option<&str>) {
    use commands::monitors::{self as m, View};
    let (call, view) = match action {
        MonitorsAction::Create {
            query,
            flags,
            idempotency_key,
        } => {
            m::create(
                flags.fields(Some(query), false, false),
                idempotency_key,
                output,
                api_key,
            )
            .await;
            return;
        }
        MonitorsAction::Delete { id, yes } => {
            m::delete(&id, yes, output, api_key).await;
            return;
        }
        MonitorsAction::List {
            status,
            name,
            limit,
            cursor,
        } => (m::list_call(status, name, limit, cursor), View::Monitors),
        MonitorsAction::Get { id } => (m::get_call(&id), View::Monitor),
        MonitorsAction::Update {
            id,
            query,
            flags,
            no_schedule,
            no_webhook,
        } => {
            let fields = flags.fields(query, no_schedule, no_webhook);
            if m::monitor_body(&fields, false)
                .as_object()
                .is_some_and(|b| b.is_empty())
            {
                exit_usage_error(
                    &["monitors", "update"],
                    clap::error::ErrorKind::MissingRequiredArgument,
                    "nothing to change: pass at least one flag (see `keenable monitors update --help`)",
                );
            }
            (m::update_call(&id, &fields), View::Monitor)
        }
        MonitorsAction::Pause { id } => (m::status_call(&id, "paused"), View::Monitor),
        MonitorsAction::Resume { id } => (m::status_call(&id, "active"), View::Monitor),
        MonitorsAction::Trigger { id } => (m::trigger_call(&id), View::Run),
        MonitorsAction::Runs { id, limit, cursor } => {
            (m::runs_call(&id, limit, cursor), View::Runs)
        }
        MonitorsAction::Run { id, run_id } => (m::run_call(&id, &run_id), View::Run),
        MonitorsAction::Results {
            id,
            limit,
            cursor,
            min_importance,
        } => (
            m::results_call(&id, limit, cursor, min_importance),
            View::Results,
        ),
        MonitorsAction::Deliveries { id, limit, cursor } => {
            (m::deliveries_call(&id, limit, cursor), View::Deliveries)
        }
        MonitorsAction::Stats => (m::stats_call(), View::Plain),
    };
    m::run(call, view, output, api_key).await;
}

/// `-p` / `--json` (the output mode) and `-q`, of the agent-facing commands
/// (search, fetch, monitors), declared once and flattened into each. Global, so
/// `monitors` takes them before or after its subcommand.
#[derive(clap::Args, Debug, Clone)]
struct OutputArgs {
    /// Pretty-print output for humans instead of YAML
    #[arg(short = 'p', long = "pretty", global = true)]
    pretty: bool,

    /// Print compact JSON on stdout instead of YAML
    #[arg(long, global = true, conflicts_with = "pretty")]
    json: bool,

    /// Print only these keys of each result (search result, fetched page, monitor, run...) or of the one object, as JSON (comma-separated, repeatable; implies --json)
    #[arg(long, value_name = "FIELDS", value_delimiter = ',', value_parser = filter::parse_field, global = true, conflicts_with = "pretty")]
    fields: Vec<String>,

    /// Filter the JSON output with a jq expression; prints each value on its own line, strings raw (implies --json)
    #[arg(long, value_name = "EXPR", value_parser = filter::parse_jq, global = true, allow_hyphen_values = true, conflicts_with = "pretty")]
    jq: Option<filter::Jq>,

    /// Quiet: no warnings, hints, notes, balance line, header or update notice on stderr. Errors, stdout, prompts and a new webhook secret still print
    #[arg(short = 'q', long, global = true)]
    quiet: bool,
}

impl OutputArgs {
    /// The mode the flags of `subcommand` ask for: `--json`, `--fields` and
    /// `--jq` each mean JSON, and each excludes `-p`. clap refuses that
    /// within one level; given on two levels (`monitors --json list -p`) it
    /// can't see the conflict, so it is refused here with the same usage
    /// error (exit 2) and that subcommand's usage line.
    fn output(&self, subcommand: &str) -> Output {
        let json_flag = if self.json {
            Some("--json")
        } else if !self.fields.is_empty() {
            Some("--fields <FIELDS>")
        } else if self.jq.is_some() {
            Some("--jq <EXPR>")
        } else {
            None
        };
        match (self.pretty, json_flag) {
            (true, Some(flag)) => exit_usage_error(
                &[subcommand],
                clap::error::ErrorKind::ArgumentConflict,
                &format!("the argument '{flag}' cannot be used with '--pretty'"),
            ),
            (true, None) => Output::Pretty,
            (false, Some(_)) => Output::Json,
            (false, None) => Output::Yaml,
        }
    }

    /// The `--fields` / `--jq` to apply to a successful answer.
    fn selection(&self) -> filter::Selection {
        filter::Selection::new(self.fields.clone(), self.jq.clone())
    }
}

/// How search and fetch send their request: `--timeout` and `--retries`,
/// declared once and flattened into both.
#[derive(clap::Args, Debug, Clone)]
struct RequestArgs {
    /// Give up on an attempt after this many seconds without a full answer (1 to 300, default 60)
    #[arg(long, value_name = "SECS", default_value_t = retry::DEFAULT_TIMEOUT_SECS, value_parser = clap::value_parser!(u64).range(1..=retry::MAX_TIMEOUT_SECS))]
    timeout: u64,

    /// Retry a rate-limited (429), server (5xx) or network error up to N times, with backoff (0 to 10, default 2). A 429 waits for its Retry-After (up to 30s). A timeout is not retried, and a keyed fetch retries only a 429, since it bills every page
    #[arg(long, value_name = "N", default_value_t = retry::DEFAULT_RETRIES, value_parser = clap::value_parser!(u32).range(0..=i64::from(retry::MAX_RETRIES)))]
    retries: u32,
}

impl RequestArgs {
    fn policy(&self) -> retry::Policy {
        retry::Policy {
            timeout: std::time::Duration::from_secs(self.timeout),
            retries: self.retries,
        }
    }
}

/// The output mode of the agent-facing commands (search, fetch, monitors,
/// `status`, and the agent login steps); None for the management commands,
/// which always print human text.
fn tool_output(command: &Commands) -> Option<Output> {
    match command {
        // Text for people by default; --json is for scripts and agents.
        Commands::Status { json: true, .. } => Some(Output::Json),
        Commands::Status { .. } => Some(Output::Pretty),
        // The agent login steps print one line of JSON for a program.
        command if command.is_agent_login() => Some(Output::Json),
        // `--jsonl` (and `search --batch`, without -p) prints JSON lines.
        Commands::Search(args) => Some(match args.output.output("search") {
            Output::Pretty => Output::Pretty,
            _ if args.batch || args.jsonl => Output::Json,
            mode => mode,
        }),
        Commands::Fetch(args) if args.jsonl => Some(args.output.output("fetch"))
            .map(|mode| if mode.is_human() { mode } else { Output::Json }),
        _ => tool_output_args(command).map(|(name, args)| args.output(name)),
    }
}

/// The `--fields` / `--jq` of the agent-facing commands (empty otherwise).
/// `argv` is the command line without the program name.
fn tool_selection(command: &Commands, argv: &[String]) -> filter::Selection {
    match tool_output_args(command) {
        // clap propagates a global flag given on `monitors` and on its
        // subcommand by keeping only the subcommand's values; read every
        // `--fields` from the command line instead, in order.
        Some((_, args)) if matches!(command, Commands::Monitors(_)) => {
            filter::Selection::new(fields_in_argv(argv), args.jq.clone())
        }
        Some((_, args)) => args.selection(),
        None => filter::Selection::default(),
    }
}

/// Every `--fields` value in `argv` (already accepted by clap), in order,
/// split on commas. Stops at `--`, after which nothing is a flag.
fn fields_in_argv(argv: &[String]) -> Vec<String> {
    let mut fields = Vec::new();
    let mut args = argv.iter();
    while let Some(arg) = args.next() {
        let value = match arg.as_str() {
            "--" => break,
            "--fields" => args.next().map(String::as_str),
            _ => arg.strip_prefix("--fields="),
        };
        fields.extend(
            value
                .into_iter()
                .flat_map(|v| v.split(','))
                .filter_map(|f| filter::parse_field(f).ok()),
        );
    }
    fields
}

/// The output flags of the agent-facing commands, with the subcommand name.
fn tool_output_args(command: &Commands) -> Option<(&'static str, &OutputArgs)> {
    match command {
        Commands::Search(args) => Some(("search", &args.output)),
        Commands::Fetch(args) => Some(("fetch", &args.output)),
        Commands::Monitors(args) => Some(("monitors", &args.output)),
        _ => None,
    }
}

/// Print a usage error the way clap prints its own, for the subcommand at
/// `path`, and exit 2.
fn exit_usage_error(path: &[&str], kind: clap::error::ErrorKind, message: &str) -> ! {
    use clap::CommandFactory;
    let mut cli = Cli::command();
    cli.build();
    let mut command = &mut cli;
    for name in path {
        command = command
            .find_subcommand_mut(name)
            .expect("the path names a subcommand");
    }
    command.error(kind, message).exit()
}

/// More than one search query without `--batch`, and with it `-` twice or
/// more than `MAX_BATCH_QUERIES`: usage errors argv alone shows.
fn check_search_queries(command: &Commands) {
    let Commands::Search(args) = command else {
        return;
    };
    if args.batch {
        if let Err(e) = commands::stdin_args::check_queries(&args.query) {
            exit_usage_error(
                &["search"],
                clap::error::ErrorKind::InvalidValue,
                &e.to_string(),
            );
        }
    } else if let Some(extra) = args.query.get(1) {
        exit_usage_error(
            &["search"],
            clap::error::ErrorKind::UnknownArgument,
            &format!(
                "unexpected argument '{}' found\n\n  tip: quote a query of several words (keenable search \"rust async\"), or pass --batch to run one search per query",
                ui::one_line(extra)
            ),
        );
    }
}

/// The fetch URL count, `-` twice and an argument that is not an http(s)
/// URL: usage errors argv alone shows, so they come before the API URL
/// check and before stdin is read.
fn check_fetch_urls(command: &Commands) {
    let Commands::Fetch(args) = command else {
        return;
    };
    let result = commands::stdin_args::check_urls(&args.urls)
        .map_err(|e| e.to_string())
        .and_then(|()| {
            args.urls
                .iter()
                .filter(|u| *u != "-")
                .try_for_each(|u| commands::search::check_fetch_url(u))
        });
    if let Err(msg) = result {
        exit_usage_error(&["fetch"], clap::error::ErrorKind::InvalidValue, &msg);
    }
}

/// `-` as the search query or among the fetch URLs: read stdin now, after
/// parsing and before any request. A bad input is a usage error (exit 2).
fn read_stdin_args(command: &mut Commands, mode: Option<Output>) {
    use commands::stdin_args as stdin;
    let (name, result) = match command {
        Commands::Search(args) if args.batch => (
            "search",
            stdin::resolve_queries(&mut args.query, || {
                stdin::open_stdin(stdin::SEARCH_BATCH_TERMINAL)
            }),
        ),
        Commands::Search(args) => {
            let query = &mut args.query[0];
            let result = stdin::resolve_query(query, || stdin::read_stdin(stdin::SEARCH_TERMINAL));
            if let Ok(lines @ 2..) = result {
                let warning = format!(
                    "{lines} lines on stdin were joined into one query; use --batch to run one search per line"
                );
                if mode.is_some_and(Output::is_human) {
                    ui::warning(&warning);
                } else {
                    ui::warning_line(&warning);
                }
            }
            ("search", result.map(|_| ()))
        }
        Commands::Fetch(args) => (
            "fetch",
            stdin::resolve_urls(&mut args.urls, || stdin::open_stdin(stdin::FETCH_TERMINAL)),
        ),
        _ => return,
    };
    if let Err(e) = result {
        exit_usage_error(
            &[name],
            clap::error::ErrorKind::InvalidValue,
            &e.to_string(),
        );
    }
}

impl Commands {
    /// `login --non-interactive` or `login --complete`: the agent login
    /// steps, whose output is for a program.
    fn is_agent_login(&self) -> bool {
        matches!(
            self,
            Commands::Login {
                non_interactive,
                complete,
                ..
            } if *non_interactive || complete.is_some()
        )
    }
}

/// `KEENABLE_NON_INTERACTIVE`: a plain `keenable login` (no `--api-key`,
/// no `--complete`) becomes `keenable login --non-interactive`. Read only
/// for that command, so an unrecognized value warns only where it matters.
fn apply_non_interactive_env(command: &mut Commands) {
    if let Commands::Login {
        api_key: None,
        non_interactive: ni @ false,
        complete: None,
        ..
    } = command
        && env::non_interactive()
    {
        *ni = true;
    }
}

/// Fail fast on an invalid `KEENABLE_API_URL` before any command talks to
/// the API. Agent-facing output (search/fetch/monitors without `-p`) also
/// gets the error as YAML or JSON on stdout, like API errors; `output` is
/// None for the management commands, which print human text. Doctor never
/// exits here: it reports an invalid KEENABLE_API_URL as one of its checks.
fn check_api_base(command: &Commands, output: Option<Output>) {
    let needs_api = output.is_some()
        || matches!(
            command,
            Commands::Login { .. }
                | Commands::ConfigureMcp(_)
                | Commands::Setup {
                    action: Some(SetupAction::Mcp(_))
                }
                | Commands::Daemon
                | Commands::Mcp { .. }
        );
    if !needs_api {
        return;
    }
    if let Err(msg) = api::resolved_api_base() {
        api::exit_invalid_api_base(msg, output);
    }
}

fn main() {
    // Before any thread exists (the tokio runtime is built below), so
    // removing env vars is sound. An empty SSL_CERT_FILE/SSL_CERT_DIR would
    // make rustls-native-certs skip the OS store for an empty path; drop it
    // so empty means unset everywhere, including in the spawned daemon.
    for name in net::empty_cert_vars(|n| std::env::var_os(n)) {
        // SAFETY: single-threaded at this point; no other code reads or
        // writes the environment concurrently.
        unsafe { std::env::remove_var(name) };
    }
    // TERM=dumb: no styling anywhere (before clap or any output).
    ui::apply_term_env();
    let cli = Cli::parse();
    // Local generators: synchronous, no API, no update check (completion runs
    // from shell startup files), so skip building the runtime.
    match &cli.command {
        Commands::Completion { shell } => return commands::completion::completion(*shell),
        Commands::Man { dir } => return commands::man::man(dir.as_deref()),
        _ => {}
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to start the async runtime")
        .block_on(run(cli));
}

async fn run(mut cli: Cli) {
    apply_non_interactive_env(&mut cli.command);
    // Worked out once; exits 2 on `-p` with `--json`, `--fields` or `--jq`.
    let mode = tool_output(&cli.command);
    // `-q`: only search, fetch and monitors have it; set before anything
    // they print (the --live warning included).
    let quiet = tool_output_args(&cli.command).is_some_and(|(_, args)| args.quiet);
    ui::set_quiet(quiet);
    // `--jq` already compiled while the flags were parsed (a bad filter is
    // exit 2 before this line), so no request is sent for a typo.
    let argv: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    filter::install(tool_selection(&cli.command, &argv));
    apply_live_alias(&mut cli.command);
    net::set_verbose(cli.verbose);
    match &cli.command {
        Commands::Search(args) => retry::install(args.request.policy()),
        Commands::Fetch(args) => retry::install(args.request.policy()),
        _ => {}
    }
    check_search_queries(&cli.command);
    check_fetch_urls(&cli.command);
    check_api_base(&cli.command, mode);
    // `-` as the query or among the URLs: read stdin now, after the flags
    // and the API URL are known to be valid and before any request.
    read_stdin_args(&mut cli.command, mode);

    // Update check only for human-facing output: awaiting it would add up to
    // ~5s (on cache miss) to agent-facing YAML/JSON commands and the daemon.
    // `update` is excluded because it performs its own explicit check.
    // (`completion` and `man` return in `main` before this: completion runs
    // from shell startup files, where the check would delay every new shell.)
    let wants_update_check = match &cli.command {
        // doctor checks for updates itself (its cli_version check).
        // `mcp`: stdout carries only JSON-RPC, and a client waits on it.
        Commands::Daemon
        | Commands::Mcp { .. }
        | Commands::Update { .. }
        | Commands::Docs { .. }
        | Commands::Doctor { .. } => false,
        // Read-only setup runs promise to change nothing; the update check
        // can write its cache and wait on the network.
        Commands::Setup { action: None } => false,
        Commands::Setup {
            action: Some(SetupAction::Skills(SetupSkillsArgs { dry_run: true, .. })),
        } => false,
        // `-q` drops the notice, so don't ask GitHub for it.
        _ if quiet => false,
        _ => mode.is_none_or(Output::is_human),
    };
    let update_handle =
        wants_update_check.then(|| tokio::spawn(async { update::check_for_update().await }));

    match cli.command {
        Commands::Login {
            non_interactive: true,
            ..
        } => {
            commands::login::login_start().await;
        }
        Commands::Login {
            complete: Some(device_code),
            interval,
            expires_at,
            ..
        } => {
            commands::login::login_complete(&device_code, interval, expires_at).await;
        }
        Commands::Login { api_key, .. } => {
            commands::login::login(api_key.as_deref()).await;
        }
        Commands::Logout => {
            commands::login::logout();
        }
        Commands::Status { ref api_key, .. } => {
            let output = tool_output(&cli.command).unwrap_or(Output::Pretty);
            commands::status::status(output, api_key.as_deref()).await;
        }
        Commands::Doctor { json, api_key } => {
            commands::doctor::doctor(json, api_key.as_deref()).await;
        }
        Commands::ConfigureMcp(args) => args.run().await,
        Commands::Setup { action: None } => commands::setup::status(),
        Commands::Setup {
            action: Some(SetupAction::Mcp(args)),
        } => args.run().await,
        Commands::Setup {
            action: Some(SetupAction::Skills(args)),
        } => commands::setup::skills(commands::setup::SkillsRequest {
            agents: args.agent,
            project: args.project,
            dry_run: args.dry_run,
            yes: args.yes,
            remove: args.remove,
            force: args.force,
        }),
        Commands::Reset {
            all,
            yes,
            claude_code,
            cursor,
            devin,
            windsurf,
            codex,
            opencode,
        } => {
            let flags =
                collect_client_flags(all, claude_code, cursor, devin, windsurf, codex, opencode);
            commands::reset::reset(flags, yes);
        }
        Commands::Config { action } => match action {
            None => commands::config_cmd::config_view(),
            Some(ConfigAction::Set { key, value }) => {
                commands::config_cmd::config_set(&key, &value)
            }
            Some(ConfigAction::Get { key }) => commands::config_cmd::config_get(&key),
            Some(ConfigAction::Unset { key }) => commands::config_cmd::config_unset(&key),
        },
        Commands::Search(args) => {
            let options = commands::search::SearchOptions {
                snippet_max_length: args.snippet_max_length,
                max_results: args.max_results,
                session_id: args.session_id.clone(),
                objective: args.objective.clone(),
                moderation: args.moderation.and_then(|flag| flag.0),
            };
            let mode = mode.expect("search has an output mode");
            if args.batch || args.jsonl {
                commands::search_batch::search_batch(
                    args.query.clone(),
                    args.mode.as_deref(),
                    args.filters(),
                    options,
                    mode,
                    args.api_key.as_deref(),
                )
                .await;
            } else {
                commands::search::search(
                    &args.query[0],
                    args.mode.as_deref(),
                    args.filters(),
                    options,
                    mode,
                    args.api_key.as_deref(),
                )
                .await;
            }
        }
        Commands::Fetch(args) => {
            let FetchArgs {
                urls,
                max_chars,
                prompt,
                max_age_hours,
                live: _,
                schema,
                links,
                images,
                session_id,
                jsonl,
                request: _,
                output: _,
                api_key,
            } = *args;
            commands::search::fetch(
                &urls,
                commands::search::FetchOptions {
                    max_chars,
                    prompt,
                    max_age_hours,
                    schema,
                    links,
                    images,
                    session_id,
                },
                mode.expect("fetch has an output mode"),
                api_key.as_deref(),
                jsonl,
            )
            .await;
        }
        Commands::Monitors(args) => {
            let MonitorsArgs {
                action,
                output: _,
                api_key,
            } = *args;
            run_monitors(
                action,
                mode.expect("monitors has an output mode"),
                api_key.as_deref(),
            )
            .await;
        }
        Commands::Mcp { api_key } => {
            commands::mcp::mcp(api_key.as_deref()).await;
        }
        Commands::Docs { topic, code, print } => {
            match commands::docs::resolve(topic, code.as_deref()) {
                Ok(target) => commands::docs::docs(target, print),
                Err(msg) => exit_usage_error(&["docs"], clap::error::ErrorKind::InvalidValue, &msg),
            }
        }
        Commands::Update { check, json } => {
            if check {
                commands::update_cmd::check(json).await;
            } else {
                commands::update_cmd::update().await;
            }
        }
        Commands::Completion { .. } | Commands::Man { .. } => {
            unreachable!("handled in main before the runtime")
        }
        Commands::Daemon => {
            daemon::run_daemon().await;
        }
    }

    // Show update notification if available
    if let Some(handle) = update_handle
        && let Ok(Some(version)) = handle.await
    {
        eprintln!();
        ui::warning(&format!(
            "A newer version of keenable ({}) is available",
            ui::one_line(&version)
        ));
        ui::hint(&format!("Run: {}", update::update_hint()));
        // `latest`, not the version named above: the check is cached for an
        // hour, so a newer release may be out by the time the link is opened.
        ui::hint(&format!(
            "Latest release notes: {}",
            update::release_notes_url()
        ));
    }
}

const LIVE_DEPRECATED: &str = "--live is deprecated; use --max-age-hours 0";

/// `fetch --live`: becomes `--max-age-hours 0` with a deprecation warning,
/// or a usage error (exit 2) next to `--max-age-hours`. Runs right after
/// parsing, so the conflict comes before the API URL check and stdin.
fn apply_live_alias(command: &mut Commands) {
    let Commands::Fetch(args) = command else {
        return;
    };
    match live_max_age(args.live, args.max_age_hours) {
        Ok(hours) => {
            if args.live {
                ui::warning_line(LIVE_DEPRECATED);
            }
            args.max_age_hours = hours;
        }
        Err(msg) => exit_usage_error(&["fetch"], clap::error::ErrorKind::ArgumentConflict, msg),
    }
}

/// Maps the deprecated `--live` onto `--max-age-hours 0`.
fn live_max_age(live: bool, max_age_hours: Option<f64>) -> Result<Option<f64>, &'static str> {
    match (live, max_age_hours) {
        (false, hours) => Ok(hours),
        (true, None) => Ok(Some(0.0)),
        (true, Some(_)) => Err(
            "--live and --max-age-hours were both given; --live is deprecated, send only --max-age-hours (0 reads the live page)",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fetch_live(args: &[&str]) -> (bool, Option<f64>) {
        let argv = ["keenable", "fetch", "https://example.com"]
            .iter()
            .chain(args);
        match Cli::try_parse_from(argv).expect("args parse").command {
            Commands::Fetch(args) => (args.live, args.max_age_hours),
            _ => panic!("expected the fetch subcommand"),
        }
    }

    #[test]
    fn live_flag_maps_to_max_age_hours_0() {
        let (live, hours) = fetch_live(&["--live"]);
        assert!(live);
        assert_eq!(live_max_age(live, hours), Ok(Some(0.0)));
        let (live, hours) = fetch_live(&["--max-age-hours", "24"]);
        assert_eq!(live_max_age(live, hours), Ok(Some(24.0)));
        assert_eq!(live_max_age(false, None), Ok(None));
    }

    #[test]
    fn live_flag_with_max_age_hours_is_an_error() {
        let (live, hours) = fetch_live(&["--live", "--max-age-hours", "0"]);
        let msg = live_max_age(live, hours).expect_err("both flags are rejected");
        assert!(msg.contains("send only --max-age-hours"), "{msg}");
    }

    #[test]
    fn live_flag_is_hidden_from_help() {
        use clap::CommandFactory;
        let mut cli = Cli::command();
        let help = cli
            .find_subcommand_mut("fetch")
            .expect("fetch is a subcommand")
            .render_long_help()
            .to_string();
        assert!(!help.contains("--live"), "{help}");
    }

    fn search_mode(mode: &str) -> Result<Option<String>, clap::Error> {
        match Cli::try_parse_from(["keenable", "search", "q", "--mode", mode])?.command {
            Commands::Search(search) => Ok(search.mode),
            _ => panic!("expected the search subcommand"),
        }
    }

    #[test]
    fn mode_flag_takes_the_search_modes_and_the_legacy_alias() {
        for mode in ["pro", "realtime", "standard"] {
            assert_eq!(search_mode(mode).unwrap().as_deref(), Some(mode));
        }
    }

    #[test]
    fn mode_flag_rejects_other_values_as_a_usage_error() {
        for bad in ["turbo", "PRO", "standard2"] {
            let err = search_mode(bad).expect_err("invalid mode is rejected");
            assert_eq!(err.exit_code(), 2, "{bad:?}");
            let msg = err.to_string();
            assert!(
                msg.contains("[possible values: realtime, pro]"),
                "{bad:?}: {msg}"
            );
        }
    }

    fn fetch_max_age(args: &[&str]) -> Result<Option<f64>, clap::Error> {
        let argv = ["keenable", "fetch", "https://example.com"]
            .iter()
            .chain(args);
        match Cli::try_parse_from(argv)?.command {
            Commands::Fetch(args) => Ok(args.max_age_hours),
            _ => panic!("expected the fetch subcommand"),
        }
    }

    #[test]
    fn fetch_max_age_hours_takes_minus_1_in_both_spellings() {
        assert_eq!(
            fetch_max_age(&["--max-age-hours", "-1"]).unwrap(),
            Some(-1.0)
        );
        assert_eq!(fetch_max_age(&["--max-age-hours=-1"]).unwrap(), Some(-1.0));
        assert_eq!(
            fetch_max_age(&["--max-age-hours", "-1", "-p"]).unwrap(),
            Some(-1.0)
        );
    }

    fn search_filters(args: &[&str]) -> serde_json::Value {
        let argv = ["keenable", "search", "q"].iter().chain(args);
        let Commands::Search(search) = Cli::try_parse_from(argv).expect("args parse").command
        else {
            panic!("expected the search subcommand");
        };
        search.filters().to_json()
    }

    fn search_options(args: &[&str]) -> serde_json::Value {
        let argv = ["keenable", "search", "q"].iter().chain(args);
        let Commands::Search(search) = Cli::try_parse_from(argv).expect("args parse").command
        else {
            panic!("expected the search subcommand");
        };
        commands::search::SearchOptions {
            moderation: search.moderation.and_then(|flag| flag.0),
            ..Default::default()
        }
        .to_json()
    }

    #[test]
    fn moderation_flag_takes_moderate_or_strict_and_is_absent_by_default() {
        assert_eq!(search_options(&[]), json!({}));
        assert_eq!(
            search_options(&["--moderation", "moderate"]),
            json!({"moderation": "moderate"})
        );
        assert_eq!(
            search_options(&["--moderation", "strict"]),
            json!({"moderation": "strict"})
        );
    }

    #[test]
    fn moderation_flag_counts_an_empty_value_as_not_given() {
        for empty in ["", "  "] {
            assert_eq!(
                search_options(&["--moderation", empty]),
                json!({}),
                "{empty:?}"
            );
        }
        assert_eq!(
            search_options(&["--moderation", " Strict "]),
            json!({"moderation": "strict"})
        );
    }

    #[test]
    fn dash_parses_as_the_query_and_as_a_url() {
        let argv = ["keenable", "search", "-", "-p"];
        let Commands::Search(search) = Cli::try_parse_from(argv).expect("args parse").command
        else {
            panic!("expected the search subcommand");
        };
        assert_eq!(search.query, ["-"]);
        assert!(search.output.pretty);

        let argv = ["keenable", "fetch", "https://a.com", "-", "-p"];
        let Commands::Fetch(fetch) = Cli::try_parse_from(argv).expect("args parse").command else {
            panic!("expected the fetch subcommand");
        };
        assert_eq!(fetch.urls, ["https://a.com", "-"]);
        assert!(fetch.output.pretty);
    }

    #[test]
    fn moderation_flag_rejects_other_values_as_a_usage_error() {
        for bad in ["off", "STRICTER", "none"] {
            let err = Cli::try_parse_from(["keenable", "search", "q", "--moderation", bad])
                .err()
                .expect("invalid value is rejected");
            assert_eq!(err.exit_code(), 2, "{bad:?}");
            assert!(
                err.to_string().contains("moderate, strict"),
                "{bad:?}: {err}"
            );
        }
    }

    #[test]
    fn exclude_flag_absent_by_default() {
        let v = search_filters(&[]);
        assert!(v.get("exclude_domains").is_none());
    }

    #[test]
    fn exclude_flag_accepts_repeats_and_comma_lists() {
        let v = search_filters(&[
            "--exclude-domain",
            "press.un.org,undocs.org",
            "--exclude-domain",
            "who.int",
        ]);
        assert_eq!(
            v["exclude_domains"],
            json!(["press.un.org", "undocs.org", "who.int"])
        );
    }

    #[test]
    fn site_flag_is_kept() {
        let v = search_filters(&["--site", "docs.rs"]);
        assert_eq!(v["site"], json!("docs.rs"));
        assert!(v.get("exclude_domains").is_none());
    }

    #[test]
    fn site_and_exclude_domain_are_both_forwarded() {
        let v = search_filters(&["--site", "a.com", "--exclude-domain", "old.a.com"]);
        assert_eq!(v["site"], json!("a.com"));
        assert_eq!(v["exclude_domains"], json!(["old.a.com"]));
    }

    #[test]
    fn comma_lists_trim_spaces_and_keep_stray_commas() {
        let v = search_filters(&[
            "--exclude-domain",
            " a.com , b.com",
            "--exclude-domain",
            ",spam.com,,",
        ]);
        assert_eq!(
            v["exclude_domains"],
            json!(["a.com", "b.com", "", "spam.com", "", ""])
        );
    }

    #[test]
    fn domain_entries_are_sent_as_typed_for_the_server_to_normalize() {
        let v = search_filters(&[
            "--exclude-domain",
            " https://WWW.UN.org/ ,un.org/press,.gov",
        ]);
        assert_eq!(
            v["exclude_domains"],
            json!(["https://WWW.UN.org/", "un.org/press", ".gov"])
        );
    }

    #[test]
    fn blank_domain_flag_still_reaches_the_server() {
        for (blank, want) in [
            ("", json!([""])),
            (" ", json!([""])),
            (",", json!(["", ""])),
        ] {
            let v = search_filters(&[&format!("--exclude-domain={blank}")]);
            assert_eq!(v["exclude_domains"], want, "{blank:?}");
        }
    }

    #[test]
    fn blank_domain_flag_beside_a_real_one_is_sent() {
        let flag = "--exclude-domain";
        let v = search_filters(&["--exclude-domain=", flag, "a.com", flag, " "]);
        assert_eq!(v["exclude_domains"], json!(["", "a.com", ""]));
        let v = search_filters(&[flag, "a.com,"]);
        assert_eq!(v["exclude_domains"], json!(["a.com", ""]));
    }

    #[test]
    fn date_flags_reach_the_filters() {
        let v = search_filters(&[
            "--acquired-after",
            "7d",
            "--acquired-before",
            "2026-01-01",
            "--published-after",
            "2024-01-01",
            "--published-before",
            "2025-01-01",
            "--query-time",
            "2026-05-01T00:00:00Z",
        ]);
        assert_eq!(
            v,
            json!({
                "acquired_after": "7d",
                "acquired_before": "2026-01-01",
                "published_after": "2024-01-01",
                "published_before": "2025-01-01",
                "query_time": "2026-05-01T00:00:00Z",
            })
        );
    }

    fn monitors_action(args: &[&str]) -> MonitorsAction {
        let argv = ["keenable", "monitors"].iter().chain(args);
        let Commands::Monitors(parsed) = Cli::try_parse_from(argv).expect("args parse").command
        else {
            panic!("expected the monitors subcommand");
        };
        parsed.action
    }

    #[test]
    fn monitors_create_flags_become_the_v1_body() {
        let MonitorsAction::Create {
            query,
            flags,
            idempotency_key,
        } = monitors_action(&[
            "create",
            "open-weights LLM releases",
            "--every",
            "1d",
            "--max-results",
            "5",
            "--exclude-domain",
            "a.com,b.com",
            "--webhook",
            "https://example.com/h",
            "--event",
            "monitor.result.found",
            "--idempotency-key",
            "k1",
        ])
        else {
            panic!("expected create");
        };
        assert_eq!(idempotency_key.as_deref(), Some("k1"));
        let body = commands::monitors::monitor_body(&flags.fields(Some(query), false, false), true);
        assert_eq!(
            body,
            json!({
                "search": {"query": "open-weights LLM releases", "max_results": 5, "exclude_domains": ["a.com", "b.com"]},
                "schedule": {"type": "interval", "value": "1d"},
                "webhook": {"url": "https://example.com/h", "events": ["monitor.result.found"]}
            })
        );
    }

    #[test]
    fn monitors_schedule_flags_exclude_each_other() {
        let argv = [
            "keenable",
            "monitors",
            "create",
            "q",
            "--every",
            "1d",
            "--cron",
            "0 9 * * *",
        ];
        assert!(Cli::try_parse_from(argv).is_err());
        let argv = [
            "keenable",
            "monitors",
            "create",
            "q",
            "--timezone",
            "Europe/Paris",
        ];
        assert!(
            Cli::try_parse_from(argv).is_err(),
            "--timezone needs --cron"
        );
        let argv = [
            "keenable",
            "monitors",
            "update",
            "mon_1",
            "--no-schedule",
            "--every",
            "1d",
        ];
        assert!(Cli::try_parse_from(argv).is_err());
    }

    #[test]
    fn monitors_global_flags_go_after_the_subcommand() {
        let argv = ["keenable", "monitors", "list", "-p", "--api-key", "keen_x"];
        let Commands::Monitors(args) = Cli::try_parse_from(argv).unwrap().command else {
            panic!("expected monitors");
        };
        assert!(args.output.pretty);
        assert_eq!(args.api_key.as_deref(), Some("keen_x"));
    }

    #[test]
    fn monitors_limits_are_checked_locally() {
        assert!(
            Cli::try_parse_from([
                "keenable",
                "monitors",
                "results",
                "m",
                "--min-importance",
                "6"
            ])
            .is_err()
        );
        assert!(Cli::try_parse_from(["keenable", "monitors", "list", "--limit", "0"]).is_err());
        assert!(Cli::try_parse_from(["keenable", "monitors", "list", "--status", "gone"]).is_err());
        assert!(
            Cli::try_parse_from([
                "keenable",
                "monitors",
                "create",
                "q",
                "--metadata",
                "novalue"
            ])
            .is_err()
        );
    }

    fn output_of(args: &[&str]) -> Result<Option<Output>, clap::Error> {
        let argv = std::iter::once(&"keenable").chain(args);
        Ok(tool_output(&Cli::try_parse_from(argv)?.command))
    }

    #[test]
    fn json_flag_picks_json_output_on_every_tool_command() {
        for args in [
            &["search", "q", "--json"][..],
            &["fetch", "https://example.com", "--json"][..],
            &["fetch", "https://a.com", "https://b.com", "--json"][..],
            &["monitors", "list", "--json"][..],
            &["monitors", "--json", "get", "mon_1"][..],
            &["monitors", "results", "mon_1", "--json", "--limit", "5"][..],
        ] {
            assert_eq!(output_of(args).unwrap(), Some(Output::Json), "{args:?}");
        }
    }

    #[test]
    fn yaml_stays_the_default_and_p_is_pretty() {
        assert_eq!(output_of(&["search", "q"]).unwrap(), Some(Output::Yaml));
        assert_eq!(
            output_of(&["fetch", "https://example.com"]).unwrap(),
            Some(Output::Yaml)
        );
        assert_eq!(
            output_of(&["monitors", "stats"]).unwrap(),
            Some(Output::Yaml)
        );
        assert_eq!(
            output_of(&["search", "q", "-p"]).unwrap(),
            Some(Output::Pretty)
        );
        assert_eq!(
            output_of(&["fetch", "https://example.com", "--pretty"]).unwrap(),
            Some(Output::Pretty)
        );
        assert_eq!(
            output_of(&["monitors", "list", "-p"]).unwrap(),
            Some(Output::Pretty)
        );
        assert_eq!(output_of(&["logout"]).unwrap(), None);
    }

    #[test]
    fn json_and_pretty_conflict_as_a_usage_error() {
        for args in [
            &["search", "q", "--json", "-p"][..],
            &["search", "q", "--pretty", "--json"][..],
            &["fetch", "https://example.com", "-p", "--json"][..],
            &["monitors", "list", "--json", "-p"][..],
        ] {
            let err = output_of(args).unwrap_err();
            assert_eq!(
                err.kind(),
                clap::error::ErrorKind::ArgumentConflict,
                "{args:?}"
            );
            assert_eq!(err.exit_code(), 2, "{args:?}");
        }
        // Split across `monitors` and its subcommand, clap lets it through;
        // `OutputArgs::output` refuses it (exit 2, checked end to end in
        // tests/e2e) before anything runs.
        let cli = Cli::try_parse_from(["keenable", "monitors", "--json", "list", "-p"]).unwrap();
        let Commands::Monitors(args) = cli.command else {
            panic!("expected monitors");
        };
        assert!(args.output.pretty && args.output.json);
    }

    fn selection_of(args: &[&str]) -> filter::Selection {
        let argv = std::iter::once(&"keenable").chain(args);
        let rest: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        tool_selection(&Cli::try_parse_from(argv).unwrap().command, &rest)
    }

    #[test]
    fn fields_and_jq_imply_json_on_every_tool_command() {
        for args in [
            &["search", "q", "--fields", "title,url"][..],
            &["search", "q", "--jq", ".results[].url"][..],
            &["search", "q", "--json", "--fields", "url"][..],
            &["fetch", "https://example.com", "--fields", "content"][..],
            &[
                "fetch",
                "https://a.com",
                "https://b.com",
                "--jq",
                ".results",
            ][..],
            &["monitors", "list", "--fields", "id"][..],
            &["monitors", "--jq", ".id", "get", "mon_1"][..],
        ] {
            assert_eq!(output_of(args).unwrap(), Some(Output::Json), "{args:?}");
        }
    }

    #[test]
    fn fields_split_on_commas_repeat_and_combine_with_jq() {
        let s = selection_of(&[
            "search",
            "q",
            "--fields",
            "title, url",
            "--fields",
            "score",
            "--jq",
            ".results",
        ]);
        assert_eq!(s.fields, ["title", "url", "score"]);
        assert_eq!(s.jq.as_ref().map(filter::Jq::code), Some(".results"));
        let s = selection_of(&[
            "monitors", "runs", "mon_1", "--fields", "id", "--fields", "status",
        ]);
        assert_eq!(s.fields, ["id", "status"]);
        // Given on `monitors` and on its subcommand, both count, in order.
        let s = selection_of(&[
            "monitors",
            "--fields",
            "id",
            "runs",
            "mon_1",
            "--fields",
            "status,id",
        ]);
        assert_eq!(s.fields, ["id", "status"]);
        let s = selection_of(&["monitors", "--fields=id", "list", "--fields", "name"]);
        assert_eq!(s.fields, ["id", "name"]);
        // After `--`, "--fields" is a value, not the flag.
        let s = selection_of(&["monitors", "create", "--fields", "id", "--", "--fields"]);
        assert_eq!(s.fields, ["id"]);
        // A filter may start with "-" (unary minus).
        let s = selection_of(&["search", "q", "--jq", "-1"]);
        assert_eq!(s.jq.as_ref().map(filter::Jq::code), Some("-1"));
        assert!(selection_of(&["search", "q", "--json"]).is_empty());
        assert!(selection_of(&["logout"]).is_empty());
    }

    #[test]
    fn bad_fields_or_jq_and_pretty_conflicts_are_usage_errors() {
        for args in [
            &["search", "q", "--fields", "title,,url"][..],
            &["search", "q", "--fields", ""][..],
            &["search", "q", "--jq", ".results["][..],
            &["fetch", "https://example.com", "--jq", "undefined_fn"][..],
            &["monitors", "list", "--jq", "{"][..],
            &["search", "q", "--jq", ".", "-p"][..],
            &["search", "q", "--fields", "url", "--pretty"][..],
            &["fetch", "https://example.com", "-p", "--fields", "url"][..],
            &["monitors", "list", "--jq", ".", "-p"][..],
        ] {
            let err = output_of(args).unwrap_err();
            assert_eq!(err.exit_code(), 2, "{args:?}");
        }
        // Split across `monitors` and its subcommand: `OutputArgs::output`.
        let cli =
            Cli::try_parse_from(["keenable", "monitors", "--fields", "id", "list", "-p"]).unwrap();
        let Commands::Monitors(args) = cli.command else {
            panic!("expected monitors");
        };
        assert!(args.output.pretty && !args.output.fields.is_empty());
    }

    #[test]
    fn status_takes_json_and_an_api_key() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(std::iter::once(&"keenable").chain(args)).map(|cli| cli.command)
        };
        let Ok(Commands::Status { json, api_key }) = parse(&["status"]) else {
            panic!("expected status");
        };
        assert!(!json && api_key.is_none());
        let Ok(Commands::Status { json, api_key }) =
            parse(&["status", "--json", "--api-key", "keen_x"])
        else {
            panic!("expected status");
        };
        assert!(json);
        assert_eq!(api_key.as_deref(), Some("keen_x"));
        // Human text is the default; there is no -p.
        assert!(parse(&["status", "-p"]).is_err());
        assert_eq!(output_of(&["status"]).unwrap(), Some(Output::Pretty));
        assert_eq!(
            output_of(&["status", "--json"]).unwrap(),
            Some(Output::Json)
        );
    }

    #[test]
    fn doctor_takes_json_and_an_api_key() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(std::iter::once(&"keenable").chain(args)).map(|cli| cli.command)
        };
        let Ok(Commands::Doctor { json, api_key }) = parse(&["doctor"]) else {
            panic!("expected doctor");
        };
        assert!(!json && api_key.is_none());
        let Ok(Commands::Doctor { json, api_key }) =
            parse(&["doctor", "--json", "--api-key", "keen_x"])
        else {
            panic!("expected doctor");
        };
        assert!(json);
        assert_eq!(api_key.as_deref(), Some("keen_x"));
        assert!(parse(&["doctor", "-p"]).is_err());
        assert_eq!(output_of(&["doctor", "--json"]).unwrap(), None);
    }

    #[test]
    fn configure_mcp_takes_verify_alone_or_with_clients() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(std::iter::once(&"keenable").chain(args)).map(|cli| cli.command)
        };
        let Ok(Commands::ConfigureMcp(ConfigureMcpArgs { verify, cursor, .. })) =
            parse(&["configure-mcp", "--verify"])
        else {
            panic!("expected configure-mcp");
        };
        assert!(verify && !cursor);
        let Ok(Commands::ConfigureMcp(ConfigureMcpArgs {
            verify, all, yes, ..
        })) = parse(&["configure-mcp", "--all", "--yes", "--verify"])
        else {
            panic!("expected configure-mcp");
        };
        assert!(verify && all && yes);
        let Ok(Commands::ConfigureMcp(ConfigureMcpArgs { verify, .. })) =
            parse(&["configure-mcp", "--cursor"])
        else {
            panic!("expected configure-mcp");
        };
        assert!(!verify);
    }

    #[test]
    fn json_is_not_a_flag_of_the_management_commands() {
        for args in [&["logout", "--json"][..], &["config", "--json"][..]] {
            assert!(Cli::try_parse_from(std::iter::once(&"keenable").chain(args)).is_err());
        }
    }
}
