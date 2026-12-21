# Obuntu AI Threads API (contract)

The Python backend (`obuntu-ai threads …`, `lib/obuntu/ai/tasks/`) owns all state, routing,
accounts and sandboxes. Every front end talks only to this contract: the AI Hub
(QML) and the optional native app `obuntu-ai-studio` (Rust + GPUI).
All commands print JSON on stdout and exit 0 on success. On error they exit
non-zero and print `{"error": "plain-English message"}`.

| Command | Result |
|---|---|
| `obuntu-ai threads list --json` | `[{id, title, project, provider, account, model, status, updated_at, sandbox, needs_user}]` |
| `obuntu-ai threads show <id> --json` | thread object + `events: [Event]` |
| `obuntu-ai threads new --project DIR --prompt TEXT [--provider auto\|<id>] [--account ID] [--model M] [--sandbox\|--direct] --json` | `{id}` |
| `obuntu-ai threads send <id> --prompt TEXT --json` | `{ok}` |
| `obuntu-ai threads switch <id> [--provider P] [--account A] [--model M] --json` | `{ok}` (adds a `swap` event) |
| `obuntu-ai threads pin <id> [--provider P] [--account A] [--model M] \| --unpin` | `{ok}` |
| `obuntu-ai threads stop <id>` / `apply <id>` / `discard <id>` / `delete <id>` | `{ok}` |
| `obuntu-ai threads diff <id> --json` | `{files: [{path, status, patch}]}` |
| `obuntu-ai threads delegate <id> --prompt TEXT [--provider P] [--model M] [--tier auto\|local\|small\|medium\|large] [--group G] --json` | `{id, parent, tier}`: a sub-thread of `<id>` |
| `obuntu-ai threads queue <id> --prompt TEXT` / `steer <id> --prompt TEXT` | `{ok, queued\|steered}`: sent after the current run / interrupt now and continue |
| `obuntu-ai threads cancel <id> [--no-children]` / `retry <id>` / `archive <id>` / `unarchive <id>` / `settle <id> [--force]` | `{ok, …}` (retry = one model size up; settle = archive + free the sandbox, refuses unapplied changes) |
| `obuntu-ai threads group <id> [NAME]` / `groups --json` | `{ok, group, threads}` / `[{name, threads, running, waiting, failed, done}]` |
| `obuntu-ai threads import --from claude\|codex\|gemini\|grok\|opencode --list [--project DIR] [--limit N]` | `{source, label, found, sessions: [{id, title, project, started, updated, messages, model, provider, imported}]}` (read-only preview) |
| `obuntu-ai threads import --from SRC --id ID … \| --all` | `{source, imported: [{id, title, messages, redacted}], failed: [{id, error}]}` |
| `obuntu-ai threads watch --jsonl` | one line per change: `{thread_id, event}` (keeps running) |
| `obuntu-ai accounts --json` | `[{id, provider, label, signed_in}]` |
| `obuntu-ai-usage --json --paid` | usage snapshot, paid/cloud providers only, one row per account |

