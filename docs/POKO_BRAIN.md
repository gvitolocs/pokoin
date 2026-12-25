# Poko brain

The website chat (`POST /api/poko-chat`) can answer in-process inside the Pokoin Rust API. The brain makes one OpenAI-compatible chat call with native `tools`. Market tools run in this same process, in parallel. A second model call happens only when tools ran. A turn with no tools is one model call. A market turn is two, unless the model keeps calling tools up to the round cap. The finished text can buy two calls more, one at most each: one when it came back as tool markup rather than an answer, and one when it came back in another language than the member wrote in. `llm_calls` on the reply counts every call the turn made, including a language retry that was asked for and did not answer.

Hermes stays available. Any brain error, or an empty reply, uses the existing Hermes HTTP path. The HTTP response shape does not change. When the brain answered, `source` is `poko-brain`. The assistant event stored in Firestore also gets a `metadata` map (`provider`, `model`, `elapsedMs`). That map is not copied into the JSON the website reads back. The `provider` and `model` in it are the pair that wrote the text being sent, which after a language retry is the retry's own, so what the reply reports and what was logged are the same answer.

## Flow

1. The chat handler still does sign-in, the rate limit, photo identification, personal context, and the transcript write.
2. `POKO_BRAIN_MODE` chooses the answerer (see Rollout).
3. The abuse screen runs on the user message. A hit returns `I can't help with that.`, or `Je ne peux pas aider pour ça.` when the member wrote in French, and does not call a model. A language with no refusal line of its own keeps the English one. The same user stays blocked for the life of the process, and a later ordinary message from them is refused the same way: the block is about the member, not about the sentence, so a reply that only quotes a refusal line is an answer and does not report a block.
4. If `POKO_GUARD_URL` and `POKO_GUARD_MODEL` are both set, a Qwen3Guard-Gen style check runs on the user message (3s). `Safety: Unsafe` is a short refusal and skips the main model. Transport errors and other failures are logged and ignored.
5. When `POKO_BRAIN_HONCHO_URL` is set, the brain reads Honcho before the first model call and waits at most `POKO_BRAIN_HONCHO_TIMEOUT_MS`. A timeout or any error is one warn log and no memory text. The turn still runs. See Memory (Honcho).
6. The model sees one system prompt, one extra system message with the handler's context blocks (market directive, personal intent, photo and card context, the reply-cards line), an optional system message with what Poko remembers (at most 3,000 characters), the last 10 chat events (oldest first, at most 6,000 characters), and the user message.
7. Tool calls in one round run together. Each tool has `POKO_BRAIN_TOOL_TIMEOUT_MS` (default 15000, 1000-30000; `top_sellers` takes 8-9 s on the Pi replica). A failure or a timeout is `{"ok":false,"error":...}` for the model. Each result is capped at 6,000 characters and a round at 16,000. A result over the cap loses whole rows from its largest list, in the number needed to fit, and when no list row is left to drop the remaining fields are kept up to the cap and the rest is replaced by a note: what the model reads is always valid JSON and never longer than the bound. The `truncated` and `thinned` flags a tool sets stay in the stored payload and never in what the model reads. A result the round has no room for is `{"ok":false,"retry":"ask again for this one"}`: it does not read as data, and it says no count.
8. After the last allowed tool round, one more call uses `tool_choice: "none"` so the model has to answer.
9. The reply is sanitized (tool markup including DeepSeek DSML, raw tool names, markdown headings and emphasis). If the model leaks tool-call syntax into text on the forced final call, the brain retries once on the same provider without the `tools` field and a short system reminder; if that still fails, it tries the next provider the same way. A reply that still contains tool markup, or nothing readable, is an error (Hermes fallback). A call that answers with nothing is not a usable completion either: the turn asks the next provider and, when none answers, ends as the failed provider the handler already knows how to answer. The output guard, when configured, can replace it. Sentences where the assistant talks about its own limits are removed and the rest of the answer stays; the languages whose limit wording is known are English and Italian, and every rule names the assistant or its answer, so a price limit, a "limited edition" printing, a token ceiling on a transfer or a set's print run is not touched. A rule that speaks in the assistant's own voice names the object too — the rows, the list, the rest, the whole answer, its context or memory — because the same verb reads an offer as easily as it reads a row: "I can only see two listings for this card.", "We could only list 4 sellers with stock.", "Non riesco a vedere offerte sotto i 10 PKN." and "Posso solo consigliarti di aspettare." are answers and stay. The rule reads the whole reply as whole sentences, so a removal never starts or ends inside a word, and the same wording twice in one reply removes one sentence: a repeated market fact keeps both. The lines Poko is told to refuse with are never a limit sentence, so a reply that holds only one of them is sent as the answer. When nothing but limit sentences was left, the answer becomes one neutral line, and a reply that was only markup becomes the fallback line. Both are written in the language the turn was pinned to, never in the language of whatever words survived: Italian, Portuguese, Spanish, French or German have a pair, and any other of the eleven keeps the English one. `POKO_BRAIN_EMPTY_REPLY_MESSAGE` replaces those two lines with the operator's own sentence, in place and never joined to one; it never touches an answer that has content of its own, and it does not turn a silence into a reply. Reply cards are attached only when the model ends with a `[[cards: ...]]` line: each listed cardId or name is matched against tool results (names can be narrowed by set or collector number mentioned in the reply), capped at three cards (four when the reply asks which printing with a question mark and lists at least two ids). General observations without that line attach no cards. When the provider stopped the answer at the requested length, the text is cut back to the last whole sentence, and an unfinished `[[cards: ...]]` line goes with it; a closed one stays. The handler still runs `attach_reply_cards` to resolve ids and strip the marker.
10. The answer language is the member's. It is the language of the message they typed, and of the last message of theirs that said one, English when none did; a message the server wrote in the member's place (a turn that carries only a chosen card or a photo, so one whose text is a stand-in opening named in `poko_brain/lang.rs` rather than words the member typed, and whose photo addresses are read as addresses rather than as words) is not evidence, and neither is the assistant's own earlier answer. A pinned line in front of that message names the language, and an answer that came back in another one buys one rewrite on the same provider, asked as a member turn that says to keep the `[[cards: ...]]` line exactly. The rewrite is used only when it reads as the pinned language; a rewrite in a third language, or one too short to read, gives way to the first answer, and an answer in the wrong language is sent rather than dropped. The markup check, the empty check and the output guard run on the text that goes out, so they apply to that rewrite as they did to the first answer. The language is resolved before anything is answered, so a turn the abuse screen refuses without a model call is refused in that same language. One info log line names the pinned language and which of these outcomes happened, in `language` and `language_retry`: `pinned`, `retried`, `retry-miss`, `retry-failed`, `skip-budget`, `guard-replaced`, `retry-guard-replaced`, `refused` for a turn that never reached a model. `language` is the ISO code (`it`, `fr`), never the language's name.

