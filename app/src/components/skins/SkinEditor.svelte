<script lang="ts">
  // Редактор скина (раздел 5.9 ТЗ): рисовать можно на развёртке и прямо на
  // 3D-модели, результат виден сразу. Готовый скин ложится в библиотеку
  // новым; тот, с которого начали, не меняется, пока об этом не попросят.
  import { api, type Skin } from "../../lib/api";
  import { forget } from "../../lib/skinrender";
  import type { PartId, Skin3D } from "../../lib/skin3d";
  import {
    SIZE,
    PART_TITLES,
    clean,
    colors,
    dab,
    describe,
    fill,
    get,
    layout,
    line,
    shade,
    toBase64,
    toHex,
    toRgba,
    type Point,
    type Stroke,
  } from "../../lib/skinedit";
  import {
    close,
    commit,
    current,
    dropDraft,
    editor,
    forgetStep,
    painted,
    redoStep,
    remember,
    rename,
    saved,
    setArms,
    undoStep,
  } from "../../lib/skineditor.svelte";
  import { loadSkins, skins } from "../../lib/skins.svelte";
  import { attempt, toast } from "../../lib/toast.svelte";
  import Icon from "../Icon.svelte";
  import Modal from "../Modal.svelte";
  import SkinViewer3D, { type Pose } from "../SkinViewer3D.svelte";

  type Tool = "pencil" | "eraser" | "fill" | "pipette" | "lighter" | "darker";
  // Значки Lucide (ISC), которых нет в общем наборе лаунчера.
  const TOOLS: { id: Tool; key: string; title: string; icon: string }[] = [
    { id: "pencil", key: "B", title: "Карандаш", icon: '<path d="M21.17 6.81a1 1 0 0 0-3.98-3.98L3.84 16.17a2 2 0 0 0-.5.83l-1.32 4.35a.5.5 0 0 0 .62.62l4.35-1.32a2 2 0 0 0 .83-.5z"/><path d="m15 5 4 4"/>' },
    { id: "eraser", key: "E", title: "Ластик (внешний слой)", icon: '<path d="m7 21-4.3-4.3a2.4 2.4 0 0 1 0-3.4l9.6-9.6a2.4 2.4 0 0 1 3.4 0l5.6 5.6a2.4 2.4 0 0 1 0 3.4L13 21"/><path d="M22 21H7"/><path d="m5 11 9 9"/>' },
    { id: "fill", key: "G", title: "Заливка", icon: '<path d="m19 11-8-8-8.6 8.6a2 2 0 0 0 0 2.8l5.2 5.2c.8.8 2 .8 2.8 0z"/><path d="m5 2 5 5"/><path d="M2 13h15"/><path d="M22 20a2 2 0 1 1-4 0c0-1.6 1.7-2.4 2-4 .3 1.6 2 2.4 2 4Z"/>' },
    { id: "pipette", key: "I", title: "Пипетка (или Alt)", icon: '<path d="m2 22 1-1h3l9-9"/><path d="M3 21v-3l9-9"/><path d="m15 6 3.4-3.4a2.1 2.1 0 1 1 3 3L18 9l.4.4a2.1 2.1 0 1 1-3 3l-3.8-3.8a2.1 2.1 0 1 1 3-3z"/>' },
    { id: "lighter", key: "L", title: "Светлее", icon: '<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M6.3 17.7l-1.4 1.4M19.1 4.9l-1.4 1.4"/>' },
    { id: "darker", key: "D", title: "Темнее", icon: '<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/>' },
  ];
  const UNDO = '<path d="M9 14 4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11"/>';
  const REDO = '<path d="m15 14 5-5-5-5"/><path d="M20 9H9.5a5.5 5.5 0 0 0 0 11H13"/>';
  // Кожа, волосы, ткань и основные цвета — с чего обычно начинают.
  const SWATCHES = [
    "#f2d3b3", "#d9a77f", "#a8705a", "#6b4430", "#2a1c14", "#5a3d2b", "#c98f3c", "#e8d27a",
    "#ffffff", "#c9c9ce", "#8a8a92", "#4a4a52", "#1b1b1f", "#c0392b", "#e67e22", "#f1c40f",
    "#27ae60", "#1e6f4c", "#16a5a5", "#4f7fb5", "#2c3e8f", "#8e44ad", "#d4619b", "#7a1f3d",
  ];
  const PARTS = Object.entries(PART_TITLES) as [PartId, string][];

  let tool = $state<Tool>("pencil");
  let color = $state("#4f7fb5");
  let size = $state(1);
  let symmetric = $state(false);
  let outer = $state(false);
  let hideOuter = $state(false);
  let hidden = $state<PartId[]>([]);
  let moving = $state(false);
  let hover = $state<Point | null>(null);
  let saving = $state(false);
  let leaving = $state(false);
  let view = $state<Skin3D | null>(null);
  let flat = $state<HTMLCanvasElement>();

  const session = $derived(current());
  const slim = $derived(session?.slim ?? false);
  const map = $derived(layout(slim));
  const pose = $derived<Pose>(moving ? "walk" : "still");
  // Картинка правится на месте, поэтому 3D получает свежую копию.
  const image = $derived.by(() => {
    void editor.rev;
    return session ? new ImageData(new Uint8ClampedArray(session.image.data), SIZE, SIZE) : null;
  });
  const own = $derived(image ? colors(image, slim) : []);
  const place = $derived(hover ? describe(map, ...hover) : "");
  const base = $derived(session?.from ? (skins.list.find((s) => s.id === session.from) ?? null) : null);

  $effect(() => view?.setPaint(moving ? null : paint, outer ? "outer" : "base"));
  $effect(() => view?.setHover(hover));
  $effect(() => view?.setHidden(hidden, hideOuter && !outer));

  // ── рисование ──
  let stroke: { last: Point; done: Set<number>; changed: boolean; tool: Tool } | null = null;
  let warned = false;

  function action(t: Tool): Stroke {
    switch (t) {
      case "eraser":
        return (_, isOuter) => (isOuter ? [0, 0, 0, 0] : null);
      case "lighter":
        return shade(0.12);
      case "darker":
        return shade(-0.12);
      default: {
        const c = toRgba(color);
        return () => c;
      }
    }
  }

  function begin(at: Point, picking: boolean) {
    if (!session) return;
    const used = picking ? "pipette" : tool;
    if (used === "pipette") {
      const c = get(session.image, ...at);
      if (c[3] > 0) color = toHex(c);
      stroke = { last: at, done: new Set(), changed: false, tool: used };
      return;
    }
    if (used === "eraser" && !map.faces[map.owner[at[1] * SIZE + at[0]]]?.outer && !warned) {
      warned = true;
      toast("Ластик работает на внешнем слое: основной в игре прозрачным не бывает");
    }
    remember();
    stroke = { last: at, done: new Set(), changed: false, tool: used };
    if (used === "fill") stroke.changed = fill(session.image, map, at, symmetric, action(used));
    else stroke.changed = dab(session.image, map, at, size, symmetric, action(used), stroke.done);
    if (stroke.changed) painted();
  }

  function extend(at: Point | null) {
    if (!session || !stroke || !at) return;
    if (stroke.tool === "pipette") {
      const c = get(session.image, ...at);
      if (c[3] > 0) color = toHex(c);
      return;
    }
    if (stroke.tool === "fill" || at.join() === stroke.last.join()) return;
    // На модели соседние точки бывают на разных гранях: прямая между ними
    // по развёртке прошла бы по чужим местам.
    const same = map.owner[at[1] * SIZE + at[0]] === map.owner[stroke.last[1] * SIZE + stroke.last[0]];
    let changed = false;
    for (const p of same ? line(stroke.last, at) : [at])
      changed = dab(session.image, map, p, size, symmetric, action(stroke.tool), stroke.done) || changed;
    stroke.last = at;
    stroke.changed ||= changed;
    if (changed) painted();
  }

  function end() {
    if (!stroke) return;
    const s = stroke;
    stroke = null;
    if (s.tool === "pipette") {
      if (tool === "pipette") tool = "pencil";
      return;
    }
    if (s.changed) commit();
    else forgetStep();
  }

  let alt = $state(false);
  function paint(at: Point | null, phase: "start" | "move" | "end" | "hover") {
    if (phase !== "end") hover = at;
    if (phase === "start" && at) begin(at, alt);
    else if (phase === "move") extend(at);
    else if (phase === "end") end();
  }

  // ── развёртка ──
  function at(e: PointerEvent): Point | null {
    if (!flat) return null;
    const r = flat.getBoundingClientRect();
    const x = Math.floor(((e.clientX - r.left) / r.width) * SIZE);
    const y = Math.floor(((e.clientY - r.top) / r.height) * SIZE);
    return x >= 0 && y >= 0 && x < SIZE && y < SIZE && map.owner[y * SIZE + x] >= 0 ? [x, y] : null;
  }
  function down(e: PointerEvent) {
    const p = at(e);
    if (!p || e.button !== 0) return;
    flat?.setPointerCapture(e.pointerId);
    begin(p, alt);
  }
  function move(e: PointerEvent) {
    hover = at(e);
    if (stroke) extend(hover);
  }

  let side = $state(448);
  const buffer = document.createElement("canvas");
  buffer.width = buffer.height = SIZE;
  $effect(() => {
    if (!image || !flat) return;
    const k = Math.max(1, Math.round((side * (window.devicePixelRatio || 1)) / SIZE));
    if (flat.width !== SIZE * k) flat.width = flat.height = SIZE * k;
    const ctx = flat.getContext("2d")!;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, flat.width, flat.height);
    // Шахматка — там, где внешний слой прозрачный; не на модели — пусто.
    map.faces.forEach((f) => {
      const [u, v, w, h] = f.uv;
      for (let y = 0; y < h; y++)
        for (let x = 0; x < w; x++) {
          ctx.fillStyle = (u + x + v + y) % 2 ? "#3a3a40" : "#2c2c31";
          ctx.fillRect((u + x) * k, (v + y) * k, k, k);
        }
    });
    buffer.getContext("2d")!.putImageData(image, 0, 0);
    ctx.imageSmoothingEnabled = false;
    ctx.drawImage(buffer, 0, 0, SIZE * k, SIZE * k);
    if (k >= 6) {
      ctx.fillStyle = "rgb(128 128 128 / 0.22)";
      map.faces.forEach((f) => {
        const [u, v, w, h] = f.uv;
        for (let x = 1; x < w; x++) ctx.fillRect((u + x) * k, v * k, 1, h * k);
        for (let y = 1; y < h; y++) ctx.fillRect(u * k, (v + y) * k, w * k, 1);
      });
    }
    ctx.lineWidth = 1;
    map.faces.forEach((f) => {
      const [u, v, w, h] = f.uv;
      ctx.strokeStyle = f.outer ? "#7f8cff" : "#8a8a92";
      ctx.strokeRect(u * k + 0.5, v * k + 0.5, w * k - 1, h * k - 1);
    });
    const mark = (x: number, y: number) => {
      ctx.lineWidth = 3;
      ctx.strokeStyle = "#000";
      ctx.strokeRect(x * k + 1, y * k + 1, k - 2, k - 2);
      ctx.lineWidth = 1;
      ctx.strokeStyle = "#fff";
      ctx.strokeRect(x * k + 1, y * k + 1, k - 2, k - 2);
    };
    if (hover) {
      mark(...hover);
      const m = map.mirror[hover[1] * SIZE + hover[0]];
      if (symmetric && m >= 0) mark(m % SIZE, Math.floor(m / SIZE));
    }
  });

  // ── клавиши ──
  function key(e: KeyboardEvent) {
    alt = e.altKey;
    if (e.key === "Alt") e.preventDefault();
    const typing = e.target instanceof HTMLInputElement && e.target.type === "text";
    if (typing || leaving) return;
    if (e.ctrlKey) {
      if (e.code === "KeyZ") e.shiftKey ? redoStep() : undoStep();
      else if (e.code === "KeyY") redoStep();
      else if (e.code === "KeyS") save(false);
      else return;
      return e.preventDefault();
    }
    if (e.altKey) return;
    const t = TOOLS.find((x) => e.code === `Key${x.key}`);
    if (t) tool = t.id;
    else if (e.code === "KeyM") symmetric = !symmetric;
    else if (e.code === "KeyX") outer = !outer;
  }

  // ── сохранение ──
  async function save(over: boolean) {
    if (!session || saving) return;
    const { name, image: img } = session;
    const isSlim = session.slim;
    saving = true;
    const done: Skin | null | undefined = await attempt("Скин", () =>
      api.skinDraw(over ? session!.from : null, name, isSlim, toBase64(clean(img, isSlim).data)),
    );
    saving = false;
    if (!done) return;
    saved(done.id);
    forget(done.id);
    await loadSkins();
    skins.selected = { kind: "lib", skin: done };
    skins.version++;
    toast(over ? `«${done.name}» обновлён` : `«${done.name}» — в библиотеке скинов`);
  }

  function leave() {
    if (session?.dirty) leaving = true;
    else close();
  }

  const toggle = (p: PartId) => (hidden = hidden.includes(p) ? hidden.filter((x) => x !== p) : [...hidden, p]);
