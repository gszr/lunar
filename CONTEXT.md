# Lunar

A terminal coding harness. Rust host, Lua 5.5 guest. Pi’s philosophy, not a Pi port.

You open `lunar` and talk. The binary does not dictate workflow (no MCP, sub-agents, plan mode, todos, permission theatre, background bash). Capabilities are files (skills, context) or later Lua. The host stays small.

## How we build

- Simplicity. No speculative abstraction. No slot trait hierarchy until Lua actually replaces a slot.
- Shallow interfaces, deep implementations. A module hides a lot; its surface stays small.
- Do not code before asking questions.
- Small pieces. One vertical slice you can run, then the next.
- Commits are conventional (`feat:`, `fix:`, `docs:`).

## Locked decisions

| Decision | Choice |
|---|---|
| Product shape | Pi-shaped: Rust is the program, Lua is a guest |
| Workflow in the binary | None |
| Extension model | Slots (replaceable parts). Hook bus does **not** ship in v0. S only for now |
| Config | User `~/.lunar/control/init.lua`, overridden by CWD `.lunar/init.lua`, falling back to the immediate parent’s `.lunar/init.lua` only when the CWD file is missing. No model configuration via `LUNAR_*`. `LUNAR_HOME` and `LUNAR_PROMPT_BUDGET` stay env. On startup, legacy root files move into `control/` and `recorder/`; existing destinations are not overwritten, directory contents merge around conflicts, and unresolved legacy paths remain readable |
| Lua load | `~/.lunar/control/init.lua`, then CWD `.lunar/init.lua`, or the immediate parent’s `.lunar/init.lua` only if the CWD file is missing (or `$LUNAR_HOME/control/init.lua` for user config). No auto-load directories. `require` in either file searches only `~/.lunar/control/?.lua` and `~/.lunar/control/?/init.lua`. Unreadable files, syntax/runtime errors (including failed `require`), malformed tables, invalid model entries/references, and invalid defaults in either config are fatal at startup: print a readable diagnostic with the file path and error to stderr, exit nonzero before initializing the TUI. Lua syntax/runtime errors show a line number and source line when their reported location can be matched to the config file; otherwise the original diagnostic is preserved. Invalid defaults references name the field and list available providers/models. No custom Lua parser or guessed fixes. Missing config remains a valid unconfigured first run. Authentication failures remain recoverable notices so `/login` is available. On in-app config reload, invalid config shows a notice and leaves the last loaded config intact |
| Trust | Not implemented. Project `.lunar/init.lua` runs automatically this slice |
| Language | Lua 5.5.1, vendored via `mlua` (`lua55` + `vendored`). Embed this slice |
| Lua guest API | `init.lua` returns one table containing optional `models`, `providers`, `defaults`, and `stack` tables. The registrar form does not exist. **No `lunar.on`** (hook bus is not v0) |
| Model catalog | Top-level `models`: alias → `{ id, window?, api?, thinking? }`. `id` is the wire string; alias is a Lua name. Provider `models` is an ordered list: string = ref to a global alias, table = local `{ id, window?, api?, thinking? }`, or the literal `"auto"` to discover models (see below). Missing alias, missing `id`, unknown `api`, or invalid `thinking` = fatal startup configuration error. Model `thinking` is an ordered table of model-specific wire values plus `default`, for example `{ "low", "high", "max", default = "high" }`; `default` must be listed. Omitted `thinking` resolves to `{ "off", default = "off" }`. Provider-level and scalar model `thinking` do not exist. Optional `defaults.thinking` takes priority when the selected model supports that value; otherwise its model-specific default applies. Omitted `api` is Completions |
| Live model | Top-level `defaults = { provider, model, thinking?, window? }`. `provider` is a providers key; `model` matches that list as alias then wire `id`; optional `thinking` is preferred when the model supports it and otherwise falls back to the model’s default. Unknown provider or explicitly listed model in defaults is a fatal startup configuration error; auto-discovered model defaults resolve after discovery and remain recoverable if unavailable. Omitted defaults = no live Config; the catalog remains available in `/model`. Partial defaults (only one field) = present and invalid. The selected provider must have `base_url_cmd` or `base_url` unless `key_in = "auth"` and `auth_provider` is `xai`, `openai`, or `anthropic` (then `https://api.x.ai/v1`, `https://chatgpt.com/backend-api`, or `https://api.anthropic.com`). `key_in = "none"` requires an explicit `base_url`; HTTP and HTTPS are accepted. Plus `key_cmd` or `key_name` (`key_in = "env"`), or `auth_provider` (`key_in = "auth"`); missing the applicable source in Lua = fatal startup configuration error. `base_url_cmd` takes precedence over `base_url`, which takes precedence over an auth default. Completions, Responses, and Messages send. Live Config carries optional `auth_provider` from Lua `key_in = "auth"`. `"openai"` means Codex Responses + JWT account header; Completions on that auth is refuse. `"anthropic"` means Messages + Claude Code request identity; Completions or Responses on that auth is refuse. Do not sniff `base_url`. Without an override, use the model `window` if set, else the Grok-id guess. Footer provider is the providers key |
| Prompt conventions | Rules come from CWD `AGENTS.md`, falling back to `~/.agents/AGENTS.md`; project rules replace global rules. CWD `CONTEXT.md` is included in full. Skill *summaries* merge from `~/.agents/skills/*/SKILL.md` and `.agents/skills/*/SKILL.md`; global summaries expose resolved absolute paths so the model does not need to expand `~`, while project paths stay relative. Project skills replace global skills with the same directory name. Optional bundled skills live in `skills/` and are installed manually; none are enabled by default. |
| Stack | Optional `stack.components` maps component names to `{ location, notes? }`. Names and locations must be non-empty strings; notes, when present, must be a string. Project components replace matching user components by name; unmatched user components remain. Project-relative locations resolve against the directory containing the selected `.lunar` directory (CWD or its immediate parent), user-relative locations against the user config directory, and `~/` expands using `HOME`. Absolute locations remain absolute; paths need not exist. Lua loads these references at startup/config reload, not on each submit. A compact Stack section containing names, absolute paths, and notes joins the leading context message and its token budget, and is visible in `/context` and `/context raw`. No component files are automatically read, no repo discovery or task routing: the model inspects only components relevant to the task. Invalid stack configuration is fatal before startup, like other malformed config tables. |
| System prompt | None. Context is a leading user message, snapshotted at each user submit, held for the tool loop, not persisted. A Runtime section identifies the harness as Lunar and gives the selected wire model ID (not its Lua alias or subscription profile), including when no context files exist. It updates on the next submit after a model change and is visible and counted in `/context` and `/context raw` |
| v0 goal | Daily driver for one user, not ecosystem parity |
| Model protocol | Completions, Responses, and Messages. Selected by model `api`: `"completions"` · `"responses"` · `"messages"`. Case-sensitive, no aliases. Omitted `api` is Completions. `/format response|chat_completions|messages` overrides the live request format in memory until Lunar exits; it is not persisted, survives `/new`, `/resume`, `/model`, and config reload, and cannot change during a turn. OpenAI subscription auth requires Responses; Anthropic subscription auth requires Messages. Completions, Responses, and Messages send. Responses stays `store: false`, requests an automatic reasoning summary for the thinking preview, and replays the full converted history each round. When a mission exists, Responses also sends `prompt_cache_key` (mission id, 64 chars max) and Pi affinity headers `session-id` / `x-client-request-id`. No `previous_response_id`. ChatGPT Plus (`auth_provider = "openai"`) is Responses-only: POST `{base_url}/codex/responses` (not `{base_url}/responses`), plus `chatgpt-account-id` decoded from the access JWT at send and refresh (`https://api.openai.com/auth` → `chatgpt_account_id`; missing or empty = notice, cannot send) and `originator: lunar`. No extra `auth.json` field. Completions on that auth is resolve-time refuse. Anthropic (`api = "messages"`) POSTs `{base_url}/messages` when the base URL already ends in `/v1`, otherwise `{base_url}/v1/messages`. Trailing slashes are ignored and proxy path prefixes are preserved. API-key auth uses `x-api-key`; OAuth (`sk-ant-oat` or `auth_provider = "anthropic"`) uses Bearer auth and Claude Code identity: `user-agent: claude-cli/2.1.280`, `x-app: cli`, betas `claude-code-20250219` and `oauth-2025-04-20`, and a required system block `You are Claude Code, Anthropic's official CLI for Claude.` OAuth tool names are `Read`/`Write`/`Edit`/`Bash` on the wire and mapped back to Lunar's lowercase tools. Thinking uses adaptive effort when the live level is not `off`. No websocket and no zstd this slice |
| First brand | xAI. Lua-configured providers remain user-defined; subscription integrations may supply discovered catalogs without Lua entries (OpenAI shipped; see below) |
| Auth | Env named by Lua, shell command, Lunar-managed auth, or none. With `key_in = "env"`, `key_cmd` runs through `sh -c` and supplies the secret, otherwise `key_name` names an env secret. `key_in = "auth"` names a canonical built-in integration with `auth_provider` (`xai`, `openai`, or `anthropic`) and resolves API-key or OAuth credentials from `~/.lunar/recorder/auth.json`. `key_in = "none"` sends no Authorization header and requires an explicit `base_url`; `key_name`, `key_cmd`, and `auth_provider` are ignored. `/login` is a provider picker (`xAI`, `OpenAI`, `Anthropic`). Enter on xAI opens the existing method picker. Enter on OpenAI starts device-code immediately. Enter on Anthropic starts copy-code PKCE immediately. `/login xai` opens the xAI method picker. `/login openai` is ChatGPT Plus/Pro subscription OAuth only (no stored platform API key this slice): device-code, same glass as xAI (open URL, show user code, poll, Esc cancels). `/login anthropic` is Claude Pro/Max OAuth only: copy-code PKCE (open URL, paste `code#state`, Enter submits, Esc cancels). No localhost callback this slice. `/logout xai` / `/logout openai` / `/logout anthropic` remove that credential; `/logout` with no argument notices usage. The xAI device flow uses the public client ID distributed by Pi. The OpenAI device flow uses the public Codex client ID distributed by Pi. The Anthropic copy-code flow uses the public Claude Code client ID distributed by Pi |
| Thinking | Each model defines its ordered allowed wire values and default with `thinking = { "low", "high", "max", default = "high" }`. Optional `defaults.thinking` is a preferred default across models: it takes priority when allowed by the selected model and silently falls back to that model’s own default when unsupported. `/thinking` opens a one-line picker containing only the live model’s values; left/right selects and Enter applies. `/thinking <level>` applies directly only when that level is allowed by the live model. It changes the running Config for the current mission and is appended to that mission’s JSONL; reopening the mission restores its last level when the selected model still allows it. Before the first prompt it is held in memory and written when the mission is created. `/new` and model selection return to the applicable global-then-model default. Omitted model `thinking` resolves to only `off`. Completions sends `reasoning_effort`, Responses sends `reasoning.effort`; Messages sends adaptive `thinking` plus `output_config.effort`. The literal `off` omits effort. Footer shows the live level |
| Shell prompts | On normal prompt submission, a non-empty `! command` at the first non-whitespace position of any line runs through the existing bash tool before sending. Commands run sequentially; each command line is replaced with “User ran `<command>` command:” and its output in a `text` code fence longer than any backtick run in the output, preserving surrounding text. Expanded prompts are displayed and persisted as user messages; input history keeps the original text. Bash timeout, stderr/exit diagnostics, and output limits apply. Esc cancels execution without sending or persisting the prompt. Empty `!` lines and inline exclamation marks remain literal. Expansion is single-pass, not applied to command output or slash-command arguments. A configured model and available context are required before commands execute. |
| Asides | `/btw <prompt>` runs one tool-free prompt alongside an active turn. It uses the context snapshot from before that turn plus a submission-time snapshot of the current phase, elapsed phase time, active tool names and arguments, completed tool rounds, and partial reasoning/answer. It displays and persists the aside and answer, but excludes both from future model context. Only one aside runs at a time |
| TUI | `ratatui` + `crossterm`. `/markdown` (alias `/md`) toggles assistant replies between formatted Markdown and plain source text when no turn is active. Formatting is on at startup; the setting lasts until exit, survives mission changes and config reload, and is not saved. It repaints existing replies and applies to future replies, including asides. Plain text preserves Markdown syntax and whitespace, wraps to terminal width, and still strips unsafe terminal sequences. Thinking previews and tool cards are unchanged. Saved messages and model context are unaffected. `/debug` toggles transient diagnostic cards for provider HTTP response headers and each response's parsed token usage, including retries and tool-loop rounds; cards are not persisted or included in model context. When the live config uses the OpenAI subscription integration, the footer fetches `/wham/usage` at startup and after completed turns and shows each reported rolling window’s percentage remaining and relative reset time; failed refreshes keep the last snapshot |
| Transcript | The current mission. Scrollable: every message in that mission is reachable as painted (tool cards stay 8 lines, thinking stays a 3-line preview). Each provider response shows its returned model in a dim metadata line. Not a tail-only view. `/resume` switches missions; there is no Session history object |
| Tools | `read` / `write` / `edit` (`old_string`/`new_string`) / `bash`. Gate = allow. Bash timeout 60s, Esc kills the process group. Bash stdin is null; on Unix the child is a new session so a nested TUI cannot take the glass. Tool results cap 50KB or 2000 lines per result. `read` keeps the head and gives the next offset. `bash` keeps the tail; truncated bash output is saved under `~/.lunar/recorder/tool-output/` and the path is included in the result. Files older than seven days are deleted at startup. `finish_reason=length` does not execute tool calls. Calls in one assistant turn run in parallel. Before sending model context, tool calls without a recorded matching result in their round are omitted; completed calls and results (including empty results), assistant text, and thinking are kept. Empty assistant messages left by this cleanup are omitted too. This also applies to resumed missions and `/context` previews, without changing the transcript or mission file, inventing results, or rerunning tools. Tool loops pause after 100 rounds; submitting `continue` starts a fresh turn |
| Missions | Linear append-only jsonl. Not a tree. Not Pi-compatible. Each model usage result is appended; reopening sums the mission totals for the footer and restores the latest prompt size. Mission lists are ordered by file modification time, newest first; opening or listing a mission does not modify it, while prompts, model/thinking changes, and renames bump it |
| Context window | `/window` shows the effective and original model windows in tokens. `/window 128k`, `/window 1m`, or `/window 123456` sets a positive local limit, even above the reported window. `k` and `m` are decimal. `/window reset` removes the mission override. Precedence: mission override → Lua `defaults.window` → model window (configured, discovered, or guessed). The override is saved with the mission, held in memory before creation, restored on resume, and cleared by `/new` or model selection. The footer and full-context check use this limit; it does not change the provider request, truncate history, or increase provider capacity. |
| Full context | Warn and refuse submit. No auto-compact. Manual `/compact [instructions]` uses the live model without tools to summarize older history while retaining about 20k recent estimated tokens. It cuts only at user/assistant boundaries (never at a tool result), truncates tool results to 2k characters in the summarization request, and appends a compaction checkpoint to the mission. The full transcript remains visible; subsequent requests use fresh prompt context + latest checkpoint + retained messages. Repeated compaction updates the prior checkpoint. Failure, truncation, tool-call attempts, or Esc leave the previous context active |
| Request export | `/request` arms a prompt-only one-shot dry run: no preamble or mission history. `/request full` includes the full preamble and mission context (including compaction). `/request slim` is prompt-only without tool definitions. All three preserve live settings and credentials; `/request` and `/request full` preserve tool definitions. Repeating the armed form cancels; using another form switches scope. Other arguments show usage without changing the armed mode. While any request export mode is armed, a persistent red warning above the editor reads “Request export armed — next prompt displays your actual API key or OAuth token. Do not share the output.” It wraps on narrow terminals and remains until cancellation or successful export, including after errors. The next ordinary prompt displays a runnable `curl` command as a scrollable assistant-style reply with a fenced shell block, including the actual credential (read from the selected saved profile for managed auth, without refresh), live model/API/thinking, context, history, and tools. The preview contains only the curl command in a shell code block, with no introductory text, shebang, or comments; clipboard copies contain only the command without Markdown fences. No file is written, no model request or token refresh occurs, and no mission is created or prompt persisted. Successful export clears the editor and resets its cursor; errors preserve the draft and cursor. The reply is transient: excluded from saved missions, future model context, and compaction, and disappears on mission changes or exit. Existing mission affinity is included; before a mission exists its future ID is unavailable and omitted. OAuth tokens can expire. Export refuses `!` shell expansion rather than executing commands; errors leave it armed. `/request copy`, `/request full copy`, and `/request slim copy` are aliases that copy the latest generated curl command (regardless of which scope generated it) directly to the local macOS clipboard via `pbcopy`, without Markdown fences or display wrapping, regeneration, or sending. It warns that the clipboard contains the token; before a preview exists it shows a notice. Other platforms show an unsupported notice. The exact command is held only in memory and discarded on mission changes or exit; the system clipboard is not cleared automatically. Copying does not change the armed export mode. |
| Entry | `lunar` opens the TUI after config validation succeeds. No print mode in v0 |
| Providers in source | No compiled catalog for Lua-configured providers. Subscription integrations may supply discovered catalogs without Lua entries (OpenAI shipped; see below). Unconfigured is a valid first run |