Provider order is `POKO_BRAIN_PROVIDERS` (default `deepseek,gemini`: DeepSeek Flash is paid and fastest in the 2026-10-16 test, 1.3 s for a tool call; Gemini free can run out of daily quota). A provider with no key, or no model, is skipped. The local provider's key is optional. The next provider is used on a transport error or timeout, HTTP 408, 409, 425, 429, or 5xx, HTTP 401 or 403, or an unusable body (no choices, or tool arguments that are still not JSON after one repair). HTTP 401 and 403 also mark that provider down for 10 minutes in this process. A turn that already ran tools retries the next call with the same messages, including the tool results.

Each model call is logged at info: provider, model, milliseconds, HTTP status, and how many tool calls were requested. The API key and the prompt are not logged.

The per-call timeout is `POKO_BRAIN_CALL_TIMEOUT_MS` (default 15000) and is also cut to whatever remains of `POKO_BRAIN_BUDGET_MS` (default 40000). When the turn budget is gone, the brain returns an error and the handler uses Hermes.

## Environment

| Variable | Default | Meaning |
| --- | --- | --- |
| `POKO_BRAIN_MODE` | `hermes` | `hermes`, `canary`, or `rust`. Anything else is `hermes`. |
| `POKO_BRAIN_CANARY_UIDS` | empty | Comma-separated Firebase uids or account emails (emails match case-insensitively). Used only when mode is `canary`. |
| `POKO_BRAIN_PROVIDERS` | `deepseek,gemini` | Provider order. Unknown names are ignored. |
| `GEMINI_API_KEY` | none | Required or Gemini is skipped. |
| `POKO_BRAIN_GEMINI_MODEL` | `gemini-2.5-flash-lite` | Gemini model. Base URL `https://generativelanguage.googleapis.com/v1beta/openai`. |
| `DEEPSEEK_API_KEY` | none | Required or DeepSeek is skipped. |
| `POKO_BRAIN_DEEPSEEK_MODEL` | `deepseek-flash` | DeepSeek model. Base URL `https://api.deepseek.com/v1`. |
| `OPENROUTER_API_KEY` | none | Required or OpenRouter is skipped. |
| `POKO_BRAIN_OPENROUTER_MODEL` | none | Required or OpenRouter is skipped. Base URL `https://openrouter.ai/api/v1`. |
| `POKO_BRAIN_LOCAL_URL` | none | OpenAI-compatible base, for example `http://192.168.178.55:11436/v1`. Required or local is skipped. |
| `POKO_BRAIN_LOCAL_MODEL` | none | Required or local is skipped. |
| `POKO_BRAIN_LOCAL_KEY` | none | Optional bearer token. |
| `POKO_BRAIN_LOCAL_EXTRA` | none | JSON object merged into the local request body, for example `{"chat_template_kwargs":{"enable_thinking":false}}`. |
| `POKO_BRAIN_CALL_TIMEOUT_MS` | `15000` | Timeout for one model call. `0` or junk uses the default. |
| `POKO_BRAIN_BUDGET_MS` | `40000` | Budget for the whole brain turn. `0` or junk uses the default. |
| `POKO_BRAIN_TOOL_TIMEOUT_MS` | `15000` | Per-tool limit in ms (1000-30000). |
| `POKO_BRAIN_MAX_TOOL_ROUNDS` | `3` | Tool rounds before the forced `tool_choice: none` call. |
| `POKO_BRAIN_EMPTY_REPLY_MESSAGE` | unset | One sentence the operator writes for a turn that has nothing to say. Trimmed, and used only at 300 characters or fewer; unset, blank or longer means the built-in Italian/Portuguese/Spanish/French/German/English lines. It stands in for those lines in place, is never joined to one, and never replaces an answer that has content of its own or an empty one. |
| `POKO_GUARD_URL` | none | OpenAI-compatible base for the guard. Both this and the model must be set. |
| `POKO_GUARD_MODEL` | none | Guard model name, for a Qwen3Guard-Gen style endpoint. |

