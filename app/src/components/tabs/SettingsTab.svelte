<script lang="ts">
  // Настройки сборки: загрузчик модов, память и аргументы JVM поверх общих настроек.
  import { onDestroy } from "svelte";
  import { api, type BuildSettings, type Config, type Entry, type Loader } from "../../lib/api";
  import { LOADERS, loaderLabel, loaderTitle } from "../../lib/loaders";
  import LoaderVersion from "../LoaderVersion.svelte";
  import { refresh } from "../../lib/builds.svelte";
  import { openBuild, openSettings } from "../../lib/nav.svelte";
  import { busyLabel, play } from "../../lib/play.svelte";
  import { attempt, toast } from "../../lib/toast.svelte";
  import Icon from "../Icon.svelte";
  import MemoryPicker from "../MemoryPicker.svelte";
  import UpgradeDialog from "../UpgradeDialog.svelte";
  import PackCard from "../PackCard.svelte";

  let { entry }: { entry: Entry } = $props();
  let upgrading = $state(false);

  let config: Config | null = $state(null);
  let memory: { total_mb: number | null; auto_mb: number } | null = $state(null);
  api.config().then((c) => (config = c));
  api.systemMemory().then((m) => (memory = m));

  // Сохраняется сразу при изменении — как общие настройки. Раньше был
  // черновик с кнопкой «Сохранить» внизу: её не замечали, и выбранная память
  // молча терялась (замечание автора 25.10.2026).
  const current = $derived<BuildSettings>({
    memory_mb: entry.settings?.memory_mb ?? null,
    jvm_args: entry.settings?.jvm_args ?? null,
    own_options: entry.settings?.own_options ?? false,
    own_servers: entry.settings?.own_servers ?? false,
  });
  // «Свои аргументы JVM»: поле видно сразу, сохраняется, когда его покинули.
  let customJvm = $state(false);
  let jvmText = $state("");
  // Только когда сохранённое и правда сменилось: список сборок обновляется в
  // фоне, и недописанный текст пропадал бы.
  let savedJvm: string | null | undefined = undefined;
  $effect(() => {
    if (current.jvm_args === savedJvm) return;
    savedJvm = current.jvm_args;
    customJvm = savedJvm !== null;
    jvmText = savedJvm ?? "";
  });
  // Ушли со вкладки клавишами «назад» — поле не успело сказать, что изменилось.
  onDestroy(() => {
    if (customJvm) saveJvm();
  });

  // Загрузчик меняется отдельной кнопкой: это не мелкая настройка.
  let loader: Loader = $state("vanilla");
  let loaderVersion: string | null = $state(null);
  $effect(() => {
    loader = entry.loader;
    loaderVersion = entry.loader_version ?? null;
  });
  // Номера версий у загрузчиков совпадают (есть и Fabric 0.20.1, и Quilt
  // 0.20.1): с новым загрузчиком версия выбирается заново.
  function pickLoader(l: Loader) {
    if (l === loader) return;
    loader = l;
    loaderVersion = l === entry.loader ? (entry.loader_version ?? null) : null;
  }
  const loaderChanged = $derived(
    loader !== entry.loader || (loader !== "vanilla" && loaderVersion !== (entry.loader_version ?? null)),
  );

  // Что будет с модами после смены загрузчика.
  const loaderNote = $derived.by(() => {
    const [from, to] = [entry.loader, loader];
    if (from === to || from === "vanilla") return "Новый загрузчик скачается и поставится при следующем запуске.";
    if (to === "vanilla") return "Без загрузчика моды не загрузятся, но файлы останутся в сборке.";
    if (from === "fabric" && to === "quilt") {
      return "Quilt загрузит и моды Fabric, менять их не нужно. Сам он поставится при следующем запуске.";
    }
    if (from === "quilt" && to === "fabric") {
      return "Моды Fabric останутся рабочими, а сделанные только для Quilt придётся заменить. Миры и настройки останутся.";
    }
    return `Моды для ${loaderTitle(from)} с ${loaderTitle(to)} не работают — их придётся заменить. Миры и настройки останутся.`;
  });

  async function saveLoader() {
    const choice = { loader, version: loader === "vanilla" ? null : loaderVersion };
    const ok = await attempt("Загрузчик", () => api.update(entry.id, { loader: choice }).then(() => true));
    if (ok) {
      toast(`Загрузчик: ${loaderLabel({ loader: choice.loader, loader_version: choice.version })}. Поставится при запуске.`);
      refresh();
    }
  }

  const inheritMemory = $derived.by(() => {
    if (!config || !memory) return "Как в общих настройках";
    const mb = config.game.memory_mb ?? memory.auto_mb;
    return `Как в общих настройках — ${mb} МБ${config.game.memory_mb === null ? " (авто)" : ""}`;
  });

  // «Проверить файлы»: полная сверка хешей, повреждённое скачивается заново.
  let verifying = $state(false);
  const busy = $derived(play.status.phase !== "idle");
  async function verify() {
    verifying = true;
    try {
      const r = await api.verify(entry.id);
      const parts = [];
      if (r.fixed > 0) parts.push(`скачано заново файлов: ${r.fixed}`);
      if (r.mods_changed > 0) parts.push(`модов не совпадает с каталогом: ${r.mods_changed}`);
      if (parts.length === 0) toast("Файлы проверены — всё в порядке");
      else toast(`Файлы проверены: ${parts.join(", ")}`);
      if (r.mods_changed > 0) openBuild(entry.id, "mods");
    } catch (e) {
      toast(`Проверка файлов: ${e}`, { error: true });
    } finally {
      verifying = false;
    }
  }

  async function saveSettings(patch: Partial<BuildSettings>, note: string | null = null) {
    const next = { ...current, ...patch };
    const ok = await attempt("Настройки сборки", () => api.update(entry.id, { settings: next }).then(() => true));
    if (ok) {
      if (note) toast(note);
      refresh();
    }
  }

  function memoryNote(mb: number | null): string {
    const gb = (v: number) => `${(v / 1024).toLocaleString("ru-RU", { maximumFractionDigits: 1 })} ГБ`;
    return mb === null
      ? "Память — как в общих настройках, со следующего запуска"
      : `Память для «${entry.name}»: ${gb(mb)} — со следующего запуска`;
  }

  function saveJvm() {
    const text = jvmText.trim();
    if (text !== (current.jvm_args ?? "")) saveSettings({ jvm_args: text || null }, "Аргументы JVM сохранены");
  }