### Subscription discovery

OpenAI, Anthropic, and xAI accounts have stable incremental names (`<integration>-subscription-1`, `<integration>-subscription-2`, …). Repeated login to the same integration account updates its existing profile; a different account receives the next number. Logout does not free or renumber names, and reconnecting restores the same name. Legacy `openai` and `openai-<n>` OAuth credentials migrate to numbered profiles, keeping their existing number and cached catalog. `recorder/subscription-profiles.json` keeps the account-to-name mapping even after logout. Each profile has independent credentials, catalog cache, model selection, and usage requests. Live configuration carries the credential profile separately from the catalog/provider name and authentication integration; requests never infer account identity from display names. `/logout openai-subscription-2` disconnects one profile; `/logout openai` disconnects all OpenAI profiles. Existing Lua auth entries use the first connected profile of their integration for compatibility.

In either user or project Lua, `defaults = { subscription = "openai-subscription-2", model = "<wire-id>", thinking = "high", window = 128000 }` selects a subscription model instead of a Lua provider. `provider` and `subscription` are mutually exclusive; `model` remains required. `thinking` and `window` are optional, as for Lua providers. Project defaults replace user defaults as a whole. Malformed defaults are fatal, but an unavailable profile or model is a recoverable notice and leaves Lunar unconfigured, so `/login` and `/model` remain available. Cached models resolve before startup; a successful catalog refresh can resolve a pending default when no live model is selected.