Honcho memory has its own variables. They are listed under Memory (Honcho). Leave the URL unset and memory stays off.

Calls use `temperature` 0.4, `max_tokens` 700, and no streaming.

## Rollout

1. **hermes** (default). Every chat still goes to Hermes. Ship the binary with the variable unset.
2. **canary**. Set `POKO_BRAIN_MODE=canary` and `POKO_BRAIN_CANARY_UIDS` to the Firebase uids that should use the brain. Everyone else still uses Hermes. A canary uid falls back to Hermes if the brain errors or the reply is empty.
3. **rust**. Set `POKO_BRAIN_MODE=rust`. Every signed-in chat uses the brain, with the same Hermes fallback.

## Roll back

Set `POKO_BRAIN_MODE=hermes` (or unset it) and restart the API process. No data migration. In-process provider cooldowns and abuse blocks are memory only; a restart clears them. Hermes does not need a change.

To pull one person off the canary, remove their uid from `POKO_BRAIN_CANARY_UIDS` and restart.

## Memory (Honcho)

The brain can read and write the same Honcho workspace Hermes Poko uses, so a user's existing memories stay on the same peer and session ids. Memory is off when `POKO_BRAIN_HONCHO_URL` is unset. The eval binary has no extra switch: it stays off unless that variable is set in the environment.

Identity matches Hermes `safeId` for the website. The user peer is `poko_user_<uid>` and the session is `poko_session_<sessionId or uid>`. Every character outside `[A-Za-z0-9_-]` becomes `_`. An empty id becomes `anonymous`. The website handler passes the Firebase uid and the chat session id (the uid when the client sent none) and leaves the Honcho id overrides empty. Telegram and Discord callers pass the ids Hermes already built (`telegram_user_<id>`, `telegram_chat_<id>`, `discord_guild_user_<guild>_<account>`, `discord_channel_<id>`). Those overrides are used as-is after the same character replace, with no extra prefix. An empty override is ignored.

Before the first model call the brain sends one GET:

`GET /v3/workspaces/{workspace}/sessions/{session}/context?summary=true&tokens=4000&peer_target={user peer}&peer_perspective={agent peer}`

That is the Hermes session context: the summary, the user's representation from Poko's perspective, and the peer card when Honcho includes it. There is no second card call and no `peer.chat` call. Semantic search is off unless `POKO_BRAIN_HONCHO_SEARCH` is `true`, `1`, or `yes`. When it is on, the query also sends `search_query` (the current message), `search_top_k=5`, and `max_conclusions=20`. On Honcho 3.1.2 at `127.0.0.1:8000`, the GET without `search_query` returned in about 10 ms, and with it took about 5.3 s even for an empty session, which is why search defaults off. The whole read stops at `POKO_BRAIN_HONCHO_TIMEOUT_MS`. A timeout, a non-2xx response, or a transport error is one warn log and an empty block. The turn continues.

