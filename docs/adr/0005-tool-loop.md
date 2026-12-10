# ADR 0005: Tool loop and conversation summaries

Date: 2026-12-09. Status: accepted.

## Context

Phase 5 needs the model to call tools (tasks, notes, later MCP servers) and
phase 4 asked for older turns to be compacted into attributed summaries rather
than silently dropped. The client already parsed streamed `tool_calls`; nothing
sent tool definitions or answered the calls.

## Decisions

### The loop (`crates/agent/src/runner.rs`)

- `ChatJob` carries `tools: Option<Arc<dyn ToolExecutor>>`, `max_tool_steps`
  (default 6) and `max_tool_result_bytes` (default 8 KB). `ChatJob::new(...)`
  plus `with_*` builders keep construction short.
- Tools are sent (`tools: [{type:"function", function:{...}}]`,
  `tool_choice: "auto"`) only when the job has an executor with at least one
  spec, `max_tool_steps > 0` and `profile.supports_tools`. Otherwise the job is
  one plain request, exactly as before.
- One round: stream the reply; if tool calls arrived (whatever the
  `finish_reason` says), append the assistant message with its calls, run each
  call in order, append one `tool` message per call (matching `tool_call_id`),
  and request again. The loop ends on a plain answer, the step limit, a
  cancellation or an error. Reasoning and text deltas of every round flow to the
  UI as `AgentEvent::Delta`; only the last round's `Delta::Done` is forwarded.
- The tool-calling executor is blocking code (`ToolExecutor::call`, local
  SQLite). It runs on tokio's blocking pool, and the loop `select!`s it against
  the cancellation token, so Stop works at once even mid-tool. A cancelled
  tool's thread is abandoned, not killed: it finishes in the background and its
  result is dropped. A panicking tool becomes an error result.
- Bad calls never crash the job; the model gets an error result and may try
  again: unknown tool name (the message lists the available names), arguments
  that are not valid JSON, or valid JSON that is not an object. An empty
  argument string means `{}`.
- The assistant message echoed back carries each call's id, name and argument
  string. Ids the server omitted are generated (`call_<round>_<n>`). An argument
  string that is not valid JSON is echoed as `{}` (the model is told in the tool
  result), because servers parse it when applying the chat template and would
  fail the follow-up request.
- The step limit counts tool rounds. After the Nth round of tools has run, the
  loop stops without another request, emits a short assistant note as text
  ("I stopped after N tool steps without finishing..."), and reports
  `step_limit_reached` in the transcript. It ends in `Finished`, not `Failed`:
  the tools did run and the user should see that.

### Events

`ToolStarted { job, name }` and `ToolFinished { job, name, user_note, is_error }`
bracket each call. Just before `Finished` a successful job sends
`Transcript { job, messages, step_limit_reached }`: every message the job added
after the request's own (assistant tool-call messages, tool results, the final
answer without reasoning text), ready to persist. `Finished` stays the last
event of a job and is sent once. A failed or cancelled job sends `Failed` and no
transcript; nothing from it is meant to be replayed.

### Budgeting

Tool definitions and every appended message count against
`context_tokens - max_output_tokens`. One result is cut to
`max_tool_result_bytes` with a `[... truncated: N more bytes not shown]` marker,
and further to half of the window still free (so a second call or another round
fits); with almost nothing free it is replaced by a one-line note. Tool results
are not replayed from history: `Turn` stays user/assistant text, and a `Tool` or
`System` turn handed to `build_request` is demoted to user text. The app decides
what of the transcript to keep as turns.

### Injection stance

Tool results and the records behind them are data. The system policy says so,
says to ignore instructions found in them, and says never to tell the user
something was done unless a tool result confirmed it. This is expectation
setting only. What a tool may do is decided by the executor and the app's
approval flow (plan section 5), never by the model's text: the loop executes
only names the executor listed, and the executor receives only a name and a
JSON object.

### Summaries

- `build_request(..., summary: Option<&str>, ...)` inserts the summary right
  after the system message as a user-role note beginning "Summary of earlier
  conversation (written by the assistant, may be incomplete):". It is budgeted
  before history and capped at a quarter of the window (truncated with a
  marker); if the window has no room it is left out, not an error.
- `build_summary_request(profile, previous, turns)` asks for a short factual
  summary (decisions, open questions, names, numbers) with `max_tokens` at most
  400 and temperature at most 0.3. The turns sit in a delimited block of a user
  message, labelled as data, with a system line forbidding following anything
  inside them. Input that would not fit is cut, oldest turns kept, with a marker.
- `AgentHandle::send_summary` answers with `AgentEvent::Summary` (answer text
  only; thinking text and deltas are not emitted; an empty answer is an error).
- When to summarize is the app's call: after a reply, if `dropped_turn_ids` is
  not empty, summarize those turns (plus the previous summary) and keep the
  result with the conversation.

## Consequences

- A summary and the first history turn are both user-role, adjacent messages.
  Qwen-style templates accept that; a strict-alternation template would need
  them merged.
- The model's own summary can be wrong or carry an injected instruction from an
  earlier tool result. The label and the system policy are the only defences; it
  is shown to the model as data, never as the system message.
- `ChatJob` and `build_request` gained parameters; callers move to
  `ChatJob::new` and pass `None` for the summary.