Subscription credentials are managed through `/login` and `/logout`; Lua may select a connected subscription in `defaults`. `/login` does not rewrite user Lua. Successful login stores credentials in `recorder/auth.json`. At startup and after login, Lunar fetches each connected subscription's model catalog and makes it available in `/model` under its numbered profile name. All three integrations support subscription discovery, numbered profiles, and subscription defaults. Lua remains available for custom providers and API-key configuration. Subscription catalogs are separate from Lua-configured providers: Lua entries do not override, suppress, or merge with a connected subscription's catalog. Existing user Lua files are not automatically edited or migrated.

The last successfully fetched OpenAI catalog is cached in `recorder/<profile>-models.json`, scoped to its ChatGPT account. Cached models are available immediately at startup when that account is connected. Logout removes the subscription from the available models and clears its live selection; late discovery responses are discarded. Catalog refresh does not block the TUI. If discovery fails, Lunar keeps showing the cached catalog and displays a notice. With no cached catalog, the connection remains saved and Lunar reports that models could not be loaded.

OpenAI Codex subscription discovery has been verified with a live request and a real Lunar TUI run without Lua configuration. Discovery uses `/codex/models?client_version=0.164.0`; the version is a Codex catalog compatibility version, not Lunar’s version. Selectable models supply their reasoning levels/defaults and context windows. Anthropic subscription OAuth discovery is verified against `/v1/models`, including pagination, context windows, and adaptive effort capabilities. Its `/api/oauth/profile` account UUID supplies stable identity. xAI discovery is verified against `/v1/models` after token refresh, with `/oauth2/userinfo` supplying account identity and `context_length` supplying context windows. xAI catalogs do not declare thinking levels, so discovered models expose only `off`. Profile naming, migration, caching, defaults, and logout use shared code; only account identity and wire catalog formats differ. Startup and `/new` retain existing Lua-default behavior. Without Lua defaults, no model is selected automatically: choose one with `/model`. Catalog refresh never replaces an existing live model; it may resolve a previously unavailable subscription default. Resumed missions can restore subscription models from the cached catalog; if unavailable, the existing missing-model notice applies. Existing Lua auth entries remain supported for compatibility, but do not control subscription discovery.

