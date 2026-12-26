<script lang="ts">
  // «Оптимизировать» (раздел 5.7 ТЗ, переделано по замечанию автора
  // 26.12.2026): сначала — что изменится, зачем и чего ждать, лишнее можно
  // снять; потом работа и отчёт. FPS не вырос — советы, что проверить.
  import { onMount } from "svelte";
  import { api, type OptimizeAdvice, type OptimizeReport, type OptimizeStep, type SnapshotInfo } from "../lib/api";
  import { refresh } from "../lib/builds.svelte";
  import { ago } from "../lib/format";
  import { openBuild, openSettings, go } from "../lib/nav.svelte";
  import { attempt, toast } from "../lib/toast.svelte";
  import Icon from "./Icon.svelte";
  import Modal from "./Modal.svelte";

  let { id, name, onclose }: { id: string; name: string; onclose: () => void } = $props();

  let phase = $state<"loading" | "choose" | "running" | "done">("loading");
  let steps = $state<OptimizeStep[]>([]);
  let chosen = $state<string[]>([]);
  let report = $state<OptimizeReport | null>(null);
  let advice = $state<OptimizeAdvice[] | null>(null);
  let asking = $state(false);
  let error = $state("");
  /// Снапшот прошлой оптимизации — к ней тоже можно откатиться.
  let last = $state<SnapshotInfo | null>(null);

  const EFFECT = {
    fps: "FPS",
    smooth: "меньше рывков",
    memory: "память",
    load: "запуск",
    look: "красота",
    none: "не FPS",
  } as const;

  const planned = $derived(steps.filter((s) => s.state === "planned"));
  const rest = $derived(steps.filter((s) => s.state !== "planned"));
  const forFps = $derived(planned.some((s) => chosen.includes(s.id) && s.effect === "fps"));
  const changed = $derived(report?.steps.some((s) => s.state === "done") ?? false);

  onMount(() => {
    api
      .optimizePreview(id)
      .then((list) => {
        steps = list;
        chosen = list.filter((s) => s.state === "planned" && s.on).map((s) => s.id);
        phase = "choose";
      })
      .catch((e) => {
        error = String(e);
        phase = "choose";
      });
    api
      .snapshots(id)
      .then((list) => (last = list.filter((s) => s.reason === "перед оптимизацией" && !s.current).sort((a, b) => b.created - a.created)[0] ?? null))
      .catch(() => {});
  });

  async function run() {
    phase = "running";
    error = "";
    advice = null;
    try {
      report = await api.optimizeBuild(id, chosen);
      refresh();
    } catch (e) {
      error = String(e);
    }
    phase = "done";
  }

  async function help() {
    asking = true;
    advice = (await attempt("Советы", () => api.optimizeAdvice(id))) ?? null;
    asking = false;
  }

  async function rollback(snap: string) {
    const ok = await attempt("Откат", () => api.snapshotRestore(id, snap).then(() => true));
    if (ok) {
      toast("Оптимизация отменена — сборка как была");
      refresh();
      onclose();
    }
  }

  function settings() {
    onclose();
    go("settings");
    openSettings("optimize");
  }

  const toggle = (k: string) => (chosen = chosen.includes(k) ? chosen.filter((x) => x !== k) : [...chosen, k]);
  const ICON = { planned: "check", done: "check", skipped: "minus", info: "info", failed: "error" } as const;
</script>

