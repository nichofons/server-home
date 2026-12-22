# Server Home: plan

A small Windows desktop app listing my localhost servers, each with a Start/Stop button.

## What v1 does

One window, one row per server, grouped by project:

```
Project A
  ● db       :5001   Running              [Stop]
  ● api      :5002   Starting…            [Stop]
  ○ web      :5003   Stopped              [Start]
Project B
  ● server   :5004   Running (elsewhere)  [Stop]
  ✕ web      :5005   Failed: exit code 1  [Start]
```

- Clicking the port opens the server in the browser.
- Clicking a row shows its last 200 lines of output, so a failed start can be diagnosed. Servers started elsewhere have no output to show.
- "Edit config" opens the config file in Notepad, since `.json` may have no default app; "Reload" re-reads it.
- Closing the window stops every server the app started, except [scheduled task servers](#scheduled-task-servers).

Not in v1: add/edit forms, tray icon, start with Windows, "start all", dependencies between servers, auto-restart.

## Stack

- **Tauri 2**, with Rust owning all processes. Rust (MSVC), the C++ build tools and Node are already installed.
- **Svelte 5 + TypeScript + Vite**, using SvelteKit because Tauri's template does. Tauri's template uses port 1420, which none of my projects use.
- **`process-wrap`** crate for Windows Job Objects.
- Tauri plugins: `single-instance` (two copies would fight over the same servers) and `opener` (browser and config file).

## Config

`servers.json` in the app's config directory, written with the [default servers](#default-servers) on first run.

```json
{
  "servers": [
    {
      "id": "a-db",
      "group": "Project A",
      "name": "db",
      "cwd": "C:\\path\\to\\project-a",
      "command": "docker compose up db",
      "stopCommand": "docker compose stop db",
      "port": 5001
    }
  ]
}
```

A server that already runs as a Windows scheduled task uses `task` in place of `command`:

```json
{
  "id": "c-api",
  "group": "Project C",
  "name": "api",
  "task": "Project C Server",
  "logFile": "C:\\path\\to\\project-c\\server.log",
  "port": 5006
}
```

Each entry has either `command` (with `cwd`) or `task`, never both. Optional fields: `stopCommand`, `env`, and `url` (default `http://localhost:<port>`; `null` means no link, as for a database).

An invalid file or duplicate `id` shows an error in the window and leaves running servers alone. A server edited or removed while running keeps its old entry until it stops.

### Default servers

My own list is in `src-tauri/src/default-servers.json`, which is not in git. Builds without it use `default-servers.example.json`.

Give every entry its own port, passing one in the command where projects share a default (for Vite, `npm run dev -- --port 5003 --strictPort`).

## How it works

### Starting

1. Look the port up in Windows' table of listening ports, which covers IPv4 and IPv6 (Vite often listens only on `::1`) without connecting to the server. If it is listed, the server is already running, so show that instead of starting a second copy.
2. Run the command through `cmd /d /s /c` in its folder, without a console window. This is needed because `npm` and `npx` are `.cmd` files.
3. Put the process in a Job Object that kills its contents when closed.
4. Read stdout and stderr into the 200-line buffer. Set `PYTHONUNBUFFERED=1` and `NO_COLOR=1` to keep output prompt and readable.

### Stopping

Run `stopCommand` if there is one (10-second limit), terminate the job, then wait for the port to close; Windows can hold it for a moment after the processes end. Killing only the direct child would leave the real server running, because `npm` → `node` and `uvicorn --reload` → `python` are process trees.

The job also covers crashes: if the app dies, Windows closes the job and its servers stop. Docker containers are the exception, since Docker runs them; they need `stopCommand`, so a db container survives an app crash.

This is a forced stop, not Ctrl+C, so servers don't run shutdown code. That is fine for dev servers. A server with an SQLite database restarted cleanly after a forced stop, with the database intact.

### Servers started elsewhere

Each entry has its own port, so an open port counts as running even if the server was started from a terminal or editor. It shows "Running (elsewhere)", its link works, and closing the app leaves it running.

Stop works too:

1. If the entry has a `stopCommand`, run it. For a Docker database this matters: Docker itself holds the port, so ending that process would take down Docker.
2. Otherwise, find the process listening on the port and ask first, showing its name and command line: "Stop node.exe (vite) on port 5003?" Then end it and its children.
3. Check that the port closed; if not, say so.

The question is there because the port could belong to something else.

### Closing

Closing the window stops every server the app started, all at once, running stop commands where there are any. The window stays open showing "Stopping…" until that is done. Servers started elsewhere and scheduled tasks keep running.

Only one copy of the app runs: a second launch brings the open window forward.

### Scheduled task servers

Some servers already run as a scheduled task, for example at logon. The app controls that task instead of starting a second copy:

- **Start:** `schtasks /Run /TN "<task>"`
- **Stop:** `schtasks /End /TN "<task>"`, then check that the port closed. A task set to run at logon starts again then.
- **Output:** the last 200 lines of `logFile`, since the task has no console.
- **Closing the app:** leaves it running, because other things may depend on it.

A task that runs as my user without elevation needs no admin rights to start or stop.

### Status

Checked once a second and sent to the window when it changes:

| Our process | Port | Status |
|---|---|---|
| none | closed | Stopped |
| none | open | Running (elsewhere) |
| alive | closed | Starting |
| alive | open | Running |
| exited without Stop | closed | Failed, with exit code |
| being stopped | either | Stopping |

For a scheduled task server, an open port means Running and a closed one means Stopped. After Start it shows Starting, then Failed if the port hasn't opened within 15 seconds.

The app never ends a process it did not start without asking, apart from `stopCommand` and tasks named in the config.

A start still going after 15 seconds says "Still starting, see output". `uvicorn --reload` keeps running after the server inside it fails, for example because its database is down.

### Window ↔ Rust

Commands: `list_servers`, `start_server(id)`, `stop_server(id)`, `get_port_owner(id)`, `stop_port_owner(id, pid)`, `get_logs(id)`, `open_server(id)`, `open_config`, `reload_config`. Event: `server-status`, carrying the whole list whenever anything changes.

Each row says whether stopping needs the question first (`confirmStop`).

`stop_port_owner` checks that `pid` still holds that entry's port before ending it.

Apart from that `pid`, the window sends only ids. Command lines come only from the config file, and the window gets no shell permission.

## Files

```
src/
  routes/+page.svelte    list, groups, config errors
  lib/ServerRow.svelte   status, button, output
  lib/api.ts             typed commands and events
src-tauri/src/
  lib.rs              setup, plugins, commands, shutdown
  config.rs           load and validate servers.json
  default-servers.json  my default servers (not in git)
  default-servers.example.json  used when that file is missing
  process.rs          start, stop, job objects, output
  task.rs             start and stop scheduled tasks, read log file
  ports.rs            listening ports, their owners, ending an owner
  status.rs           status table
  manager.rs          every server's state, start/stop/reload
```

## Build order

1. **Process control (built).** Still to check: entries that need Docker running. `git init`, scaffold, then `config.rs`, `process.rs` and `task.rs` with tests.
   *Done when:* a test starts an `npm` server, stops it, and finds the port free with no `node` left behind; killing the app in Task Manager does the same; a server with a database restarts cleanly after a forced stop; stopping a scheduled task frees its port and starting it brings the server back.
2. **Status and commands (built).** `status.rs`, the commands and the event.
   *Done when:* each row of the status table is covered by a test, including an `::1`-only listener; a server started from a terminal shows as running and can be stopped.
3. **Window (built).** Rows, output, browser links, config errors.
   *Done when:* every default server can be started, opened and stopped from the window.
4. **Finish (built).** Stop everything on close, single instance, icon, `npm run tauri build`.
   *Done when:* the installed app works from the Start menu and closing it leaves nothing it started running, including Docker containers, while scheduled tasks stay up.

Phase 1 comes first because stopping whole process trees is the only risky part.

## Later, if wanted

Tray icon with servers staying up, "start all" per project, start with Windows, an add/edit form.