## On disk

```
~/.lunar/                    # or $LUNAR_HOME
  control/                   # user-authored Lua
    init.lua                 # user setup; this slice
    <module>.lua             # optional; require("module")
    <module>/init.lua
  recorder/                  # Lunar-owned files
    missions/                # flat; cwd is in the jsonl header
      2026-08-19-1.jsonl     # date-local N, monotonic for the day
    trust.json               # not used yet
    auth.json                # Lunar-managed API keys and OAuth tokens
    debug.log                # model HTTP traffic when started with --debug
    history.jsonl            # submitted-line history
    tool-output/             # full truncated bash output; 7-day startup cleanup

.lunar/
  init.lua                   # project config overrides
```

Mission headers persist a short semantic `name` derived locally from the first user prompt. The displayed session title is `<id> - <name>`; `/name` rewrites the header name. Existing mission headers may be backfilled in place. UI shows `mission: <id> - <name>`.

## Environment

Model configuration lives in `init.lua`. These host settings remain environment variables:

| | |
|---|---|
| `LUNAR_PROMPT_BUDGET` | optional; warn at startup if context files + skill summaries + stack references exceed it (default 16000) |
| `LUNAR_HOME` | overrides `~/.lunar` |

## User and project `init.lua`

Host runs `~/.lunar/control/init.lua` (or `$LUNAR_HOME/control/init.lua`) and then CWD `.lunar/init.lua` once at startup. If that file is missing, Lunar tries only the immediate parent’s `.lunar/init.lua`, not higher ancestors. A present CWD config wins even if empty; invalid or unreadable configs are errors, not a reason to fall back. Only one project config loads, with no merging between CWD and parent. This applies on config reload too; `AGENTS.md`, `CONTEXT.md`, and skills discovery stay unchanged. Both return the same shape. Either file may `require` modules from `~/.lunar/control/<module>.lua` or `~/.lunar/control/<module>/init.lua`; project and CWD paths are not searched. Project `models` and `providers` replace matching user entries by key while unmatched user entries remain. Project `defaults`, when present, replaces user `defaults`; when omitted, user defaults remain. There is no trust check this slice. The optional top-level fields are `models`, `providers`, `defaults`, and `stack`; the old registrar form does not exist. **No `lunar.on`.**