{#snippet line(s: OptimizeStep)}
  <li class={s.state}>
    <Icon name={ICON[s.state]} size={16} />
    <span>
      <b>{s.title}</b> — {s.text}
      {#if s.state === "done" && s.expect}<span class="muted small expect">{s.expect}</span>{/if}
    </span>
  </li>
{/snippet}

<Modal title="Оптимизация «{name}»" width={680} closable={phase !== "running"} {onclose}>
  {#if error}<p class="bad"><Icon name="error" size={18} />{error}</p>{/if}

  {#if advice}
    <p>Почему FPS мог не вырасти. Сначала то, что лаунчер нашёл у вас сам.</p>
    <ul class="steps">
      {#each advice as a (a.title)}
        <li class={a.found ? "found" : "skipped"}>
          <Icon name={a.found ? "warning" : "info"} size={16} />
          <span><b>{a.title}.</b> {a.text}</span>
        </li>
      {/each}
    </ul>
  {:else if phase === "loading"}
    <p class="muted"><span class="spin"></span>Смотрю, что можно улучшить. Пока ничего не меняю…</p>
  {:else if phase === "choose"}
    {#if planned.length}
      <p>Вот что изменится. Снимите то, что вам не нужно: сделаю только отмеченное.</p>
      <ul class="plan">
        {#each planned as s (s.id)}
          <li>
            <label>
              <input type="checkbox" checked={chosen.includes(s.id)} onchange={() => toggle(s.id)} />
              <span class="body">
                <span><b>{s.title}</b> — {s.text}</span>
                <span class="muted small">{s.expect}</span>
              </span>
              <span class="tag" class:fps={s.effect === "fps"}>{EFFECT[s.effect]}</span>
            </label>
          </li>
        {/each}
      </ul>
      <p class="muted small">
        {forFps
          ? "Сколько прибавится кадров, заранее не знает никто: это зависит от ПК, сборки и места в мире. "
          : "Среди отмеченного нет ничего, что поднимает FPS. "}Перед изменениями сохраню снапшот: всё вернётся одной кнопкой.
      </p>
    {:else if !error}
      <p>Менять нечего: всё, что лаунчер умеет, в этой сборке уже сделано.</p>
    {/if}
    {#if rest.length}
      <details open={!planned.length}>
        <summary class="small">Что проверено и пропущено · {rest.length}</summary>
        <ul class="steps">{#each rest as s (s.id + s.text)}{@render line(s)}{/each}</ul>
      </details>
    {/if}
  {:else if phase === "running"}
    <p class="muted"><span class="spin"></span>Делаю отмеченное… Подробности — в «Загрузках».</p>
  {:else if report}
    <ul class="steps">{#each report.steps as s (s.id + s.text)}{@render line(s)}{/each}</ul>
    <p class="muted small">
      {changed
        ? "Изменения сработают при следующем запуске. Сравните FPS (F3) в том же месте, что и раньше. Не помогло — «FPS не вырос?» или «Откатить»."
        : "Ничего не изменилось."}
    </p>
  {/if}

  {#snippet footer()}
    {#if advice}
      <button class="btn back" onclick={() => (advice = null)}><Icon name="arrow-left" size={18} />Назад</button>
      {#if report && changed}
        <button class="btn" onclick={() => rollback(report!.snapshot)}><Icon name="restore" size={18} />Откатить</button>
      {:else if last}
        {@const snap = last}
        <button class="btn" title="Оптимизация была {ago(snap.created)}" onclick={() => rollback(snap.id)}>
          <Icon name="restore" size={18} />Откатить прошлую
        </button>
      {/if}
      <button class="btn btn-primary" onclick={onclose}>Готово</button>
    {:else if phase === "choose"}
      <button class="btn btn-quiet back" disabled={asking} onclick={help}>FPS не вырос?</button>
      <button class="btn btn-quiet" title="Что отмечено сразу" onclick={settings}>Настроить…</button>
      {#if planned.length}
        <button class="btn btn-primary" disabled={!chosen.length} onclick={run}>Сделать · {chosen.length}</button>
      {:else}
        <button class="btn btn-primary" onclick={onclose}>Понятно</button>
      {/if}
    {:else if phase === "done"}
      {#if report && changed}
        <button class="btn back" onclick={() => rollback(report!.snapshot)}><Icon name="restore" size={18} />Откатить</button>
      {/if}
      <button class="btn btn-quiet" disabled={asking} onclick={help}>FPS не вырос?</button>
      {#if report?.steps.some((s) => s.id === "memory" && s.state === "done")}
        <button class="btn btn-quiet" onclick={() => (onclose(), openBuild(id, "settings"))}>Настройки сборки</button>
      {/if}
      <button class="btn btn-primary" onclick={onclose}>Готово</button>
    {/if}
  {/snippet}
</Modal>

<style>
  p {
    margin: 0 0 var(--s3);
  }
  .plan,
  .steps {
    display: flex;
    flex-direction: column;
    gap: var(--s2);
    margin: 0 0 var(--s4);
    padding: 0;
    list-style: none;
  }
  .plan label {
    display: flex;
    align-items: flex-start;
    gap: var(--s3);
    padding: var(--s3);
    border: 1px solid var(--border);
    border-radius: var(--r);
    line-height: 1.45;
    cursor: pointer;
  }
  .plan label:hover {
    border-color: var(--border-strong);
  }
  .plan input {
    flex: none;
    margin-top: 4px;
  }
  .body {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .tag {
    flex: none;
    padding: 2px 8px;
    border: 1px solid var(--border-strong);
    border-radius: 999px;
    color: var(--text-muted);
    font-size: var(--fs-12);
    white-space: nowrap;
  }
  .tag.fps {
    border-color: var(--accent);
    color: var(--text);
  }
  details {
    margin-top: var(--s3);
  }
  summary {
    margin-bottom: var(--s2);
    cursor: pointer;
  }
  .steps li {
    display: flex;
    align-items: flex-start;
    gap: var(--s2);
    line-height: 1.45;
  }
  .steps li :global(svg) {
    flex: none;
    margin-top: 3px;
  }
  .expect {
    display: block;
  }
  .done :global(svg) {
    color: var(--accent);
  }
  .skipped {
    color: var(--text-muted);
  }
  .info :global(svg) {
    color: var(--text-muted);
  }
  .found :global(svg) {
    color: var(--warning);
  }
  .failed,
  .bad {
    color: var(--danger);
  }
  .bad {
    display: flex;
    gap: 6px;
  }
  .back {
    margin-right: auto;
  }
</style>