When Honcho returns something, it becomes one extra system message, at most 3,000 characters, starting with "What Poko remembers about this user (from earlier chats; prefer today's tool data):". The system prompt tells Poko to use names, collection, preferences, and earlier questions naturally and not to recite that block. An empty context adds no message.

Each turn logs `memory_ms`, `memory_chars` and `memory_scope` at info. `memory_scope` names the peer and session the read was addressed to and who named each one: `peer poko_user_<uid> from member id, session poko_session_<chat id> from turn`, or `from caller` for an id a caller supplied instead. The block header says "about this user", which is Poko's own claim only when Poko picked the peer from the member id, so a caller-set peer is not read back as the member's. A turn with neither a member id nor a caller's peer reads nothing and says `no member id`; a turn refused before any model call says `not read`.

After a successful brain answer, a background task writes the turn. It does not delay the HTTP reply. The task has a 5 second timeout. It get-or-creates the user peer, the agent peer, and the session, adds both peers, then posts the user text and the Poko reply:

`POST /v3/workspaces/{workspace}/peers` with `{"id":"<peer id>"}`

`POST /v3/workspaces/{workspace}/sessions` with `{"id":"<session id>"}`

`POST /v3/workspaces/{workspace}/sessions/{session}/peers` with `{"<user peer>":{},"<agent peer>":{}}`

`POST /v3/workspaces/{workspace}/sessions/{session}/messages` with a `messages` array. Each item has `content`, `peer_id`, and `metadata` of `channel` `pokoin-web`, `role` (`user` or `assistant`), and `source` `poko-brain`.

Failure is a warn log. The task then logs `memory_saved` true or false. Abuse blocks and input-guard refusals do not read or write. If the brain errors and the handler falls back to Hermes, this task does not write; Hermes writes its own memory. An optional API key is sent as `Authorization: Bearer`.

| Variable | Default | Meaning |
| --- | --- | --- |
| `POKO_BRAIN_HONCHO_URL` | unset (off) | Honcho origin(s), comma-separated, tried in order on a connection failure; the one that answers is remembered for the process. Production: `http://127.0.0.1:18000,http://172.31.250.14:18000` (the Pi reaches the nezopt Honcho through the `pokoin-honcho-pi-tunnel` reverse SSH tunnel on 127.0.0.1:18000; k3s pods through the `pokoin-honcho-bridge` container on the overflow network). No path; a trailing slash is stripped. |
| `POKO_BRAIN_HONCHO_API_KEY` | none | Optional bearer token. Empty means no `Authorization` header. |
| `POKO_BRAIN_HONCHO_WORKSPACE` | `poko-peer1` | Workspace id. Same default as Hermes `POKO_HONCHO_WORKSPACE_ID`. |
| `POKO_BRAIN_HONCHO_AGENT_PEER` | `poko` | Agent peer id. Same default as Hermes `POKO_HONCHO_AGENT_PEER_ID`. |
| `POKO_BRAIN_HONCHO_TIMEOUT_MS` | `1500` | Read budget in milliseconds. Clamped to 200–5000. Unset or junk uses 1500. |
| `POKO_BRAIN_HONCHO_SEARCH` | off | `true`, `1`, or `yes` adds semantic search to the context GET. Anything else, including unset, leaves it off. |

## What this does not include

Hermes still answers Discord, Telegram, and the other non-website surfaces. The website falls back to Hermes when the brain errors or the reply is empty. Deliberately not ported:

- The JSON action planner and its 3–5 sequential model calls.
- The HTTP hop from Hermes back to `POST /api/poko-market`. Tools run in-process.
- Social posting, Discord admin, operator skills, Obscura web crawl, image generation, and reminders.
- Honcho dialectic peer chat (`peer.chat`), cross-workspace conclusion reads, and legacy owner-alias recall. The session-context read and the post-turn write are in Memory (Honcho).
- The disk-backed `poko-abuse` stdin server. The same rules run in memory for the life of the API process.
- Per-day provider blocks. A 401 or 403 only cools that provider down for 10 minutes.
- Contract-address and social-post text rewriting, and the planner line that tells the model a reply used no tools.