```lua
return {
  models = {
    grok46 = {
      id = "grok-4.6",
      window = 500000,
      api = "completions",
      thinking = { "low", "high", "max", default = "high" },
    },
  },

  providers = {
    xai = {
      base_url = "https://api.x.ai/v1",
      -- base_url_cmd = "pass lunar/xai-url" -- shell command; takes precedence over base_url
      key_name = "XAI_API_KEY",
      -- key_cmd = "pass my_key" -- shell command; takes precedence over key_name
      -- key_in = "env", -- default if omitted
      -- key_in = "auth", auth_provider = "xai", -- ~/.lunar/recorder/auth.json via /login
      models = {
        "grok46", -- ref: alias → global catalog
        {
          id = "grok-4.5",
          api = "completions",
          thinking = { "off", "low", "high", default = "low" },
        },
      },
    },
  },

  defaults = {
    provider = "xai",
    model = "grok46", -- alias, else wire id in that provider's list
    thinking = "high", -- preferred when the selected model supports it
  },
}
```

- **Provider name** is the table key, not a `name` field.
- **Alias** is a Lua name (`grok46`). **`id`** is the wire string (`grok-4.6`). Every model def requires `id`; a missing value is a fatal configuration error. `api` is `"completions"` · `"responses"` · `"messages"`; unknown value = fatal configuration error (same as missing `id`). Omitted `api` is Completions, not an error.
- Provider `models` is an **ordered list**, or `"auto"` for discovery. In a list, string = ref to a global alias (missing alias = fatal configuration error). Table = local `{ id, window?, api?, thinking? }`.
- This slice honors **`id`**, optional **`window`**, optional **`api`**, and optional model **`thinking`**. `api` and `thinking` are only on a model def. `thinking` is an ordered list of that model’s non-empty wire values with a required `default` that must appear in the list. Duplicate values keep their first position. Omitted `thinking` resolves to `{ "off", default = "off" }`. Provider-level and scalar `thinking` are invalid. A string ref inherits the alias’s values. Omitted `api` is Completions. xAI models set `api` explicitly.
- **`key_name`** is the env var to read when `key_in` is `"env"`. Token never sits in Lua.
- **`key_cmd`** is an alternative when `key_in` is `"env"`. It runs through `sh -c` at config resolution, before Lunar enters TUI mode, so interactive credential helpers such as GPG pinentry can use the terminal; trailing whitespace is trimmed. Non-zero exit, non-UTF-8 output, or an empty key = notice, cannot send. When both are set, `key_cmd` wins.
- **`key_in`** defaults to `"env"`. `"env"` reads `key_cmd` or `key_name`; `"auth"` reads `~/.lunar/recorder/auth.json` for `auth_provider` (`xai`, `openai`, or `anthropic`); `"none"` sends no Authorization header, ignores credential fields, and requires an explicit `base_url`. Any other value = fatal startup configuration error.
- **`defaults`**: both `provider` and `model` are required when the table is present. `model` matches that provider's list as alias, then as wire `id`. Optional `thinking` takes priority over the selected model’s default when that value is allowed; an unsupported value silently falls back to the model default. Optional `defaults.window` is a positive integer token count that applies across models, including auto-discovered and subscription models.