</script>

{#if !entry.quick}
  {#key entry.id}<PackCard {entry} />{/key}
  <div class="card block">
    <h3>Версия игры: {entry.version}</h3>
    <p class="muted small">
      Перевод на другую версию создаёт новую сборку: лаунчер подберёт версии модов под неё, моды без такой версии
      выключит, а миры скопирует по вашему выбору. Эта сборка останется как есть.
    </p>
    <div>
      <button class="btn" onclick={() => (upgrading = true)}><Icon name="refresh" size={18} />Перевести на другую версию…</button>
    </div>
  </div>

  <div class="card block">
    <h3>Загрузчик модов</h3>
    <div class="chips" role="radiogroup" aria-label="Загрузчик модов">
      {#each LOADERS as l (l.id)}
        <button class="chip" role="radio" aria-checked={loader === l.id} class:on={loader === l.id} onclick={() => pickLoader(l.id)}>
          {l.id === "vanilla" ? "Ванилла" : l.title}
        </button>
      {/each}
    </div>
    {#if loader !== "vanilla"}
      <LoaderVersion {loader} game={entry.version} bind:value={loaderVersion} />
    {/if}
    {#if loaderChanged}
      <p class="muted small">
        {loaderNote}
      </p>
      <div>
        <button class="btn btn-primary" disabled={loader !== "vanilla" && !loaderVersion} onclick={saveLoader}>
          Сменить загрузчик
        </button>
      </div>
    {/if}
  </div>
{/if}

<div class="card block">
  <h3>Общее для всех сборок</h3>
  <label class="opt">
    <input type="checkbox" checked={!current.own_options} onchange={(e) => saveSettings({ own_options: !e.currentTarget.checked })} />
    Общие настройки игры
  </label>
  <p class="muted small">
    FOV, чувствительность, звук, клавиши и прочее — одни на все сборки.
    <button class="link" onclick={() => openSettings("profile")}>Открыть настройки игры</button>
  </p>
  <label class="opt">
    <input type="checkbox" checked={!current.own_servers} onchange={(e) => saveSettings({ own_servers: !e.currentTarget.checked })} />
    Общий список серверов
  </label>
  <p class="muted small">Добавили сервер в одной сборке — он появится во всех.</p>
</div>

<div class="card block">
  <h3>Память для игры</h3>
  <MemoryPicker
    value={current.memory_mb}
    inherit={inheritMemory}
    total={memory?.total_mb ?? null}
    onchange={(v) => saveSettings({ memory_mb: v }, memoryNote(v))}
  />
</div>

<div class="card block">
  <h3>Аргументы JVM</h3>
  <label class="opt">
    <input
      type="radio"
      checked={!customJvm}
      onchange={() => {
        customJvm = false;
        if (current.jvm_args !== null) saveSettings({ jvm_args: null }, "Аргументы JVM — как в общих настройках");
      }}
    />
    Как в общих настройках{config?.game.jvm_args ? `: ${config.game.jvm_args}` : " (нет)"}
  </label>
  <label class="opt">
    <input type="radio" checked={customJvm} onchange={() => (customJvm = true)} />
    Свои
  </label>
  {#if customJvm}
    <input
      class="input mono"
      bind:value={jvmText}
      placeholder="-XX:+UseG1GC"
      spellcheck="false"
      onchange={saveJvm}
      onkeydown={(e) => e.key === "Enter" && e.currentTarget.blur()}
    />
    <p class="muted small">Через пробел. Неверный аргумент не даст игре запуститься — тогда верните «Как в общих».</p>
  {/if}
</div>


<div class="card block verify">
  <h3>Проверить файлы</h3>
  <p class="muted small">
    Хеш каждого файла игры, библиотек, Java и модов пересчитывается заново; повреждённые скачиваются снова.
    Помогает, если игра падает непонятно почему, а обычная проверка перед запуском ничего не находит.
    Может занять минуту-две.
  </p>
  <div>
    <button class="btn" disabled={busy || verifying} onclick={verify}>
      {verifying ? (busyLabel(entry.id) ?? "Проверка файлов…") : "Проверить файлы"}
    </button>
  </div>
</div>

{#if upgrading}
  <UpgradeDialog {entry} onclose={() => (upgrading = false)} />
{/if}

<style>
  .block {
    display: flex;
    flex-direction: column;
    gap: var(--s3);
    padding: var(--s5);
    margin-bottom: var(--s4);
    max-width: 720px;
  }
  .verify {
    margin-top: var(--s6);
  }
  h3 {
    margin: 0;
    font-size: var(--fs-16);
  }
  .opt {
    display: flex;
    align-items: center;
    gap: var(--s2);
    cursor: pointer;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
  }
  .link {
    padding: 0;
    border: 0;
    background: none;
    color: var(--text);
    text-decoration: underline;
    cursor: pointer;
  }
  .mono {
    font-family: ui-monospace, Consolas, monospace;
  }
  p {
    margin: 0;
  }
</style>
