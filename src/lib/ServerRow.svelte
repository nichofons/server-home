<script lang="ts">
  import * as api from "./api";

  let { server }: { server: api.Server } = $props();

  let busy = $state(false);
  let error = $state("");
  let owner = $state<api.Owner | null>(null);
  let open = $state(false);
  let slow = $state(false);
  let lines = $state<string[] | null>(null);
  let output = $state<HTMLElement>();

  const labels = {
    stopped: "Stopped",
    starting: "Starting…",
    running: "Running",
    elsewhere: "Running (elsewhere)",
    stopping: "Stopping…",
    failed: "Failed",
  };
  const up = $derived(server.status === "running" || server.status === "elsewhere");
  const canStart = $derived(server.status === "stopped" || server.status === "failed");
  const label = $derived(
    server.status === "failed"
      ? `Failed: ${server.message}`
      : slow
        ? "Still starting, see output"
        : labels[server.status],
  );
  // A failed start is already in the status, so don't show it twice.
  const shownError = $derived(
    server.status === "failed" && server.message === error ? "" : error,
  );

  async function run(action: () => Promise<unknown>) {
    busy = true;
    error = "";
    try {
      await action();
    } catch (e) {
      error = String(e);
    }
    busy = false;
  }

  const toggle = () =>
    run(async () => {
      owner = null;
      if (canStart) await api.startServer(server.id);
      else if (server.confirmStop) owner = await api.getPortOwner(server.id);
      else await api.stopServer(server.id);
    });

  const stopOwner = () =>
    run(async () => {
      const pid = owner?.pid;
      owner = null;
      if (pid !== undefined) await api.stopPortOwner(server.id, pid);
    });

  // The question no longer applies once the server has stopped by itself.
  $effect(() => {
    if (server.status !== "elsewhere") owner = null;
  });

  // Some tools, such as `uvicorn --reload`, keep running after the server itself has failed, so
  // a start that drags on points to the output.
  $effect(() => {
    if (server.status !== "starting") return;
    const timer = setTimeout(() => (slow = true), 15_000);
    return () => {
      clearTimeout(timer);
      slow = false;
    };
  });

  // Follow the output while it is shown.
  $effect(() => {
    if (!open) return;
    const id = server.id;
    let closed = false;
    async function load() {
      let next: string[];
      try {
        next = await api.getLogs(id);
      } catch (e) {
        next = [String(e)];
      }
      if (closed) return;
      const atEnd =
        !output || output.scrollHeight - output.scrollTop - output.clientHeight < 8;
      lines = next;
      if (atEnd) requestAnimationFrame(() => output?.scrollTo(0, output.scrollHeight));
    }
    load();
    const timer = setInterval(load, 1000);
    return () => {
      closed = true;
      clearInterval(timer);
      lines = null;
    };
  });
</script>

<li class={server.status}>
  <div class="row">
    <button
      class="summary"
      aria-expanded={open}
      title={open ? "Hide output" : "Show output"}
      onclick={() => (open = !open)}
    >
      <span class="dot"></span>
      <span class="name">{server.name}</span>
      <span class="label" title={label}>{label}</span>
    </button>
    {#if server.hasUrl}
      <button
        class="port"
        disabled={!up}
        title={up ? "Open in browser" : "Not running"}
        aria-label={`Open ${server.group} ${server.name} in browser, port ${server.port}`}
        onclick={() => run(() => api.openServer(server.id))}>:{server.port}</button
      >
    {:else}
      <span class="port">:{server.port}</span>
    {/if}
    <button
      class="action"
      disabled={busy || server.status === "stopping"}
      aria-label={`${canStart ? "Start" : "Stop"} ${server.group} ${server.name}`}
      onclick={toggle}>{canStart ? "Start" : "Stop"}</button
    >
  </div>

  {#if owner}
    <div class="note" role="alert">
      <p>Stop <strong>{owner.name}</strong> on port {server.port}? It wasn't started from here.</p>
      {#if owner.command}<code>{owner.command}</code>{/if}
      <div class="choices">
        <button onclick={stopOwner}>Stop it</button>
        <button onclick={() => (owner = null)}>Cancel</button>
      </div>
    </div>
  {/if}

  {#if shownError}
    <p class="note error" role="alert">{shownError}</p>
  {/if}

  {#if open && lines}
    {#if lines.length}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex (so the keyboard can scroll it) -->
      <pre bind:this={output} tabindex="0" aria-label="Output">{lines.join("\n")}</pre>
    {:else}
      <p class="note">
        {server.status === "elsewhere"
          ? "Started elsewhere, so there is no output to show."
          : "No output yet."}
      </p>
    {/if}
  {/if}
</li>

<style>
  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0 8px 0 0;
  }
  .summary {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 9px 4px 9px 12px;
    border: 0;
    background: none;
    text-align: left;
  }
  .dot {
    flex: none;
    width: 9px;
    height: 9px;
    border: 1.5px solid var(--muted);
    border-radius: 50%;
  }
  .running .dot,
  .elsewhere .dot {
    border-color: var(--good);
    background: var(--good);
  }
  .starting .dot,
  .stopping .dot {
    border-color: var(--wait);
    background: var(--wait);
  }
  .failed .dot {
    border-color: var(--bad);
    background: var(--bad);
  }
  .name {
    flex: none;
    min-width: 3.5em;
    font-weight: 600;
  }
  .label {
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .failed .label {
    color: var(--bad);
  }
  .port {
    flex: none;
    font-variant-numeric: tabular-nums;
    color: var(--muted);
    padding: 4px;
  }
  button.port {
    border: 0;
    background: none;
  }
  button.port:enabled {
    color: var(--link);
    text-decoration: underline;
    text-underline-offset: 3px;
  }
  button.port:disabled {
    opacity: 1;
  }
  .action {
    flex: none;
    width: 58px;
  }
  .note {
    margin: 0;
    padding: 2px 12px 10px 31px;
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .note p {
    margin: 0 0 6px;
    color: var(--text);
  }
  .note code {
    font: 12px/1.4 var(--mono);
  }
  .error {
    color: var(--bad);
  }
  .choices {
    display: flex;
    gap: 8px;
    margin-top: 8px;
  }
  pre {
    margin: 0;
    max-height: 220px;
    overflow: auto;
    padding: 8px 12px;
    border-top: 1px solid var(--line);
    background: var(--sunken);
    font: 12px/1.45 var(--mono);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    user-select: text;
  }
</style>
