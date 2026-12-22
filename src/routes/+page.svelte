<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "$lib/api";
  import ServerRow from "$lib/ServerRow.svelte";

  let view = $state<api.View | null>(null);
  let error = $state("");

  const groups = $derived(
    [...Map.groupBy(view?.servers ?? [], (server) => server.group)],
  );

  async function run(action: () => Promise<unknown>) {
    error = "";
    try {
      await action();
    } catch (e) {
      error = String(e);
    }
  }

  onMount(() => {
    const listening = api.onView((next) => (view = next));
    // Listen first, so no change is missed in between.
    run(async () => {
      await listening;
      view = await api.listServers();
    });
    return () => listening.then((stop) => stop());
  });
</script>

<header>
  <h1>Servers</h1>
  <button onclick={() => run(api.openConfig)}>Edit config</button>
  <button onclick={() => run(async () => (view = await api.reloadConfig()))}>Reload</button>
</header>

<main>
  {#if error}
    <p class="problem" role="alert">{error}</p>
  {/if}
  {#if view?.configError}
    <p class="problem" role="alert">
      The config file has a problem{view.servers.length ? ", so the last good list is shown" : ""}.
      Fix it, then press Reload.
      <code>{view.configError}</code>
    </p>
  {/if}
  {#each groups as [group, servers] (group)}
    <section>
      <h2>{group}</h2>
      <ul>
        {#each servers as server (server.id)}
          <ServerRow {server} />
        {/each}
      </ul>
    </section>
  {:else}
    {#if view && !view.configError}
      <p>No servers yet. Press Edit config to add some, then Reload.</p>
    {/if}
  {/each}
</main>

<style>
  :global(:root) {
    color-scheme: light dark;
    --bg: light-dark(#f3f4f6, #17191c);
    --card: light-dark(#ffffff, #212428);
    --sunken: light-dark(#f8f9fa, #1a1c1f);
    --line: light-dark(#dcdfe4, #353a40);
    --text: light-dark(#1b1e22, #e8eaed);
    --muted: light-dark(#5c636d, #a0a7b1);
    --link: light-dark(#1557b8, #8ab8ff);
    --good: light-dark(#1f8a4c, #4cc17c);
    --wait: light-dark(#b87503, #e8b04a);
    --bad: light-dark(#b3261e, #ff8f86);
    --mono: "Cascadia Mono", Consolas, monospace;
  }
  :global(body) {
    margin: 0;
    background: var(--bg);
    color: var(--text);
    font: 14px/1.4 "Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif;
    user-select: none;
  }
  :global(button) {
    font: inherit;
    color: inherit;
    padding: 4px 10px;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: var(--card);
  }
  :global(button:enabled:hover) {
    border-color: var(--muted);
  }
  :global(button:disabled) {
    opacity: 0.5;
  }
  :global(:focus-visible) {
    outline: 2px solid var(--link);
    outline-offset: -2px;
  }
  header {
    position: sticky;
    top: 0;
    z-index: 1;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 12px 16px;
    background: var(--bg);
  }
  h1 {
    flex: 1;
    margin: 0;
    font-size: 18px;
  }
  main {
    padding: 0 16px 16px;
  }
  h2 {
    margin: 14px 0 6px;
    font-size: 13px;
    font-weight: 600;
    color: var(--muted);
  }
  section:first-child h2 {
    margin-top: 2px;
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
    overflow: hidden;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--card);
  }
  ul > :global(li + li) {
    border-top: 1px solid var(--line);
  }
  .problem {
    margin: 0 0 12px;
    padding: 10px 12px;
    border: 1px solid var(--bad);
    border-radius: 8px;
    overflow-wrap: anywhere;
  }
  .problem code {
    display: block;
    margin-top: 6px;
    font: 12px/1.4 var(--mono);
    user-select: text;
  }
</style>
