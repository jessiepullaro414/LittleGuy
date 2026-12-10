# Threat model (initial, phase 1-2)

To be extended each phase; the plan requires one before release.

| Asset | Threat | Control now | Later |
|---|---|---|---|
| Captured text (inbox) | Leaks via logs or crash reports | Logs record ids/counts only; `UserText` debug-prints its length | Export/delete controls, encryption-at-rest evaluation |
| Credentials | Stored in plain config | Config rejects unknown keys such as `api_key` and URLs with user:pass; only `credential_ref` names. The settings window stores typed keys and tokens in Credential Manager under derived names (`LittleGuy/model/<id>`, `LittleGuy/mcp/<id>`, not editable); password fields are read only on Save, then cleared and the UTF-16 buffer overwritten (best effort), the value is wrapped in `Secret` and dropped when Save returns; values are never logged, displayed or kept in app state; a stored key shows only as "Stored in Windows Credential Manager". Keys of removed profiles/servers are deleted on Save; renamed ones are moved | Use the keys for model calls (phase 3) |
| Credentials in error text | A key pasted into `config.toml` by mistake is echoed by the TOML parse error (it quotes the bad line) into the log, the startup message or the settings banner | Config errors are condensed to one line with the quoted source line dropped before they are logged or shown (`ui::form::condense_config_error`) | |
| Other programs' secrets | Edited config points `credential_ref` at e.g. Git's GitHub token, which then gets sent to a model endpoint | `credential_ref` and every Credential Manager call require the `LittleGuy/` prefix (`core::credentials`); values come back as `Secret` | Show which credentials exist in settings, never their values |
| The machine | Malicious character pack | Packs are data only: extension allowlist, no traversal/absolute/drive paths, no symlinks/junctions, zip entry/size/ratio limits checked before inflating, PNG size limits, strict manifest schema | Signed/known packs list |
| Chat bubble | Rendering untrusted markup (model replies from phase 3) | Markdown is parsed by pulldown-cmark into a fixed block model and drawn with DirectWrite: raw HTML is shown as text, images as their alt text, nothing is fetched; links open only after a confirmation showing the full URL, and only http/https; the transcript is memory-only | Phase 3: limit reply size and nesting for very large outputs |
| Plain-HTTP model endpoints | Prompts sent unencrypted | `allow_http` (settings: "Allow plain HTTP on my local network") permits http only to private-network IP literals; the setting says prompts are sent unencrypted | |
| Local database | Corruption or newer-schema downgrade | Transactions per migration, newer schema refused untouched, WAL, online backup | Restore UI, ACL hardening |
| User attention / privacy | Surveillance creep | No activity tracking; only the foreground-change event is used, to hide during full-screen apps, and nothing about it is stored | Same rule for jobs (phase 7) |
| External services | Unapproved mutation | No network code exists yet | Policy crate, approvals bound to exact arguments (phase 5) |