### Configured provider discovery

Set a provider's `models = "auto"` to fetch `{base_url}/models` at startup and after a successful config reload. The URL uses the resolved `base_url_cmd` or `base_url`, with trailing slashes removed, and the provider's configured credentials (Bearer auth, or no Authorization header with `key_in = "none"`). Credential helpers still run before terminal initialization at startup. Discovery runs in the background with a 20-second timeout and expects an OpenAI-shaped `{ "data": [{ "id": "model-id" }] }` response. Models appear under the Lua provider key in `/model`; explicit model lists and subscription catalogs are unchanged. This slice does not cache configured-provider catalogs on disk.

`/models refresh` re-fetches all configured-provider auto-discovery catalogs and connected subscription catalogs in the background, using the loaded configuration without reloading Lua. Existing catalogs remain available while requests run and are kept on failure. Refresh does not replace an existing live model; pending defaults may resolve as at startup. Explicit Lua model lists are unchanged. Open `/model` to choose from the refreshed catalogs.

Every discovered model uses Responses and exposes `off`, `low`, `medium`, `high`, and `max` in that order, defaulting to `off`. `defaults.thinking` takes priority when supported, as with explicit models. No API or thinking capabilities are inferred from model IDs. Positive `context_window`, `context_length`, or `max_input_tokens` fields supply the context window when present; otherwise the existing wire-ID window fallback applies. Use an explicit model list for other protocols or model-specific thinking levels. Anthropic subscription auth still requires Messages and cannot use this Responses-only discovery mode.

`defaults = { provider = "custom", model = "wire-id" }` waits for that provider's discovered catalog. If the model is available, it becomes the startup default and is selected only when no live model has already been selected. Without defaults, choose a model with `/model`; Lunar never selects the first fetched model automatically. Missing credentials, request failures, malformed catalogs, and unavailable discovered defaults show recoverable notices instead of stopping startup. A reload drops pending discovery responses from the prior config; an invalid config reload leaves the previous configuration intact.

### Stack references

Add a lightweight directory of related repositories to the returned table:

```lua
stack = {
  components = {
    backend = { location = ".", notes = "Admin API and Runtime" },
    frontend = { location = "~/Code/frontend", notes = "Web UI" },
  },
},
```

For a task involving backend and frontend, the model can use these references to inspect both repositories. Only their names, resolved paths, and notes enter context—not their contents. Relative component paths resolve from the directory containing the selected `.lunar` directory, so a parent config can use sibling paths such as `backend` and `frontend`. Component paths are not checked for existence at startup.

**Resolve Config**

| Situation | Result |
|---|---|
| No `init.lua` | Unconfigured; glass opens, cannot send |
| File unreadable, syntax/runtime error, failed `require`, malformed table, or invalid model entry/reference | Print file path and error to stderr; exit nonzero before opening the TUI |
| Returned table omits `defaults` | Catalog loads; no live Config until `/model` selects one |
| `defaults` contains only one field | Fatal startup configuration error |
| Unknown provider or explicitly listed model in defaults | Fatal startup configuration error |
| Auto-discovered default model unavailable or discovery fails | Notice; glass stays open with `/model` available |
| Selected provider missing both `base_url_cmd` and `base_url` (unless `key_in = "auth"` and `auth_provider` is `xai`, `openai`, or `anthropic`), an explicit `base_url` (`none`), both `key_cmd` and `key_name` (`env`), or `auth_provider` (`auth`) | Fatal startup configuration error |
| Unknown `key_in` or `auth_provider`, incompatible model API for subscription auth, or `base_url_cmd` fails/returns no value | Fatal startup configuration error |
| Env secret missing/empty, `key_cmd` fails/returns no value, or saved auth missing/invalid | Notice, glass opens, cannot send until credentials are available |
| Defaults resolve | Live Config from Lua |
| Live model `api` is `"messages"` | Messages send. Anthropic subscription auth (`auth_provider = "anthropic"`) requires Messages; Completions or Responses on that auth is refuse |
| `defaults.window` set | Use it instead of the model window |
| `defaults.window` omitted | Use the configured or discovered model window, with the existing wire-ID fallback |
| Footer provider (Lua path) | The providers key |

Invalid configuration stops startup before terminal initialization. Missing configuration and unavailable credentials still allow the glass to open. Model aliases and defaults references resolve after user/project merging; parse errors in either file cannot be hidden by an override.

## TUI (what is on screen)

Top to bottom:

