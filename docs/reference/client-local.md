# Client-local approvals

List connected windows and tabs with `client.sessions.list`. The list contains a session ID,
client type, and supported action IDs. The client’s connection diagnostics show its session ID.
Pass the chosen ID as `session_id` and a fresh
non-nil UUID as `request_id` to submit an operation.

![Browser approval dialog showing that clipboard text goes to the authenticated requester](../screenshots/browser-local-approval.png)

```sh
printf '{"request":{"action":"client.sessions.list"}}\n' | daedalus-ctl rpc run
printf '{"session_id":"%s","request_id":"%s","request":{"action":"clipboard.read_text"}}\n' \
  "$SESSION_ID" "$REQUEST_ID" | daedalus-ctl rpc run
printf '{"request":{"action":"client.request.status","receipt":"%s"}}\n' "$RECEIPT" |
  daedalus-ctl rpc run
```

The person using the chosen window or tab sees the request, its attribution, and its
target. Clipboard reads and file opens return text to the requester after approval.
The immediate reply carries a private receipt in `result.value`. Use that receipt to
poll `client.request.status` without putting it in a URL. Retrying the same envelope
with the same requester credentials returns the original receipt during retention.
Keep the request ID private and use a new ID if the payload changes.

Unanswered requests expire after 60 seconds. Results are available for five minutes,
after which the retained receipt reports `expired` for up to five more minutes. If the client
disconnects after approval, the result is `indeterminate`. Check for any local effect
before submitting a fresh request for approval.

Clipboard text and workspace or widget-template TOML are limited to 256 KiB of UTF-8.
File open returns a basename and text. File save accepts a suggested TOML basename
and text. The browser opens a save picker where supported and otherwise reports that a
download started. Both clients can open HTTP or HTTPS links. Editor launch is available
on desktop for an existing regular file at an absolute path on the desktop host, with
optional positive line and column numbers. A column alone uses line 1. The desktop uses its
configured editor or platform opener. On Linux, native file dialogs use the desktop portal
or Zenity.

The same v2 envelopes work with the loopback HTTP action route. The event feed records
successful local actions with the action ID and daemon-resolved requester attribution.

See the [CLI and HTTP reference](cli.md) for authorization and event cursors.
