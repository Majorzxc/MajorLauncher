<script lang="ts">
  // «Настройки → Место на диске» (замечание автора 23.12.2026): на что ушло
  // место, что можно удалить без потерь и какие сборки самые большие. Общие
  // моды на диске лежат один раз — и считаются один раз.
  import { api, type Cleanup, type Space, type SpaceKind } from "../../lib/api";
  import { plural, size } from "../../lib/format";
  import { openBuild, openSettings } from "../../lib/nav.svelte";
  import { attempt, toast } from "../../lib/toast.svelte";
  import Icon from "../Icon.svelte";
  import Modal from "../Modal.svelte";

  let space = $state<Space | null>(null);
  let error = $state("");
  let counting = $state(false);
  let asking = $state<Cleanup | null>(null);
  let cleaning = $state(false);
  let all = $state(false);

  const KINDS: Record<SpaceKind, [title: string, hint: string]> = {
    worlds: ["Миры", "Сохранения и их копии во всех сборках"],
    mods: ["Моды, ресурспаки, шейдеры", "Одинаковые файлы в разных сборках лежат на диске один раз"],
    builds: ["Остальное в сборках", "Настройки модов, карты, скриншоты, логи"],
    game: ["Файлы игры", "Версии Minecraft, библиотеки, звуки — общие для всех сборок"],
    java: ["Java", "Своя для каждой эпохи Minecraft, общая для сборок"],
    snapshots: ["Снапшоты", "Только то, чего уже нет в самих сборках"],
    archive: ["Архив", "Сборки, упакованные в архив"],
    trash: ["Корзина", "Удалённые сборки, их ещё можно вернуть"],
    cache: ["Кэш", "Списки, картинки и проверенные хеши: ускоряют лаунчер"],
    other: ["Прочее", "Настройки, статистика и ваши файлы в папке данных"],
  };
  const CLEAN: Record<Cleanup["what"], { title: string; text: string; button: string; warn?: string }> = {
    trash: {
      title: "Сборки в корзине",
      text: "Удалённые сборки пропадут насовсем.",
      button: "Удалить навсегда",
      warn: "Вместе со сборками удалятся их миры. Вернуть их будет нельзя.",
    },
    mods: {
      title: "Ненужные моды",
      text: "Моды из каталога, которых нет ни в одной сборке, в том числе в архиве и корзине. Их можно скачать снова.",
      button: "Удалить моды",
    },
    snapshots: {
      title: "Старые снапшоты",
      text: "Останутся последний снапшот каждой сборки и все сделанные вами.",
      button: "Удалить снапшоты",
      warn: "Откатиться к этим старым состояниям больше не получится.",
    },
    game: {
      title: "Ненужные версии игры",
      text: "Версии Minecraft, загрузчики, звуки и Java, которых не требует ни одна сборка. Понадобятся — скачаются сами.",
      button: "Удалить версии",
    },
    cache: {
      title: "Временные файлы",
      text: "Картинки и скачанные файлы сборок. Лаунчер сделает их заново.",
      button: "Удалить",
    },
  };
  const FOLDERS: Record<string, string> = {
    "": "Файлы в папке сборки",
    saves: "Миры",
    backups: "Копии миров",
    mods: "Моды",
    resourcepacks: "Ресурспаки",
    texturepacks: "Наборы текстур",
    shaderpacks: "Шейдеры",
    config: "Настройки модов",
    logs: "Логи",
    "crash-reports": "Отчёты о вылетах",
    screenshots: "Скриншоты",
  };
  const SHOWN = 8;

  const biggest = $derived(Math.max(1, ...(space?.parts.map((p) => p.size) ?? [])));
  const canFree = $derived(space?.cleanup.reduce((sum, c) => sum + c.size, 0) ?? 0);
  const builds = $derived(space ? (all ? space.builds : space.builds.slice(0, SHOWN)) : []);
  const share = (n: number) => {
    const p = space?.total ? (n / space.total) * 100 : 0;
    return p < 1 ? "меньше 1%" : `${Math.round(p)}%`;
  };

  async function count() {
    counting = true;
    error = "";
    try {
      space = await api.spaceUsage();
    } catch (e) {
      error = String(e);
    }
    counting = false;
  }
  count();

  async function clean() {
    const what = asking!.what;
    cleaning = true;
    const freed = await attempt("Очистка", () => api.spaceClean(what));
    cleaning = false;
    asking = null;
    if (freed !== undefined) toast(`Освобождено ${size(freed)}`);
    count();
  }
</script>