1. **Header (1 line)** — `lunar <ver>` left, `mission: <name>` right
2. **Transcript** — empty state is the Lua-logo moon (disk + gold satellite), not an astronaut. After the first **prompt** (not `/help`), splash goes away
   - User: Pi `#343541` bar, `#d4d4d4` text, 1-cell pad
   - Thinking: 3-line italic ash preview + `...` (from `reasoning_content` / `reasoning` / `reasoning_text`). Not persisted
   - Tools: green card, title + 8 lines of result
   - Assistant: terminal-friendly CommonMark (gold headings, emphasis, inline/fenced code, valid fenced `json` pretty-printed, links with visible destinations, lists, blockquotes, rules), followed by a dim `model: <provider-returned-model>` line. Tables use aligned Unicode borders and wrap cells to fit the transcript. Images render alt text plus URL
3. **Working** — `⠋ Thinking...` while the model streams; `⠋ Running tools...` while tools run
4. **Editor** — top **and** bottom rules, char-wrap, grows/shrinks (max 8 lines), real cursor
5. **Footer (2 lines)** — cwd left and `(provider) model • off` right; then cumulative `↑total (Uuncached Rread Wwrite) ↓output` and latest `ctx tokens/window (pct)` left, with OpenAI subscription rolling limits right as `<window> <remaining>% ↻<reset>` (for example `5h 73% ↻2h · 7d 41% ↻4d`). The cache split appears only when cache activity is reported; zero `R`/`W` components are omitted. Context shows `ctx —/window` before a prompt count is reported, `ctx tokens` when only the latest reported prompt count is known, and `ctx tokens/window (pct)` when both are known. It is omitted when neither is known; zero or missing windows are unknown

Readline: Ctrl+W / Alt+Backspace word-kill, Ctrl+U/K, Ctrl+A/E, arrows, Alt+B/F, Delete. Enter sends. Shift+Enter / Ctrl+J insert a newline. **Ctrl+D quits** from any screen, including with a draft or active turn; Ctrl+C no longer quits. Esc aborts a turn or clears the editor.

Command shortcuts use **Command+Shift** on macOS and **Alt+Shift** on other systems: **M** opens `/model`, **T** opens `/thinking`, **O** opens `/config`, and **C** opens `/context`. They run from the chat editor when no turn, aside, or history search is active, preserve the editor draft and cursor, and do not enter prompt history. Shortcut mappings live separately from input routing and reuse slash-command dispatch; Lua customization is not exposed yet. Terminals must forward the chosen modifiers (Command is reported as Super through the Kitty keyboard protocol); conflicting terminal-owned bindings may need to be removed. Ctrl+D remains quit on every platform. Slash commands remain available everywhere they worked before.

Transcript scroll: PageUp / PageDown, mouse wheel, Ctrl+Home / Ctrl+End to top / bottom. Arrows, j/k, and Home/End stay with the editor (and `/resume`). No scroll mode. The wheel always moves the transcript; pointer position is ignored. PageUp / PageDown move one transcript pane minus one line. Wheel moves 3 painted lines per notch. Clamp at both ends. Follow the tail only when the viewport already shows the last line. Resize and editor grow keep the top painted line, or the tail if you were already there, then clamp. Scrolled-up view stays put while the stream grows. Submit, `/new`, and `/resume` jump to the tail. A notice that arrives while scrolled up does not snap; it is another transcript line. Mouse capture is on so the wheel works; Shift-drag copies. No click-to-focus and no click-to-place the caret this slice.

`/` opens command completion under the editor. Tab / ↑↓ cycle; Enter accepts (runs, except `/name` which stays in the editor). `/q` is a hidden quit alias.

`@` references a file path in the editor. It does not read or attach the file; the model sees the path and can `read` it. The menu opens for an `@` token at a boundary (start of the input, or after whitespace). Text after `@` up to the cursor is a case-insensitive substring of the relative path. A plain query searches the current working directory. `~/`, an absolute path, and `../` search that directory instead and keep that prefix in the inserted path; an explicit directory lists the files in it. Files only, skipping `.git` and `target`. Hidden files appear only when the query starts with `.`. File type is the lowercased last extension, or `file` when there is none. Groups are contiguous, ordered by the newest match in the group, and files within a group are newest first. Each group has a dim header that Tab and the arrows skip. Tab / ↑↓ cycle five visible rows, including headers, and keep the selection on screen; Enter replaces the `@` token up to the cursor with the relative path and a trailing space; Esc closes the menu and leaves the text until the input changes. While the menu is open, Up/Down move it instead of history. An `@` token takes the menu over `/` completion; a leading `/` stays command completion. An existing path is styled in gold in the editor; a missing path stays plain.

`/model <id>` sets the live wire model ID verbatim on the current provider, including IDs absent from the catalog. It does not resolve aliases, fuzzy-match, or switch providers; credentials, API format, the original model window, and thinking settings remain unchanged. It clears any `/window` override. A live configuration is required, and it cannot change during a turn. The change is recorded in the current mission using the existing model/thinking records; resuming still requires the saved model to be available in the catalog. Bare `/model` opens the picker.