</script>

<svelte:window onkeydown={key} onkeyup={(e) => (alt = e.altKey)} onblur={() => (alt = false)} />

{#if session}
  <div class="editor">
    <header>
      <button class="btn btn-quiet" onclick={leave}><Icon name="arrow-left" size={18} />Скины</button>
      <input
        class="input name"
        type="text"
        value={session.name}
        maxlength="64"
        aria-label="Название скина"
        oninput={(e) => rename(e.currentTarget.value)}
      />
      <button class="btn icon" title="Отменить (Ctrl+Z)" aria-label="Отменить" disabled={!editor.canUndo} onclick={undoStep}>
        <svg class="i" viewBox="0 0 24 24" width="18" height="18" aria-hidden="true">{@html UNDO}</svg>
      </button>
      <button class="btn icon" title="Повторить (Ctrl+Y)" aria-label="Повторить" disabled={!editor.canRedo} onclick={redoStep}>
        <svg class="i" viewBox="0 0 24 24" width="18" height="18" aria-hidden="true">{@html REDO}</svg>
      </button>
      {#if base}
        <button class="btn" disabled={saving || !session.dirty} title="Заменить «{base.name}» этим рисунком" onclick={() => save(true)}>
          Заменить прежний
        </button>
      {/if}
      <button class="btn btn-primary" disabled={saving} title="Ctrl+S" onclick={() => save(false)}>
        <Icon name="check" size={18} />{base ? "Сохранить как новый" : "Сохранить"}
      </button>
    </header>

    <div class="work">
      <aside class="card tools">
        <div class="set" role="radiogroup" aria-label="Инструмент">
          {#each TOOLS as t (t.id)}
            <button
              class="tool"
              class:on={tool === t.id}
              role="radio"
              aria-checked={tool === t.id}
              aria-label={t.title}
              title="{t.title} — {t.key}"
              onclick={() => (tool = t.id)}
            >
              <svg class="i" viewBox="0 0 24 24" width="20" height="20" aria-hidden="true">{@html t.icon}</svg>
            </button>
          {/each}
        </div>

        <div class="line">
          <span class="small muted">Кисть</span>
          <div class="seg" role="radiogroup" aria-label="Размер кисти">
            {#each [1, 2, 3] as n (n)}
              <button class="chip" class:on={size === n} role="radio" aria-checked={size === n} onclick={() => (size = n)}>{n}</button>
            {/each}
          </div>
        </div>
        <label class="opt" title="Рисовать сразу на обеих сторонах — M">
          <input type="checkbox" bind:checked={symmetric} />Зеркально
        </label>

        <div class="colour">
          <input type="color" bind:value={color} aria-label="Цвет" title="Любой цвет" />
          <code>{color}</code>
        </div>
        <div class="swatches" aria-label="Готовые цвета">
          {#each SWATCHES as c (c)}
            <button class:on={color === c} style:background={c} aria-label="Цвет {c}" title={c} onclick={() => (color = c)}></button>
          {/each}
        </div>
        {#if own.length}
          <span class="small muted">Из этого скина</span>
          <div class="swatches">
            {#each own as c (c)}
              <button class:on={color === c} style:background={c} aria-label="Цвет {c}" title={c} onclick={() => (color = c)}></button>
            {/each}
          </div>
        {/if}
      </aside>

      <section class="flat" bind:clientWidth={side}>
        <canvas
          bind:this={flat}
          aria-label="Развёртка скина"
          onpointerdown={down}
          onpointermove={move}
          onpointerup={end}
          onpointercancel={end}
          onpointerleave={() => !stroke && (hover = null)}
        ></canvas>
        <p class="small muted place">{place || "Серым обведён основной слой, синим — внешний: волосы, куртка, рукава"}</p>
      </section>

      <section class="card model">
        <div class="seg" role="radiogroup" aria-label="Слой на модели">
          <button class="chip" class:on={!outer} role="radio" aria-checked={!outer} title="Сменить слой — X" onclick={() => (outer = false)}>Основной</button>
          <button class="chip" class:on={outer} role="radio" aria-checked={outer} title="Сменить слой — X" onclick={() => (outer = true)}>Внешний</button>
        </div>
        <SkinViewer3D skin={image} {slim} {pose} width={250} height={320} bind:view />
        <p class="small muted hint">
          {moving ? "Остановите фигуру, чтобы рисовать на ней" : "Рисуйте прямо на модели. Повернуть — мимо фигуры или правой кнопкой"}
        </p>
        <div class="seg">
          <button class="btn btn-sm" onclick={() => view?.turn(0.45)}>Лицо</button>
          <button class="btn btn-sm" onclick={() => view?.turn(Math.PI + 0.45)}>Спина</button>
          <button class="btn btn-sm" class:btn-primary={moving} onclick={() => (moving = !moving)}>
            <Icon name={moving ? "stop" : "play"} size={16} />{moving ? "Стоп" : "Пройтись"}
          </button>
        </div>
        <label class="opt">
          <input type="checkbox" checked={slim} onchange={(e) => setArms(e.currentTarget.checked)} />Тонкие руки
        </label>
        <label class="opt" class:off={outer}>
          <input type="checkbox" bind:checked={hideOuter} disabled={outer} />Спрятать внешний слой
        </label>
        <details>
          <summary class="small">Спрятать части тела</summary>
          <div class="parts">
            {#each PARTS as [id, title] (id)}
              <button class="chip" class:on={hidden.includes(id)} aria-pressed={hidden.includes(id)} onclick={() => toggle(id)}>{title}</button>
            {/each}
          </div>
        </details>
      </section>
    </div>
  </div>
{/if}

{#if leaving}
  <Modal title="Рисунок не сохранён" width={500} onclose={() => (leaving = false)}>
    <p class="ask">Если выйти, черновик останется: к нему можно вернуться кнопкой «Продолжить рисунок» в «Моих скинах».</p>
    {#snippet footer()}
      <button class="btn stay" onclick={() => (leaving = false)}>Рисовать дальше</button>
      <button
        class="btn btn-quiet drop"
        onclick={() => {
          dropDraft();
          leaving = false;
          close();
        }}>Удалить рисунок</button
      >
      <button
        class="btn btn-primary"
        onclick={() => {
          leaving = false;
          close();
        }}>Выйти</button
      >
    {/snippet}
  </Modal>
{/if}

<style>
  .editor {
    display: flex;
    flex-direction: column;
    gap: var(--s4);
  }
  header {
    display: flex;
    align-items: center;
    gap: var(--s2);
  }
  .name {
    flex: 1;
    min-width: 0;
  }
  .icon {
    padding: 0 var(--s3);
  }
  .work {
    display: grid;
    /* Развёртка квадратная: шире, чем есть высоты, — низ ушёл бы за край окна. */
    grid-template-columns: 184px minmax(320px, min(620px, 100vh - 210px)) 282px;
    justify-content: center;
    align-items: start;
    gap: var(--s4);
  }
  .tools,
  .model {
    display: flex;
    flex-direction: column;
    gap: var(--s3);
    padding: var(--s3);
  }
  .model {
    align-items: center;
  }
  .set {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: var(--s1);
  }
  .tool {
    display: grid;
    place-items: center;
    height: 44px;
    border: 1px solid var(--border);
    border-radius: var(--r);
    background: var(--bg);
    color: var(--text);
    cursor: pointer;
  }
  .tool:hover {
    border-color: var(--border-strong);
  }
  .tool.on {
    border-color: var(--accent);
    background: var(--accent);
    color: var(--on-accent);
  }
  .line,
  .seg,
  .colour,
  .opt {
    display: flex;
    align-items: center;
    gap: var(--s2);
  }
  .line {
    justify-content: space-between;
  }
  .opt {
    align-self: stretch;
    font-size: var(--fs-14);
    cursor: pointer;
  }
  .opt.off {
    opacity: 0.5;
  }
  .colour input {
    width: 56px;
    height: 36px;
    padding: 2px;
    border: 1px solid var(--border-strong);
    border-radius: var(--r-sm);
    background: var(--bg);
    cursor: pointer;
  }
  code {
    font-family: Consolas, monospace;
    font-size: var(--fs-14);
  }
  .swatches {
    display: grid;
    grid-template-columns: repeat(8, 1fr);
    gap: 3px;
  }
  .swatches button {
    aspect-ratio: 1;
    padding: 0;
    border: 1px solid var(--border-strong);
    border-radius: 3px;
    cursor: pointer;
  }
  .swatches button.on {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .flat {
    min-width: 0;
  }
  .flat canvas {
    display: block;
    width: 100%;
    aspect-ratio: 1;
    border: 1px solid var(--border);
    border-radius: var(--r);
    background: var(--bg);
    image-rendering: pixelated;
    cursor: crosshair;
    touch-action: none;
  }
  .place,
  .hint {
    margin: var(--s2) 0 0;
    text-align: center;
  }
  .hint {
    margin: 0;
  }
  details {
    align-self: stretch;
  }
  summary {
    cursor: pointer;
  }
  .parts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1);
    margin-top: var(--s2);
  }
  .ask {
    margin: 0;
  }
  .stay {
    margin-right: auto;
  }
  .drop {
    color: var(--danger);
  }
</style>