{#if error}<p class="warn"><Icon name="error" size={18} />{error}</p>{/if}

{#if !space}
  {#if counting}<p class="muted"><span class="spin"></span>Считаю файлы. На жёстком диске это может занять минуту…</p>{/if}
{:else}
  <div class="card block">
    <div class="total">
      <span><b class="big">{size(space.total)}</b> <span class="muted">занимает лаунчер</span></span>
      {#if space.free !== null}<span class="muted">свободно на диске {size(space.free)}</span>{/if}
      <button class="btn btn-sm btn-quiet" disabled={counting} onclick={count}><Icon name="refresh" size={16} />{counting ? "Считаю…" : "Пересчитать"}</button>
    </div>
    <ul class="parts">
      {#each space.parts as p (p.kind)}
        <li title="{KINDS[p.kind][0]}: {size(p.size)}, {share(p.size)}">
          <span class="name">{KINDS[p.kind][0]}<span class="muted small">{KINDS[p.kind][1]}</span></span>
          <span class="track"><span class="fill" style:width="{Math.max(0.5, (p.size / biggest) * 100)}%"></span></span>
          <span class="num">{size(p.size)}</span>
        </li>
      {/each}
    </ul>
    <div>
      <button class="btn btn-sm" onclick={() => openSettings("data")}><Icon name="folder" size={16} />Перенести на другой диск</button>
    </div>
  </div>

  <div class="card block">
    <h2>{canFree ? `Можно освободить ${size(canFree)}` : "Удалять нечего"}</h2>
    {#if space.cleanup.length}
      <ul class="clean">
        {#each space.cleanup as c (c.what)}
          <li>
            <span class="body">
              <b>{CLEAN[c.what].title}</b>
              <span class="muted small">{c.problem ?? CLEAN[c.what].text}</span>
            </span>
            <span class="num">{c.problem ? "—" : size(c.size)}</span>
            <button class="btn btn-sm" disabled={!!c.problem || counting} onclick={() => (asking = c)}><Icon name="trash" size={16} />Удалить…</button>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="muted">Лишних файлов нет: всё, что лежит на диске, нужно вашим сборкам.</p>
    {/if}
  </div>

  {#if space.builds.length}
    <div class="card block">
      <h2>Сборки по размеру</h2>
      <p class="muted small">Общие моды посчитаны в каждой сборке, поэтому сумма здесь больше, чем на диске.</p>
      <ul class="builds">
        {#each builds as b (b.id)}
          <li>
            <details>
              <summary>
                <Icon name="chevron-right" size={16} />
                <span class="grow">{b.name}</span>
                <span class="num">{size(b.size)}</span>
              </summary>
              <ul class="inside">
                {#each b.inside.slice(0, 6) as f (f.name)}
                  <li><span class="grow">{FOLDERS[f.name] ?? f.name}</span><span class="num muted">{size(f.size)}</span></li>
                {/each}
                {#if b.inside.length > 6}
                  <li class="muted">
                    <span class="grow">Ещё {b.inside.length - 6} {plural(b.inside.length - 6, ["папка", "папки", "папок"])}</span>
                    <span class="num">{size(b.inside.slice(6).reduce((sum, f) => sum + f.size, 0))}</span>
                  </li>
                {/if}
                {#if !b.quick}
                  <li><button class="btn btn-sm" onclick={() => openBuild(b.id)}>Открыть сборку</button></li>
                {/if}
              </ul>
            </details>
          </li>
        {/each}
      </ul>
      {#if space.builds.length > SHOWN}
        <div><button class="btn btn-sm btn-quiet" onclick={() => (all = !all)}>{all ? "Показать меньше" : `Показать все · ${space.builds.length}`}</button></div>
      {/if}
    </div>
  {/if}
{/if}

{#if asking}
  {@const c = asking}
  <Modal title={CLEAN[c.what].title} width={520} closable={!cleaning} onclose={() => (asking = null)}>
    <p>{CLEAN[c.what].text} Освободится <b>{size(c.size)}</b>.</p>
    {#if CLEAN[c.what].warn}<p class="warn"><Icon name="warning" size={18} />{CLEAN[c.what].warn}</p>{/if}
    <ul class="items small">
      {#each c.items as item, i (i)}<li>{item}</li>{/each}
    </ul>
    {#snippet footer()}
      <button class="btn btn-quiet" disabled={cleaning} onclick={() => (asking = null)}>Отмена</button>
      <button class="btn btn-primary" disabled={cleaning} onclick={clean}>{cleaning ? "Удаляю…" : CLEAN[c.what].button}</button>
    {/snippet}
  </Modal>
{/if}

<style>
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .total {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: var(--s2) var(--s4);
  }
  .total button {
    margin-left: auto;
  }
  .big {
    font-size: var(--fs-24);
  }
  .parts {
    display: flex;
    flex-direction: column;
    gap: var(--s3);
  }
  .parts li {
    display: grid;
    grid-template-columns: minmax(0, 5fr) minmax(0, 4fr) 72px;
    align-items: center;
    gap: var(--s4);
  }
  .name {
    display: flex;
    flex-direction: column;
    line-height: 1.35;
  }
  .track {
    height: 10px;
  }
  .fill {
    display: block;
    height: 100%;
    border-radius: 0 4px 4px 0;
    background: var(--accent);
  }
  .num {
    flex: none;
    text-align: right;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .clean li {
    display: flex;
    align-items: center;
    gap: var(--s4);
    padding: var(--s3) 0;
    border-top: 1px solid var(--border);
  }
  .clean li:first-child {
    padding-top: 0;
    border-top: 0;
  }
  .body {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
  }
  .builds > li {
    border-top: 1px solid var(--border);
  }
  .builds > li:first-child {
    border-top: 0;
  }
  summary {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 40px;
    list-style: none;
    cursor: pointer;
  }
  summary :global(svg) {
    transition: transform var(--t-fast) var(--ease);
  }
  details[open] summary :global(svg) {
    transform: rotate(90deg);
  }
  .inside {
    padding: 0 0 var(--s3) var(--s5);
  }
  .inside li {
    display: flex;
    align-items: center;
    gap: var(--s3);
    min-height: 28px;
    font-size: var(--fs-14);
  }
  .inside .btn {
    margin-top: var(--s2);
  }
  .items {
    max-height: 220px;
    margin-top: var(--s3);
    overflow-y: auto;
    border-top: 1px solid var(--border);
  }
  .items li {
    padding: var(--s1) 0;
    overflow-wrap: anywhere;
  }
</style>