Event: `{seq, ts, kind, text, data}`.
`kind` is one of: `user`, `assistant`, `tool`, `diff`, `swap`, `needs_user`, `status`, `error`, `child`
(a sub-thread's report handed back to its parent; data `{child, child_status, provider, model, tokens, pending}`).
Unknown kinds must be ignored by front ends.

Prompt text may also be passed on stdin with `--prompt -`, which avoids long argv.
Thread ids are opaque strings. Front ends never read the state files directly.
Status: Tested in the Obuntu test VM (`ai-parallel-tasks`, `ai-threads-orchestration`, `ai-threads-import`). If the backend deviates from this, this file is updated in the same change.

## Backend details (ai/tasks/, as implemented)

- `list` returns newest-updated first. Field types: `provider` is a routing provider id
  (`claude-sub`, `codex-sub`, `gemini-sub`, `antigravity-sub`, `opencode-sub`, `ollama`) or
  null before the first run; `account` is an id from `obuntu-ai accounts --json`
  (`claude`, `claude@work`) or null for providers without accounts; `sandbox` is a bool;
  `needs_user` is null or a plain-English reason ("review 2 changed files", "Something
  needs you: …"). Extra fields front ends may use: `provider_label`, `key` (usage id the
  run is billed to, e.g. `claude-sub@work`), `reason`, `status` detail, `job`, `mode`
  (`edit`|`plan`), `cwd`, `sandbox_kind` (`worktree`|`copy`|`direct`), `sandbox_path`,
  `pinned` ({provider, account, label, model} or null), `handoffs`, `running`,
  `last_text`, `last_seq`, `tail` (last activity lines), `created_at`.
- `status` is one of `queued`, `preparing`, `starting`, `running`, `handing_off`, `done`,
  `failed`, `stopped`, `limited` (pinned and out of quota).
- `show` adds `prompt`, `events` and `attempts` (one per CLI run: key, model, kind, resumed).
- Event `data` by kind: `user` {pending}, `assistant` {key, model, partial?}, `tool` {tool, key},
  `swap` {frm, to, model, how: native|replay, reason}, `diff` {files?|applied?|discarded?},
  `status` {status, …}, `error` {key, error_kind}.
- `new` also takes `--mode edit|plan`, `--pin`, `--job`, `--title`, `--wait`, `--open`;
  with no `--project` it makes `~/AI Threads/<id>` and works there directly.
  `--account` alone (with `--provider auto`) is allowed.
- `diff` file entries also carry `add` / `del` line counts; the result has `sandbox`,
  `path` and `truncated` (patches are capped at 150 kB in total).
- `apply` returns `{ok, applied, root}`; it applies all or nothing and refuses when your
  folder changed in the same places. `stop` returns `{ok, status}`.
- Extra command: `obuntu-ai threads providers --json` → `[{id (key), provider, account,
  account_label, label, ready, why, limited, remaining_pct, plan, capacity, running, slots,
  model}]` for provider/account pickers. `obuntu-ai threads open` opens the AI Hub on Threads.
- `watch --jsonl` polls every 0.3 s (`--interval`); it emits only events newer than when it
  started, and `{kind: "status", text: "deleted"}` when a thread is deleted.
- Errors exit 1 with `{"error": …}` on stdout. `obuntu-ai tasks …` is an alias of `threads`.


## Orchestration (sub-threads, groups, states, tokens)

`list` / `show` rows also carry (all optional for older front ends):
`state` (`running` | `waiting` | `done` | `failed`), `parent` (thread id or null), `children` (ids),
`group` (name or null), `archived`, `tier` (`off` | `auto` | `local` | `small` | `medium` | `large`; the model
size, cheapest capable first), `tokens` and `tokens_total` (`{in, out, estimated}`; counts only; the total
includes sub-threads), `queued` (messages waiting for the current run to end), `imported`
(`{from, id, label, at, messages, redacted}` or null) and `cancelled`.

- `status` may also be `waiting`: the thread finished its own turn while sub-threads still work; it continues by
  itself once the last one has reported (at most 3 automatic continuations). `limited`, `stopped` and `queued` count
  as the `waiting` state; `preparing`, `starting`, `running`, `handing_off` as `running`.
- `list` hides archived threads; `list --all` includes them.
- `new` also takes `--group`, `--tier` and `--orchestrate` (the AI may run `obuntu-ai threads delegate
  "$OBUNTU_THREAD_ID" …` itself).
- Limits (ai-usage.toml `[tasks]`): `max_children` (8 per thread), `max_depth` (3), model per size
  `[tasks.tiers.<provider>] small = "…" large = "…"`.
- Providers: `grok-sub` (Grok Build CLI) and `openai` (OpenAI API key through the Codex CLI) join the routing
  providers; `threads providers --json` lists them like the others.
- Importers never modify the other tools' files and run only when asked; text is redacted for API keys, tokens,
  passwords and private keys; tool calls and tool output are not imported.
