# Daedalus {} agent guide

## Set up the workspace

Start the local daemon and open the project in Daedalus. On the Agent Board, choose
a team or start an individual agent. Check the client, model, working directory
and permissions before launch. Give each agent a distinct name and a short brief.
Keep task approval enabled until you have reviewed the proposed work.

From a person's shell, replace the example ID with the workspace ID shown by
`daedalus-ctl workspace list`. Inspect the board before starting another team.

```sh
daedalus-ctl workspace list
daedalus-ctl agent board --workspace 00000000-0000-0000-0000-000000000001
```

## Work from an agent terminal

Use the identity supplied by your own terminal. Keep access tokens private.
The short form `dae` runs `daedalus-ctl agent` in that pane. Review your startup
brief, teammates and unread messages before claiming a task.

```sh
dae team
dae inbox
dae next --wait 30
```

If your pane has no participant yet, ask the person to check the workspace and
join it from the Agent Board. When there is no approved task, wait for the lead.
Avoid claiming another agent's name. Keep one writer per checkout.

## Report the result

Check the assignment and completion criteria. Before changing files, confirm the
working directory and coordinate edits with the other participants. If blocked,
describe the decision needed. After verification, report the actual result and
test evidence. Choose the command matching your outcome and replace the example
text with your findings.

```sh
dae blocked "Which API version should the client target?"
dae done "Updated the parser" --tests "Parser regression tests passed"
```

The person can inspect reports on the Agent Board and decide whether to approve
further work. Run `daedalus-ctl agent --help` for additional commands.