`/model` is j/k + enter and keeps the selected row visible when the catalog is taller than the terminal. The list uses non-overlapping pages sized to the available model rows after reserving the picker header and surrounding UI. Up/down moves the selection within a page; crossing its edge shows the next or previous page. Right/left jumps to the next/previous page, keeping the selected row where possible and clamping to the last model on a shorter final page. Page jumps stop at the first and last pages and apply to search results too. The header shows `page 2/5 · models 21–40 of 83`. Browsing hides the chat draft and text cursor; pressing `/` shows the search input and cursor on the line above the model-list header, and Esc hides them again. Resizing recalculates page boundaries while keeping the same model selected. Search recalculates pages and counts over matching models; no matches shows page 0/0 and zero models. Press `/` to search provider, alias, and wire model ID with a case-insensitive substring; arrows move through matches, Enter selects one, and Esc clears search before closing the picker.

`/resume` is j/k + enter. Press `/` to search mission ID, name, cwd, and body with a case-insensitive substring; arrows move through matches, Enter opens one, and Esc clears search before closing the picker. PageUp / PageDown / wheel do nothing in the picker. `lunar -c` / `--continue` loads the latest mission for this cwd. `lunar -m` / `--mission` without an argument opens the mission log; with an argument it resumes an exact filename (with or without `.jsonl`) or the newest exact label for this cwd. If no mission matches, it opens the mission log. A date (`YYYY-MM-DD`) opens that day's filtered log, unless an exact label matches first. `-c` and `-m` are mutually exclusive.

## Shipped vs not

**Shipped**

- Glass, Completions, Responses, and Messages streams, reused HTTP agent, no global timeout. Completions `max_tokens` 32768 (reasoning + answer). POST retries 429/5xx/reset (3 times, 0.5s…8s, Esc cancels the wait). Transport failures name the configured provider and retain the underlying cause. Completions `finish_reason` / Responses `response.completed` / Messages `message_stop` ends the turn; leftover Completions SSE is drained for usage (1s cap) and `[DONE]` in the background so the socket can return to the pool. A computer resume detected during an active turn interrupts the stale turn, preserves partial output, and returns control to the user. Transcript scroll: PageUp / PageDown, wheel, Ctrl+Home / Ctrl+End; follow only at the tail. History paint is cached; only the streaming tail is re-wrapped
- Four tools + continue-after-tools (100-round cap; submit `continue` to proceed). Tools in one round run in parallel. Results cap 50KB or 2000 lines; truncated bash output is saved under `~/.lunar/recorder/tool-output/`. Truncated completions do not run tool calls
- Missions: `/new` `/resume` `/name` `/mission`, `-c`
- Token stats + refuse submit when last prompt ≥ window
- Global/project `AGENTS.md`, CWD `CONTEXT.md`, and merged global/project skill summaries as a leading user message, snapshotted per user turn
- Commands that exist: `/quit` `/q` `/help` `/new` `/resume` `/model` `/models` `/format` `/thinking` `/window` `/btw` `/markdown` `/debug` `/login` `/logout` `/name` `/mission` `/context` `/compact`. `/format response|chat_completions|messages` changes the in-memory API format until exit and is not persisted. `/debug` toggles transient diagnostic cards for provider response headers and per-response token usage; the cards are not persisted or included in model context. `/btw <prompt>` runs one tool-free aside during an active turn from the context snapshot preceding that turn plus a submission-time snapshot of its current work; it is displayed and persisted but excluded from future model context. `/compact [instructions]` manually summarizes older context with the live model and keeps about 20k recent estimated tokens verbatim; no automatic compaction. `/context` opens a component summary of the live preamble and current history, with count and estimated-token breakdowns for user messages, assistant messages, tool calls, and tool results, plus a preamble + history total; `/context raw` shows their full contents, including tool calls and results. Both use a pager: PageUp/PageDown, j/k, wheel, and Ctrl+Home/End scroll, while Esc or q closes it
- Lua 5.5 embed; user `~/.lunar/control/init.lua` returns `{ models, providers, defaults, stack }`
- Thinking levels: each model supplies its ordered values and default; `/thinking` only accepts and displays those values; Completions, Responses, and Messages wire mappings; live level in footer
- `@` file references: path completion from the working directory, grouped by extension and newest first; existing paths are gold in the editor and are not read

**Not shipped (still v0 intent)**

- Walk-up discovery, skill bodies (only summaries ship)
- `/reload` `/trust`
- Cost in the footer, git branch, `$` prices

## Slots (foundation, Rust-filled)

`model` · `tools` · `prompt` · `compact` · `session` · `ui` · `gate` · `commands` · `keys`

These are a *list*, not a trait hierarchy in the code. Do not introduce one until Lua replaces a slot. `ui` must not leak `ratatui` types.

## Not v0

Package manager, print/RPC/SDK, Pi session compatibility, provider zoo, themes, prompt templates, `/tree` `/fork` `/clone`, auto-compact, hook bus (`on`), `terminal.lua` as the glass.

## Next slices (recommended order)

1. Walk-up context

## Layout in the repo

`src/main.rs` app/TUI · `commands/` slash dispatch, completion, and domain command implementations · `auth.rs` managed credentials + xAI / OpenAI / Anthropic OAuth · `protocol/` HTTP (`stream` + Completions / Responses / Messages adapters) · `lua.rs` user + project `init.lua` · `tools.rs` four tools · `tool_output.rs` truncated bash files · `mission.rs` jsonl · `prompt.rs` CWD context + skill summaries · `render.rs` transcript paint · `splash.rs` art + colors
