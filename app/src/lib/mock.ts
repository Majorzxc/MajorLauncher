// Заглушки команд ядра для проверки вёрстки в браузере (только `npm run dev`).
// Параметры адреса для снимков:
//   ?mode=light&accent=%237c3aed&bg=%23202a44 — оформление
//   ?fresh — первый запуск (мастер); ?tour — подсказки разделов включены;
//   ?offer — кнопка «Пройти обучение» в шапке; ?lupdate — вышла новая версия лаунчера
//   ?missing — папка данных не найдена; ?moved — диск сменил букву
//   ?starting — игра запускается (этап и проценты)
//   ?risky — миры из более новой версии; ?crash&streak — падает подряд, откат
//   ?empty — ни одной сборки; ?offline — по умолчанию офлайн-ник

import type { Entry, Instance, TrashEntry, VersionInfo } from "./api";

const url = new URLSearchParams(location.search);
const KEY = "mock-config";
const DB = "mock-builds";
const now = () => Math.floor(Date.now() / 1000);
const DAY = 86400;

function config() {
  const saved = localStorage.getItem(KEY);
  if (saved) return JSON.parse(saved);
  return {
    data_dir: url.has("fresh") ? null : "D:\\MajorLauncherData",
    appearance: { mode: url.get("mode") ?? "system", accent: url.get("accent"), background: url.get("bg") },
    game: { on_launch: "close", memory_mb: null, jvm_args: "" },
    optimize: { hardware: true, mods: true, memory: true, gpu: true, system: true, graphics: false, fps: false, intro_seen: false },
    tutorial: {
      onboarded: !url.has("fresh"),
      enabled: url.has("tour"),
      seen: [],
      offer_until: url.has("offer") ? now() + 7 * DAY : null,
    },
  };
}

const MOCK_SERVERS: any[] = [
  { name: "Выживание с друзьями", address: "play.example.org", icon: null, textures: "accept", hidden: false, played: { seconds: 52000, last: now() - DAY, build: "vyzhivanie", build_name: "Выживание с друзьями" } },
  { name: "Hypixel", address: "mc.hypixel.net", icon: null, textures: "ask", hidden: false, played: { seconds: 4100, last: now() - 9 * DAY, build: "tehno", build_name: "Техно 1.20.1" } },
  { name: "Анархия", address: "wizards.ru-mc.ru", icon: null, textures: "ask", hidden: false, played: null },
  { name: "Сервер Киры", address: "192.168.1.71:50450", icon: null, textures: "ask", hidden: false, played: null },
  { name: "Очень длинное название сервера, которое не помещается в строку целиком", address: "nosuch.example.invalid", icon: null, textures: "deny", hidden: false, played: null },
];

function mockServersView() {
  return {
    servers: url.has("noservers") ? [] : MOCK_SERVERS.map((s, index) => ({ ...s, index })),
    lists: [{ build: "moy-server", name: "Мой сервер" }],
  };
}

/// Иконка-заглушка 64×64 с буквой — разная у разных серверов.
function mockIcon(address: string): string {
  const c = document.createElement("canvas");
  c.width = c.height = 64;
  const g = c.getContext("2d")!;
  g.fillStyle = `hsl(${(address.length * 47) % 360} 55% 40%)`;
  g.fillRect(0, 0, 64, 64);
  g.fillStyle = "#fff";
  g.font = "bold 40px sans-serif";
  g.textAlign = "center";
  g.fillText(address[0].toUpperCase(), 32, 46);
  return c.toDataURL("image/png").split(",")[1];
}

function mockProbe(address: string, token: number) {
  if (address.includes("invalid")) return { token, address, status: null, error: "адрес не найден", kind: "bad" };
  if (address.startsWith("192.")) return { token, address, status: null, error: "сервер не отвечает", kind: "offline" };
  const big = address.includes("hypixel");
  return {
    token,
    address,
    error: null,
    kind: null,
    status: {
      version: big ? "Requires MC 1.8 / 1.21" : address.includes("wizards") ? "Velocity 1.7.2-26.3" : "Paper 1.21.1",
      protocol: big ? 47 : 767,
      online: big ? 16379 : 3,
      max: big ? 200000 : 20,
      sample: big ? [] : ["Majorzxc", "Kirya", "Alex"],
      motd: big
        ? [
            { text: "                Hypixel Network ", color: "#55ff55", bold: true },
            { text: "[1.8/26.3]", color: "#ff5555" },
            { text: "\n            ", color: "#ffffff" },
            { text: "SKYBLOCK ", color: "#ffaa00", bold: true },
            { text: "GHOST VISITORS", color: "#55ffff", bold: true },
          ]
        : address.includes("wizards")
          ? [{ text: "♛ Волшебная анархия ", color: "#ff55ff" }, { text: "| v1.21.4", color: "#aaaaaa" }, { text: " ✦✦", obfuscated: true, color: "#ffff55" }]
          : [{ text: "Наш сервер для своих. ", color: "#ffaa00" }, { text: "Заходи!", color: "#000000" }],
      favicon: mockIcon(address),
      ping_ms: big ? 214 : address.includes("wizards") ? 158 : 37,
      modded: null,
      legacy: false,
    },
  };
}

const MOCK_SKINS = [
  { id: "a1", name: "Рыцарь", slim: false, source: "каталог Ely.by", page: "https://ely.by/skins/s1", added: now() - 100 },
  { id: "b2", name: "Алекс в худи", slim: true, source: "файл", added: now() - 200 },
  { id: "c3", name: "jeb_", slim: false, source: "ник jeb_ (Minecraft)", added: now() - 300 },
];

/// Скин-заглушка 64×64: цвета зависят от ключа, чтобы фигуры различались.
const cleaned = new Set<string>();
function mockSpace() {
  const G = 1024 ** 3;
  const M = 1024 ** 2;
  const cleanup = [
    { what: "trash", size: 3.1 * G, items: ["Старая сборка", "Тест Forge"], problem: null },
    { what: "mods", size: 210 * M, items: ["Sodium mc1.21.1-0.6.5-fabric", "Iris 1.8.1", "Create 6.0.4"], problem: null },
    { what: "snapshots", size: 480 * M, items: ["Выживание с друзьями: 11", "Техно: 6"], problem: null },
    { what: "game", size: 2.4 * G, items: ["Minecraft 1.19.2", "Minecraft 1.19.2 Forge 43.4.0", "Java «java-runtime-gamma»", "звуки и языки, нужные только этим версиям"], problem: null },
    { what: "cache", size: 90 * M, items: ["уменьшенные картинки скриншотов", "скачанные файлы сборок"], problem: null },
  ].filter((c) => !cleaned.has(c.what));
  const parts = [
    { kind: "worlds", size: 12.6 * G },
    { kind: "game", size: 8.2 * G },
    { kind: "mods", size: 5.9 * G },
    { kind: "trash", size: 3.1 * G },
    { kind: "builds", size: 2.7 * G },
    { kind: "java", size: 1.1 * G },
    { kind: "snapshots", size: 610 * M },
    { kind: "archive", size: 310 * M },
    { kind: "cache", size: 140 * M },
    { kind: "other", size: 2 * M },
  ].filter((p) => !cleaned.has(p.kind));
  return {
    total: parts.reduce((s, p) => s + p.size, 0),
    free: 84 * G,
    parts,
    cleanup,
    builds: Array.from({ length: 11 }, (_, i) => ({
      id: i ? `b${i}` : "vyzhivanie",
      name: ["Выживание с друзьями", "Техно", "Быстрая игра", "Очень длинное название сборки, которое не помещается в одну строку целиком"][i] ?? `Сборка ${i}`,
      quick: i === 2,
      size: (9 - i * 0.7) * G,
      inside: [
        { name: "saves", size: (6 - i * 0.5) * G },
        { name: "mods", size: 1.6 * G },
        { name: "Distant_Horizons_server_data", size: 700 * M },
        { name: "logs", size: 300 * M },
        { name: "config", size: 40 * M },
        { name: "screenshots", size: 30 * M },
        { name: "", size: 2 * M },
        { name: "schematics", size: 1 * M },
      ],
    })),
  };
}

function mockOptimize() {
  const s = (id: string, title: string, state: string, text: string, effect = "none", expect = "", on = true) => ({ id, title, state, text, effect, expect, on });
  return [
    s("hardware", "Железо", "info", "AMD FX(tm)-8300 Eight-Core Processor (8 потоков); память 16 ГБ, свободно 9 ГБ; видеокарта NVIDIA GeForce RTX 3050"),
    s("sodium", "Sodium", "planned", "рисует мир другим, более быстрым способом. Поставится вместе с Fabric API", "fps", "Главный шанс поднять FPS. Насколько — зависит от ПК: бывает много, бывает почти незаметно, если игра упирается в процессор."),
    s("ferrite-core", "FerriteCore", "planned", "хранит одинаковые данные игры один раз", "memory", "Игре нужно меньше памяти. FPS не вырастет, если памяти и так хватало."),
    s("modernfix", "ModernFix", "planned", "убирает лишнюю работу при запуске", "load", "Сборка быстрее запускается, особенно большая. На FPS почти не влияет."),
    s("entityculling", "Entity Culling", "skipped", "нет версии под 26.3 Fabric"),
    s("memory", "Память", "planned", "6 ГБ вместо 2 ГБ (162 мода, в ПК 16 ГБ)", "smooth", "Меньше рывков и вылетов из-за нехватки памяти. Средний FPS не вырастет."),
    s("gpu", "Видеокарта", "skipped", "видеокарта одна — выбирать не из чего"),
    s("system", "Система", "info", "в порядке: питание без экономии, драйвер видеокарты не старый"),
    s("graphics", "Настройки графики", "planned", "дальность 12 чанков вместо 16, детальная графика — под среднего ПК", "fps", "Самый надёжный способ поднять FPS, но картинка станет проще.", false),
  ];
}

async function mockSkinPng(key: string): Promise<ArrayBuffer> {
  const drawn = localStorage.getItem(`mock-skin-${key}`);
  if (drawn) {
    const d = new OffscreenCanvas(64, 64);
    const px = Uint8ClampedArray.from(atob(drawn), (ch) => ch.charCodeAt(0));
    d.getContext("2d")!.putImageData(new ImageData(px, 64, 64), 0, 0);
    return (await d.convertToBlob({ type: "image/png" })).arrayBuffer();
  }
  let h = 0;
  for (const c of key) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  const hue = h % 360;
  const slim = key.includes("b2") || h % 4 === 0;
  const c = new OffscreenCanvas(64, 64);
  const g = c.getContext("2d")!;
  const fill = (color: string, x: number, y: number, w: number, hh: number) => {
    g.fillStyle = color;
    g.fillRect(x, y, w, hh);
  };
  fill("#e0b088", 0, 0, 32, 16); // голова
  fill("#3a2a1a", 8, 8, 8, 2); // волосы
  fill("#3a2a1a", 8, 8, 1, 4);
  fill("#3a2a1a", 15, 8, 1, 4);
  fill("#ffffff", 9, 12, 2, 1);
  fill("#ffffff", 13, 12, 2, 1);
  fill("#2850a0", 10, 12, 1, 1);
  fill("#2850a0", 14, 12, 1, 1);
  fill(`hsl(${hue} 60% 45%)`, 16, 16, 24, 16); // тело
  fill(`hsl(${hue} 60% 45%)`, 40, 16, slim ? 14 : 16, 16); // правая рука
  fill("#e0b088", 44, 28, slim ? 3 : 4, 4); // кисть
  fill(`hsl(${hue} 60% 45%)`, 32, 48, slim ? 14 : 16, 16); // левая рука
  fill("#e0b088", 36, 60, slim ? 3 : 4, 4);
  fill(`hsl(${(hue + 180) % 360} 40% 30%)`, 0, 16, 16, 16); // ноги
  fill(`hsl(${(hue + 180) % 360} 40% 30%)`, 16, 48, 16, 16);
  fill(`hsl(${hue} 70% 60%)`, 20, 36, 8, 3); // куртка — второй слой
  const blob = await c.convertToBlob({ type: "image/png" });
  return blob.arrayBuffer();
}

function saveConfig(c: unknown) {
  localStorage.setItem(KEY, JSON.stringify(c));
}

interface Db {
  builds: (Instance & { archived?: number; cover?: string })[];
  groups: string[];
  trash: TrashEntry[];
}

function inst(id: string, name: string, version: string, extra: Partial<Instance> = {}): Instance {
  return { id, name, version, loader: "vanilla", group: null, pinned: false, created: now() - 40 * DAY, last_played: null, playtime: 0, ...extra };
}

function seed(): Db {
  if (url.has("empty")) return { builds: [], groups: [], trash: [] };
  return {
    groups: ["Серверы", "Тесты"],
    builds: [
      inst("vyzhivanie", "Выживание с друзьями", "1.21.1", { pinned: true, group: "Серверы", last_played: now() - DAY, playtime: 36 * 3600 }),
      inst("tehno", "Техно 1.20.1", "1.20.1", { last_played: now() - 3 * DAY, playtime: 120 * 3600 }),
      inst("vanilla-plus", "Ванилла+", "1.21.1", { last_played: now() - 9 * DAY, playtime: 5 * 3600 }),
      inst("moy-server", "Мой сервер", "1.21.1", { group: "Серверы", last_played: now() - 16 * DAY, playtime: 61 * 3600 }),
      inst("26-3", "26.3", "26.3", { group: "Тесты", created: now() - 2 * DAY }),
      inst("1-12-2", "1.12.2", "1.12.2", { group: "Тесты", last_played: now() - 120 * DAY, playtime: 3600 * 2 }),
      { ...inst("1-18-2", "1.18.2 с модами", "1.18.2", { playtime: 90 * 3600 }), archived: now() - 30 * DAY },
    ],
    trash: [{ trash_id: "old__1", instance: inst("old", "Старый тест", "1.20.4"), deleted_at: now() - 3 * DAY, size: 412 * 1024 * 1024 }],
  };
}

function db(): Db {
  const saved = localStorage.getItem(DB);
  return saved ? JSON.parse(saved) : seed();
}
function save(d: Db) {
  localStorage.setItem(DB, JSON.stringify(d));
}

const VERSIONS: VersionInfo[] = [
  { id: "26.4-snapshot-2", kind: "snapshot", date: "2026-09-29" },
  { id: "26.3", kind: "release", date: "2026-08-12" },
  { id: "26.2", kind: "release", date: "2026-05-20" },
  { id: "1.21.10", kind: "release", date: "2025-10-07" },
  { id: "1.21.8", kind: "release", date: "2025-07-17" },
  { id: "1.21.1", kind: "release", date: "2024-08-08" },
  { id: "1.20.1", kind: "release", date: "2023-06-12" },
  { id: "1.18.2", kind: "release", date: "2022-02-28" },
  { id: "1.12.2", kind: "release", date: "2017-09-18" },
];

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

// Моды сборки: по одному на каждый отбор вкладки «Моды».
const mod = (name: string, file: string, more: object = {}) => ({
  file,
  name,
  version: "1.2.0",
  enabled: true,
  size: 1.4e6,
  sha1: file,
  loaders: ["neoforge"],
  modrinth: { project_id: file, version_id: "v", title: name, version_number: "1.2.0", icon_url: null } as object | null,
  trusted: false,
  pinned: false,
  update: null as object | null,
  malware: null,
  suspect: [],
  ...more,
});
const MODS = [
  mod("Sodium", "sodium-neoforge-0.9.2.jar", { update: { version_id: "n", version_number: "0.9.3" } }),
  mod("Snow! Real Magic!", "SnowRealMagic-26.1.6.jar"),
  mod("Serene Seasons", "SereneSeasons-26.1.2.jar.disabled", { enabled: false }),
  mod("Biomes O' Plenty", "BiomesOPlenty-26.1.2.jar"),
  mod("Мой мод", "my-mod.jar", { modrinth: null, trusted: true }),
  ...Array.from({ length: 14 }, (_, i) => mod(`Мод для прокрутки ${i + 1}`, `filler-${i + 1}.jar`)),
];
const MOD_ISSUES = [
  { level: "block", text: "Для «Biomes O' Plenty» нужен мод «terrablender» — его нет в сборке.", file: "BiomesOPlenty-26.1.2.jar", action: { kind: "search", query: "terrablender" } },
  { level: "tip", text: "Есть обновление «Sodium»: 0.9.2 → 0.9.3.", file: "sodium-neoforge-0.9.2.jar", action: { kind: "update", version_id: "n", file: "sodium-neoforge-0.9.2.jar" } },
];
const pack = (folder: string, name: string, more: object = {}) => ({
  folder,
  entry: { file: name, name, size: 12e6, modified: now() - DAY, enabled: true, is_dir: false, ...more },
});
const PACKS = [
  pack("resourcepacks", "Faithful 32x.zip"),
  pack("resourcepacks", "Fresh Animations.zip"),
  pack("resourcepacks", "Мой пак", { is_dir: true, size: 0 }),
  pack("shaderpacks", "ComplementaryReimagined.zip"),
];
const LIB_MODS = () =>
  MODS.slice(0, 5).map((m, i) => ({
    key: `lib:${m.file}`,
    file: m.file,
    title: m.name,
    version: m.version,
    size: m.size,
    in_library: true,
    source: m.modrinth ? { project_id: "p", version_id: "v", title: m.name, version_number: m.version } : null,
    icon_url: null,
    loaders: m.loaders,
    builds: i === 0 ? [{ build: "vyzhivanie", name: "Выживание с друзьями", enabled: true }] : [],
    stored: i === 1 ? [{ name: "Старая сборка", place: "archive" }] : i === 2 ? [{ name: "Удалённая", place: "trash" }] : [],
    idle_since: i > 2 ? now() - 12 * DAY : null,
  }));
export async function mock<T>(cmd: string, a: Record<string, any> = {}): Promise<T> {
  const d = db();
  const find = (id: string) => {
    const b = d.builds.find((x) => x.id === id);
    if (!b) throw new Error(`сборка «${id}» не найдена`);
    return b;
  };
  const result = (v: unknown) => {
    save(d);
    return v as T;
  };
  switch (cmd) {
    case "core_version":
      return "0.1.0 (браузер)" as T;
    case "get_config":
      return config() as T;
    case "set_appearance":
      saveConfig({ ...config(), appearance: a.appearance });
      return config() as T;
    case "set_game":
      saveConfig({ ...config(), game: a.game });
      return config() as T;
    case "system_memory":
      return { total_mb: 8150, auto_mb: 2048 } as T;
    case "accounts_list":
    case "account_set_default":
    case "account_add_offline":
    case "account_remove":
      return (url.has("noacc") || !config().data_dir
        ? []
        : [
            { id: "ely-1", kind: "ely", name: "Majorzxc", is_default: !url.has("offline") },
            { id: "offline-steve", kind: "offline", name: "Steve", is_default: url.has("offline") },
          ]) as T;
    case "account_add_ely":
      await sleep(500);
      return { status: "need_code" } as T;
    case "worlds_check":
      return (url.has("risky")
        ? [{ folder: "Survival", name: "Выживание", version: "1.21.4" }]
        : []) as T;
    case "play_cancel":
    case "snapshot_take":
    case "snapshot_restore":
    case "snapshot_delete":
      await sleep(300);
      return undefined as T;
    case "import_scan":
      await sleep(500);
      return [
        { source: "modrinth", source_title: "Modrinth App", name: "Fabulously Optimized", path: "C:\Users\User\AppData\Roaming\ModrinthApp\profiles\Fabulously Optimized", version: null, loader: null, loader_version: null, guessed: false, mods: 42, worlds: 1, worlds_size: 12_000_000 },
        { source: "prism", source_title: "Prism / MultiMC", name: "Create 1.20.1", path: "C:\Prism\instances\create\.minecraft", version: "1.20.1", loader: "forge", loader_version: "47.2.0", guessed: false, mods: 180, worlds: 3, worlds_size: 640_000_000 },
        { source: "curseforge", source_title: "CurseForge", name: "Quilt pack", path: "C:\cf\q", version: "1.20.1", loader: "quilt", loader_version: "0.30.2", guessed: false, mods: 20, worlds: 0, worlds_size: 0 },
      ] as T;
    case "import_guess":
      await sleep(900);
      return { ...a.found, version: "1.21.1", loader: "fabric", guessed: true } as T;
    case "import_inspect":
      return [] as T;
    case "import_run":
      await sleep(900);
      return { ...db().builds[0], id: "imported", name: a.request.name, version: a.request.version } as T;
    case "net_online":
      return !url.has("offline") as T;
    case "problems_counts":
      return (url.has("problems") ? { vyzhivanie: 3 } : {}) as T;
    case "problems_last":
    case "analyze_log": {
      const analysis = {
        critical: [],
        warnings: [
          { rule: "mod_error", severity: "warning", title: "Мод «Roughly Enough Items» выдавал ошибки во время игры", text: "2 раза в логе. Игра не упала, но часть функций мода могла не сработать. Если что-то ведёт себя странно — обновите мод.", culprit: { id: "roughlyenoughitems", name: "Roughly Enough Items", file: "RoughlyEnoughItems-21.9.813-fabric.jar" }, actions: [{ kind: "update", version_id: "x", file: "RoughlyEnoughItems-21.9.813-fabric.jar" }], count: 2, lines: ["java.lang.NullPointerException: Cannot invoke x"] },
          { rule: "pack_broken", severity: "warning", title: "Ресурспак «animated-items 1.21.x» не загрузился", text: "Файл пака повреждён или собран для другой версии игры.", culprit: null, actions: [], count: 4, lines: ["Couldn't load file/animated-items.zip pack metadata"] },
        ],
        crash_report: null,
        rules_version: 1,
      };
      if (cmd === "analyze_log") return analysis as T;
      return (url.has("problems") ? { at: now() - 3600, analysis } : null) as T;
    }
    case "set_ai":
      saveConfig({ ...config(), ai: a.ai });
      return config() as T;
    case "ai_keys":
      return JSON.parse(localStorage.getItem("mock-ai-keys") ?? "[]") as T;
    case "ai_set_key": {
      const keys: string[] = JSON.parse(localStorage.getItem("mock-ai-keys") ?? "[]");
      const next = keys.filter((k) => k !== a.provider);
      if (a.key.trim()) next.push(a.provider);
      localStorage.setItem("mock-ai-keys", JSON.stringify(next));
      return undefined as T;
    }
    case "ai_models":
      await sleep(500);
      return {
        list: a.ai.provider === "anthropic" ? ["claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"] : ["llama3.1:8b", "qwen2.5:14b"],
        url: a.ai.provider === "custom" && a.ai.url && !a.ai.url.endsWith("/v1") ? `${a.ai.url.replace(/\/$/, "")}/v1` : a.ai.url,
      } as T;
    case "servers_list":
      return mockServersView() as T;
    case "server_add":
      if (MOCK_SERVERS.some((x) => x.address.toLowerCase() === a.address.trim().toLowerCase()))
        throw new Error("этот адрес уже есть в списке");
      if (!/^[\w.-]+(:\d+)?$/.test(a.address.trim())) throw new Error(`«${a.address}» не похоже на адрес сервера`);
      MOCK_SERVERS.push({ name: a.name.trim() || "Сервер Minecraft", address: a.address.trim(), icon: null, textures: "ask", hidden: false, played: null });
      return mockServersView() as T;
    case "server_edit": {
      const s = MOCK_SERVERS[a.index];
      Object.assign(s, Object.fromEntries(Object.entries(a.change).filter(([, v]) => v !== undefined)));
      return mockServersView() as T;
    }
    case "server_remove":
      MOCK_SERVERS.splice(a.index, 1);
      return mockServersView() as T;
    case "server_move": {
      const [s] = MOCK_SERVERS.splice(a.index, 1);
      MOCK_SERVERS.splice(a.to, 0, s);
      return mockServersView() as T;
    }
    case "servers_ping":
      await sleep(700);
      return (a.addresses as string[]).map((address) => mockProbe(address, a.token)) as T;
    case "server_choices":
      await sleep(150);
      return [
        { id: "vyzhivanie", name: "Выживание с друзьями", version: "1.21.1", loader: "fabric", loader_version: "0.16.10", fit: "last", note: "вы играли на нём с этой сборкой" },
        { id: "_quick", name: "Быстрая игра", version: "1.21.1", loader: "vanilla", loader_version: null, fit: "exact", note: "сервер на 1.21.1" },
        { id: "1-12-2", name: "1.12.2", version: "1.12.2", loader: "forge", loader_version: "14.23.5.2859", fit: "no", note: "сервер на 1.21.1 — может не пустить" },
      ] as T;
    case "skins_list":
      return JSON.parse(localStorage.getItem("mock-skins") ?? "null") ?? MOCK_SKINS;
    case "skin_png":
    case "skin_texture":
      return (await mockSkinPng(String(a.id ?? a.url))) as T;
    case "skin_lookup":
      await sleep(400);
      return { name: a.nick, skin: `https://textures.minecraft.net/texture/${a.nick}`, slim: false, cape: null } as T;
    case "skin_add_texture":
    case "skin_add_url":
    case "skin_add_file": {
      const list = JSON.parse(localStorage.getItem("mock-skins") ?? "null") ?? MOCK_SKINS;
      const s = { id: String(Date.now()), name: a.name ?? "Новый скин", slim: !!a.slim, source: a.source ?? "файл", page: a.page ?? null, added: now() };
      localStorage.setItem("mock-skins", JSON.stringify([s, ...list]));
      return s as T;
    }
    case "skin_draw": {
      const list = JSON.parse(localStorage.getItem("mock-skins") ?? "null") ?? MOCK_SKINS;
      const old = list.find((x: { id: string }) => x.id === a.over);
      const s = old
        ? { ...old, name: a.name, slim: a.slim }
        : { id: `d${Date.now()}`, name: a.name, slim: a.slim, source: "нарисован в лаунчере", page: null, added: now() };
      localStorage.setItem(`mock-skin-${s.id}`, a.rgba);
      localStorage.setItem("mock-skins", JSON.stringify(old ? list.map((x: { id: string }) => (x.id === s.id ? s : x)) : [s, ...list]));
      return s as T;
    }
    case "skin_rename":
    case "skin_set_slim": {
      const list = JSON.parse(localStorage.getItem("mock-skins") ?? "null") ?? MOCK_SKINS;
      const s = list.find((x: { id: string }) => x.id === a.id);
      if (a.name) s.name = a.name;
      if (a.slim !== undefined) s.slim = a.slim;
      localStorage.setItem("mock-skins", JSON.stringify(list));
      return s as T;
    }
    case "skin_remove": {
      const list = JSON.parse(localStorage.getItem("mock-skins") ?? "null") ?? MOCK_SKINS;
      localStorage.setItem("mock-skins", JSON.stringify(list.filter((x: { id: string }) => x.id !== a.id)));
      return undefined as T;
    }
    case "skin_catalog": {
      await sleep(300);
      const q = a.query;
      const page = Number(q.page || 1);
      const items = Array.from({ length: 40 }, (_, i) => ({
        id: `${q.catalog}-${page}-${i}`,
        url: `https://ely.by/storage/skins/${q.catalog}-${page}-${i}.png`,
        name: q.catalog === "mineskin" ? (i % 3 ? null : `skin ${i}`) : null,
        slim: q.catalog === "ely" ? i % 4 === 0 : null,
        tags: q.catalog === "ely" ? ["Knight", "Medieval", "fantasy"].slice(0, (i % 3) + 1) : [],
        likes: q.catalog === "ely" ? 1000 - i * 7 : null,
        wearers: q.catalog === "ely" ? 500 - i : null,
        page: q.catalog === "ely" ? `https://ely.by/skins/s${i}` : null,
      }));
      return { items, next: page < 3 ? String(page + 1) : null, total: q.catalog === "ely" ? 120 : null, hidden: page === 1 ? 2 : 0 } as T;
    }
    case "set_skins":
      saveConfig({ ...config(), skins: a.skins });
      return config() as T;
    case "skin_edit":
    case "skin_stop_watch":
    case "skin_reveal":
    case "skin_export":
      return undefined as T;
    case "skin_worn":
      return localStorage.getItem(`mock-worn-${a.account}`) as T;
    case "skin_wear":
      if (a.skin) localStorage.setItem(`mock-worn-${a.account}`, a.skin);
      else localStorage.removeItem(`mock-worn-${a.account}`);
      return undefined as T;
    case "skin_cape":
      return (localStorage.getItem(`mock-cape-${a.account}`) ? await mockSkinPng("cape") : new ArrayBuffer(0)) as T;
    case "skin_cape_set":
      if (a.file || a.url) localStorage.setItem(`mock-cape-${a.account}`, "1");
      else localStorage.removeItem(`mock-cape-${a.account}`);
      return undefined as T;
    case "skin_loader_builds":
      return [
        { id: "vyzhivanie", name: "Выживание с друзьями", has: true, vanilla: false },
        { id: "tech", name: "Техно 1.20.1", has: false, vanilla: false },
        { id: "vanilla", name: "Ванилла 1.21", has: false, vanilla: true },
      ] as T;
    case "build_backup_world":
      await sleep(600);
      return `${a.folder}_${now()}.zip` as T;
    case "rules_info":
      return [1, false] as T;
    case "ai_used_today":
      return 1 as T;
    case "ai_preview":
      await sleep(300);
      return {
        text: "## Сборка\nMinecraft 1.21.1, Fabric 0.16.9. Модов включено: 42.\nИгра закрылась с ошибкой.\n\n## Разбор лаунчера\nВстроенные правила ничего не узнали.\n\n## Лог игры (выдержка)\n```\n[main/INFO]: Loading Minecraft 1.21.1 with Fabric Loader 0.16.9\n[main/INFO]: Setting user: <player>\nC:\\Users\\<user>\\AppData\\Roaming\n…\n[Render thread/ERROR]: Unreported exception thrown!\njava.lang.IllegalStateException: boom\n```",
        bytes: 24_300,
        tokens: 6_075,
        to: "Claude · claude-opus-5-5",
      } as T;
    case "ai_ask":
      await sleep(1500);
      return {
        at: now(),
        by: "Claude · claude-opus-5-5",
        text: "1. **Что случилось** — игра упала при загрузке мира.\n2. **Причина** — мод **Roughly Enough Items** обратился к ещё не загруженному предмету:\n   `java.lang.NullPointerException: Cannot invoke x`\n3. **Что сделать**\n   - Обновите Roughly Enough Items во вкладке «Моды».\n   - Если не поможет — выключите его и запустите снова.",
        truncated: false,
        auto: false,
      } as T;
    case "updates_list":
    case "updates_check":
      if (cmd === "updates_check") await sleep(800);
      return {
        list: url.has("updates")
          ? [{ build: "vyzhivanie", name: "Выживание с друзьями", mods: 3, titles: ["Sodium", "Iris", "Lithium"], pack: null }]
          : [],
        checked: now() - 600,
        running: false,
      } as T;
    case "set_updates":
      saveConfig({ ...config(), updates: a.updates });
      return config() as T;
    case "pack_info":
      return (url.has("updates")
        ? { origin: { project_id: "p", version_id: "v1", version_number: "1.4.0", title: "Fabulously Optimized" }, update: { version_id: "v2", version_number: "1.5.0", current: "1.4.0", title: "Fabulously Optimized" } }
        : { origin: null, update: null }) as T;
    case "pack_update":
      await sleep(1200);
      return db().builds[0] as T;
    case "play_restart":
    case "play_restart_cancel":
      return undefined as T;
    case "hardware_info":
      return { ram_total_mb: 16381, ram_free_mb: 9019, cores: 8, cpu: "AMD FX(tm)-8300 Eight-Core Processor", gpus: [{ name: "NVIDIA GeForce RTX 3050", discrete: true, driver: "32.0.16.1088", driver_date: "2026-07-22" }, { name: "ATI Radeon 3000 Graphics", discrete: false, driver: "8.970", driver_date: "2015-01-13" }], laptop: false, power_saver: url.has("saver") } as T;
    case "set_optimize":
      saveConfig({ ...config(), optimize: a.optimize });
      return config() as T;
    case "open_power_settings":
      return undefined as T;
    case "optimize_preview":
      await sleep(1500);
      return mockOptimize() as T;
    case "optimize_build":
      await sleep(1500);
      return {
        snapshot: "9",
        steps: mockOptimize()
          .filter((s) => s.state !== "planned" || a.chosen.includes(s.id))
          .map((s) => (s.state === "planned" ? { ...s, state: "done", text: s.id === "memory" ? s.text : "поставлен" } : s)),
      } as T;
    case "optimize_advice":
      await sleep(500);
      return [
        { found: true, title: "Стоит ограничение кадров", text: "В игре задано не больше 120 кадров в секунду. Выше этого числа FPS не поднимется, пока ограничение стоит." },
        { found: true, title: "Включены шейдеры", text: "«BSL_v8.4.zip» нагружает видеокарту сильнее всего остального вместе. Выключите шейдеры и сравните: если FPS вырос, дело в них." },
        { found: false, title: "Сравнивайте честно", text: "FPS показывает F3 слева вверху. Смотрите его в одном и том же месте, в одно время суток и через минуту после входа." },
        { found: false, title: "Перегрев", text: "Если FPS сначала хороший, а через 10–20 минут падает, процессор или видеокарта перегреваются и сбавляют скорость." },
        { found: false, title: "Ничего не помогло", text: "Нажмите «Откатить»: сборка вернётся к тому, что было до оптимизации." },
      ] as T;
    case "export_preview":
      await sleep(600);
      return { name: "Выживание с друзьями", game: "1.21.1", loader: "fabric", loader_version: "0.16.10", modrinth: 58, own: ["baritone-1.11.1.jar", "meteor-client-1.21.1.jar"], disabled: 3, packs: 2, config_size: 1_400_000, has_options: true, offline: false } as T;
    case "export_build":
      await sleep(800);
      return { path: a.path, size: 2_400_000, linked: 60, embedded: 140 } as T;
    case "upgrade_plan": {
      await sleep(1200);
      const m = (name: string, from: string, to: string | null, enabled = true, note: string | null = null) => ({
        file: `${name.toLowerCase().replace(/\W+/g, "-")}-${from}.jar${enabled ? "" : ".disabled"}`,
        name, enabled, from,
        to: to ? { version_id: name + to, version_number: to, size: 1_200_000, same: to === from } : null,
        note: to ? null : note ?? `на Modrinth нет версии под ${a.version}`,
      });
      return {
        from: "1.21.1", version: a.version, loader: "fabric", loader_version: "0.17.2", older: a.version < "1.21.1",
        mods: [
          m("Sodium", "0.6.13", "0.7.3"), m("Iris Shaders", "1.8.12", "1.9.7"), m("Fabric API", "0.116.6", "0.138.4"),
          m("Lithium", "0.15.1", "0.20.1"), m("Mod Menu", "11.0.3", "11.0.3"), m("Xaero's Minimap", "25.2.10", null),
          m("Baritone", "1.11.1", null, true, "свой файл, не с Modrinth — версию не найти"), m("Old HUD", "1.0", null, false),
        ],
        deps: [{ project_id: "x", version_id: "dep1", title: "Text Placeholder API", version_number: "2.8.2", size: 300_000 }],
        missing_deps: [],
        download: 48 * 1024 * 1024,
        worlds: [
          { folder: "Survival", name: "Выживание", size: 412 * 1024 * 1024, last_played: now() - DAY, version: "1.21.1", icon: null },
          { folder: "Test", name: "Тестовый мир", size: 8 * 1024 * 1024, last_played: now() - 9 * DAY, version: "1.21.1", icon: null },
        ],
        name: `Выживание с друзьями ${a.version}`,
      } as T;
    }
    case "upgrade_run":
      await sleep(1500);
      return { ...db().builds[0], id: "new-build", name: a.choice.name, version: a.choice.version } as T;
    case "snapshots_list": {
      const t = now();
      return [
        { id: "3", created: t - 300, reason: "перед установкой: Iris Shaders", manual: false, version: "1.21.1", loader: "fabric", loader_version: "0.16.10", mods: 162, added: [], removed: [], size: 0, current: true },
        { id: "2", created: t - 2 * DAY, reason: "перед обновлением: Обновление модов (12)", manual: false, version: "1.21.1", loader: "fabric", loader_version: "0.16.10", mods: 161, added: ["iris-fabric-1.8.12+mc1.21.1.jar"], removed: [], size: 0, current: false },
        { id: "1", created: t - 9 * DAY, reason: "сделан вручную", manual: true, version: "1.21.1", loader: "fabric", loader_version: "0.16.5", mods: 158, added: ["iris-fabric-1.8.12+mc1.21.1.jar", "sodium-fabric-0.6.13+mc1.21.1.jar", "lithium-fabric-0.15.1+mc1.21.1.jar", "c2me-fabric-0.3.0.jar"], removed: ["sodium-fabric-0.6.5+mc1.21.1.jar"], size: 412 * 1024, current: false },
      ] as T;
    }
    case "play_status":
      return {
        status: url.has("downloading")
          ? { build: "vyzhivanie", phase: "downloading", done: 141 * 1024 * 1024, total: 402 * 1024 * 1024, stage: "Загрузка файлов игры: 312" }
          : url.has("running")
            ? { build: "vyzhivanie", phase: "running", done: 0, total: 0 }
          : url.has("starting")
            ? { build: "vyzhivanie", phase: "starting", done: 0, total: 0, stage: "Загрузка модов: 162", since: Date.now() - 14000, expected: url.has("first") ? null : 48 }
            : { build: null, phase: "idle", done: 0, total: 0 },
        finished: url.has("crash")
          ? { build: "vyzhivanie", name: "Выживание с друзьями", seconds: 0, code: 1, crashed: true, no_window: true, tail: ["Exception in thread \"main\" java.lang.OutOfMemoryError: Java heap space", "	at net.minecraft.client.main.Main.main(Main.java:42)"], warning: null, analysis: { critical: [{ rule: "entrypoint", severity: "critical", title: "Мод «Fish of Thieves» упал при запуске игры", text: "Ошибка в коде самого мода: он не смог запуститься с этой версией игры или с другими модами сборки. Обычно помогает обновить мод; если обновления нет — выключить его.", culprit: { id: "fishofthieves", name: "Fish of Thieves", file: "fishofthieves-fabric-26.1.2.jar" }, actions: [{ kind: "update", version_id: "v", file: "fishofthieves-fabric-26.1.2.jar" }, { kind: "disable", file: "fishofthieves-fabric-26.1.2.jar" }], count: 1, lines: ["java.lang.RuntimeException: Could not execute entrypoint stage 'main' due to errors, provided by 'fishofthieves'"] }], warnings: [{ rule: "cant_keep_up", severity: "warning", title: "Мир не успевал обсчитываться", text: "…", culprit: null, actions: [{ kind: "optimize" }], count: 3, lines: [] }], crash_report: "crash-2026-10-24_22.29.15-client.txt", rules_version: 1 }, streak: url.has("streak") ? 3 : 1, rollback: url.has("streak") ? { id: "3", reason: "перед установкой: Iris Shaders", created: now() - 300 } : null }
          : null,
      } as T;
    case "tasks_list":
      return (url.has("tasks")
        ? [
            { id: 1, title: "Sodium, Iris Shaders", place: "в сборку «Выживание с друзьями»", done: 1.4e6, total: 3.1e6, files_done: 1, files_total: 2, stage: null, state: "running", error: null, started: now() - 5, finished: null },
            { id: 2, title: "Файлы игры 1.21.1 · NeoForge 21.1.257", place: "для сборки «Нео тест»", done: 0, total: 0, files_done: 0, files_total: 0, stage: "Ставим загрузчик 3/6", state: "running", error: null, started: now() - 20, finished: null },
            { id: 3, title: "Обновление: AppleSkin", place: "в сборку «Нео тест»", done: 75e3, total: 75e3, files_done: 1, files_total: 1, stage: null, state: "done", error: null, started: now() - 300, finished: now() - 298 },
            { id: 4, title: "Скачать заново", place: "в сборку «Нео тест»", done: 0, total: 1.1e6, files_done: 0, files_total: 1, stage: null, state: "failed", error: "нет связи с cdn.modrinth.com", started: now() - 600, finished: now() - 590 },
          ]
        : []) as T;
    case "build_log_text": {
      const lines: string[] = [];
      for (let i = 0; i < 3000; i++) {
        const t = `[12:${String(Math.floor(i / 60) % 60).padStart(2, "0")}:${String(i % 60).padStart(2, "0")}]`;
        if (i % 97 === 5) lines.push(`${t} [Render thread/ERROR]: Failed to load texture minecraft:block/${i}`, "java.io.FileNotFoundException: minecraft:block", "\tat net.minecraft.client.Texture.load(Texture.java:42)");
        else if (i % 31 === 3) lines.push(`${t} [Worker-Main-2/WARN]: Missing sound for event: ambient.cave_${i}`);
        else lines.push(`${t} [Render thread/INFO]: Loaded chunk ${i} in 3 ms`);
      }
      return { text: lines.join("\n"), truncated: false } as T;
    }
    case "build_screenshot_full":
      return "data:image/svg+xml;utf8," + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="1920" height="1080"><rect width="100%" height="100%" fill="#2b6b3a"/><text x="50%" y="50%" fill="#fff" font-size="96" text-anchor="middle">' + a.file + "</text></svg>") as T;
    case "build_trash_screenshot":
    case "build_reveal":
      return undefined as T;
    case "tasks_clear":
      return undefined as T;
    case "build_verify":
      await sleep(1500);
      return { fixed: 2, mods_changed: 1 } as T;
    case "build_play":
      await sleep(400);
      throw new Error("в браузере игру не запустить");
    case "build_files":
      if (a.folder === "screenshots") return Array.from({ length: 5 }, (_, i) => ({ file: `2026-10-0${i + 1}_12.00.00.png`, name: "", size: 2e6, modified: now() - i * DAY, enabled: true, is_dir: false })) as T;
      if (a.folder !== "mods") return PACKS.filter((p) => p.folder === a.folder).map((p) => p.entry) as T;
      return [
        { file: "sodium-0.6.jar", name: "sodium-0.6.jar", size: 1.2e6, modified: now() - DAY, enabled: true, is_dir: false },
        { file: "journeymap.jar.disabled", name: "journeymap.jar", size: 4.5e6, modified: now() - 5 * DAY, enabled: false, is_dir: false },
      ] as T;
    case "build_set_enabled": {
      // Как в ядре: выключенный файл — с «.disabled» на конце.
      const name = a.file.replace(/\.disabled$/, "") + (a.enabled ? "" : ".disabled");
      for (const x of [...MODS, ...PACKS.map((p) => p.entry)]) {
        if (x.file === a.file) Object.assign(x, { file: name, enabled: a.enabled });
      }
      return name as T;
    }
    case "build_remove_pack": {
      const i = PACKS.findIndex((p) => p.entry.file === a.file);
      return (i >= 0 && PACKS.splice(i, 1)[0].entry.is_dir ? "recycled" : "library") as T;
    }
    case "mods_report":
      await sleep(a.online ? 900 : 60);
      return { mods: MODS.map((m) => ({ ...m })), issues: MOD_ISSUES, online: a.online } as T;
    case "mods_remove": {
      const i = MODS.findIndex((m) => m.file === a.file);
      if (i >= 0) MODS.splice(i, 1);
      return undefined as T;
    }
    case "library_list":
      return PACKS.filter((p) => !p.entry.is_dir).map((p, i) => ({
        folder: p.folder,
        file: p.entry.name,
        size: p.entry.size,
        added: now() - i * DAY,
        all_builds: i !== 1,
        except: i === 0 ? ["tehno"] : [],
        builds: i === 1 ? ["vyzhivanie"] : [],
      })) as T;
    case "library_mods": {
      const mods = LIB_MODS();
      const unused = mods.filter((m) => m.in_library && !m.builds.length && !m.stored.length);
      const sum = (list: { size: number }[]) => list.reduce((s, m) => s + m.size, 0);
      return { mods, total: sum(mods), unused: sum(unused), problem: null } as T;
    }
    case "build_worlds":
      return [
        { folder: "New World", name: "Выживание", size: 84e6, last_played: now() - DAY, icon: null },
        { folder: "test", name: "test", size: 3e6, last_played: now() - 20 * DAY, icon: null },
      ] as T;
    case "build_logs":
      return [
        { file: "logs/latest.log", kind: "log", size: 41e3, modified: now() },
        { file: "crash-reports/crash-2026-10-03_09.20.11-client.txt", kind: "crash", size: 12e3, modified: now() - 6 * DAY },
      ] as T;
    case "build_thumbnail":
    case "build_screenshot": {
      // Скриншот для обрезки — побольше и с узором, чтобы было что двигать.
      const big = cmd === "build_screenshot";
      const c = document.createElement("canvas");
      c.width = big ? 1280 : 320;
      c.height = big ? 720 : 180;
      const g = c.getContext("2d")!;
      g.fillStyle = `hsl(${(a.file.length * 37 + a.file.charCodeAt(9) * 50) % 360} 40% 45%)`;
      g.fillRect(0, 0, c.width, c.height);
      if (big) {
        for (let i = 0; i < 14; i++) {
          g.fillStyle = `hsl(${i * 47} 60% ${35 + (i % 4) * 10}%)`;
          g.fillRect((i * 173) % 1180, (i * 97) % 640, 120 + (i % 3) * 60, 80 + (i % 5) * 30);
        }
      }
      return c.toDataURL() as T;
    }
    case "build_open":
      return undefined as T;
    case "stats_summary": {
      if (url.has("nostats")) return { total: 0, sessions: 0, longest: 0, since: null, builds: [], places: [], days: [] } as T;
      const today = Math.floor((Date.now() / 1000 - new Date().getTimezoneOffset() * 60) / DAY);
      const days = [0, 1, 2, 4, 5, 8, 12, 13, 20, 26].map((d, i) => ({ day: today - d, seconds: ((i * 7919) % 9000) + 900 }));
      const total = days.reduce((s, d) => s + d.seconds, 0);
      const seen = { sessions: 3, first: now() - 20 * DAY, last: now() - DAY };
      return {
        total, sessions: 14, longest: 9100, since: now() - 30 * DAY,
        builds: [
          { id: "vyzhivanie", name: "Выживание с друзьями", seconds: Math.round(total * 0.6), sessions: 8 },
          { id: "tehno", name: "Техно 1.20.1", seconds: Math.round(total * 0.3), sessions: 4 },
          { id: "1-12-2", name: "1.12.2", seconds: Math.round(total * 0.1), sessions: 2 },
        ],
        places: [
          { key: "server:play.example.org", kind: "server", name: "play.example.org", seconds: Math.round(total * 0.45), ...seen },
          { key: "server:mc.hypixel.net", kind: "server", name: "mc.hypixel.net", seconds: Math.round(total * 0.05), ...seen },
          { key: "world:vyzhivanie/New World", kind: "world", name: "Выживание", build_name: "Выживание с друзьями", seconds: Math.round(total * 0.35), ...seen },
          { key: "menu", kind: "menu", name: "", seconds: Math.round(total * 0.12), ...seen },
          { key: "world:tehno/test", kind: "world", name: "test", build_name: "Техно 1.20.1", seconds: Math.round(total * 0.08), ...seen },
        ].filter((p) => !a.filter.kind || p.kind === a.filter.kind),
        days,
      } as T;
    }
    case "data_dir_check":
      return {
        missing: url.has("missing") ? "G:\\MajorLauncherData" : null,
        moved: url.has("moved") ? ["G:\\MajorLauncherData", "H:\\MajorLauncherData"] : null,
        notice: url.has("restored") ? "Файл настроек был повреждён — лаунчер вернул прошлые настройки." : null,
      } as T;
    case "data_dir_suggestion":
    case "inspect_dir": {
      const path: string = a.path ?? "D:\\MajorLauncherData";
      const warnings = [];
      if (/[^\x00-\x7f]/.test(path)) warnings.push("В пути есть русские буквы или другие не латинские символы: старые версии Forge с такой папкой не запускаются. Лучше выбрать путь латиницей.");
      if (/onedrive/i.test(path)) warnings.push("Папка внутри OneDrive: синхронизация портит файлы игры во время записи. Лучше выбрать папку вне OneDrive.");
      return { path, free_bytes: 412 * 1024 ** 3, has_data: false, writable: !path.startsWith("Z:"), warnings } as T;
    }
    case "data_size":
      return (37.4 * 1024 ** 3) as T;
    case "space_usage":
      await sleep(700);
      return mockSpace() as T;
    case "space_clean": {
      await sleep(900);
      const freed = mockSpace().cleanup.find((c) => c.what === a.what)!.size;
      cleaned.add(a.what);
      return freed as T;
    }
    case "options_key_names":
      return Object.fromEntries(
        Object.entries({
          "key.voicechat.push_to_talk": { label: "Нажать и говорить", owner: "Simple Voice Chat" },
          "key.voicechat.mute_microphone": { label: "Выключить микрофон", owner: "Simple Voice Chat" },
          "iris.keybind.reload": { label: "Перезагрузить шейдеры", owner: "Iris" },
          "gui.xaero_open_map": { label: "Открыть карту мира", owner: "Xaero's World Map" },
        }).filter(([id]) => a.ids.includes(id)),
      ) as T;
    case "data_move_plan": {
      const to: string = a.path.trim();
      const error = /^g:/i.test(to) ? "это та же папка" : null;
      return { to, same_disk: /^g:/i.test(to), free: 412 * 1024 ** 3, error } as T;
    }
    case "data_move": {
      const total = 37.4 * 1024 ** 3;
      await sleep(2000);
      saveConfig({ ...config(), data_dir: a.to });
      return { method: "copied", old: "G:\\MajorLauncherData", old_size: total } as T;
    }
    case "data_move_cancel":
    case "data_remove_old":
    case "remove_background_image":
      return (cmd === "remove_background_image" ? config() : undefined) as T;
    case "background_image":
      return null as T;
    case "options_get":
    case "options_set":
    case "options_set_shared":
    case "options_set_key": {
      const o = JSON.parse(localStorage.getItem("mock-options") ?? "null") ?? {
        settings: [
          { key: "fov", label: "Поле зрения", group: "view", kind: { type: "slider", min: 0, max: 1, step: 0.01, mul: 40, add: 70, unit: "°" }, default: "0.5" },
          { key: "bobView", label: "Покачивание камеры", group: "view", kind: { type: "bool" }, default: "true" },
          { key: "lang", label: "Язык", group: "language", kind: { type: "choice", options: [["ru_ru", "Русский"], ["en_us", "English"]] }, default: "en_us" },
        ],
        values: { fov: "0.6", lang: "ru_ru" },
        shared: ["view", "controls", "sound", "chat", "interface", "language", "keys", "packs"],
        seeded_from: "Выживание с друзьями",
        keys: { "key_key.jump": "key.keyboard.space", "key_key.sprint": "key.keyboard.r", "key_key.journeymap.map": "key.keyboard.j", "key_key.voicechat.push_to_talk": "key.keyboard.caps.lock", "key_key.voicechat.mute_microphone": "key.keyboard.m", "key_iris.keybind.reload": "key.keyboard.r", "key_gui.xaero_open_map": "key.keyboard.m" },
        actions: [
          { id: "key.forward", label: "Вперёд", default: "key.keyboard.w" },
          { id: "key.jump", label: "Прыжок", default: "key.keyboard.space" },
          { id: "key.sprint", label: "Бег", default: "key.keyboard.left.control" },
          { id: "key.attack", label: "Атаковать / разрушить", default: "key.mouse.left" },
          { id: "key.drop", label: "Выбросить предмет", default: "key.keyboard.q" },
        ],
        packs: ["vanilla", "file/Faithful.zip"],
      };
      if (cmd === "options_set") o.values[a.key] = a.value;
      if (cmd === "options_set_shared") o.shared = a.shared ? [...o.shared, a.group] : o.shared.filter((g: string) => g !== a.group);
      if (cmd === "options_set_key") {
        if (a.key) o.keys[`key_${a.action}`] = a.key;
        else delete o.keys[`key_${a.action}`];
      }
      localStorage.setItem("mock-options", JSON.stringify(o));
      return o as T;
    }
    case "set_downloads":
      saveConfig({ ...config(), downloads: a.downloads });
      return config() as T;
    case "set_storage":
      saveConfig({ ...config(), storage: a.storage });
      return config() as T;
    case "set_notices":
      saveConfig({ ...config(), notices: a.notices });
      return config() as T;
    case "launcher_report":
      await sleep(400);
      return { files: ["launcher.log", "system.txt", "config.json", "builds.txt"], size: 48_000 } as T;
    case "set_data_dir":
      saveConfig({ ...config(), data_dir: a.path });
      return config() as T;
    case "launcher_update_view":
    case "launcher_update_check":
      if (cmd === "launcher_update_check") await sleep(600);
      return {
        current: "0.1.0",
        available: url.has("lupdate")
          ? {
              version: "1.0.1",
              beta: false,
              notes: `## Что нового

- Мастер первого запуска и обучение
- Обновления лаунчера с подписью

[Все изменения](https://github.com/Majorzxc/MajorLauncher)`,
              published: "2026-11-10T12:00:00Z",
              page: "https://github.com/Majorzxc/MajorLauncher/releases/tag/v1.0.1",
              size: 4_600_000,
            }
          : null,
        ready: url.has("lupdate"),
        checked: now(),
        busy: false,
        error: null,
      } as T;
    case "launcher_update_install":
      await sleep(500);
      throw new Error("в браузере установщик не запускается");
    case "tutorial": {
      const c = config();
      const t = c.tutorial;
      const act = a.action;
      if (act.action === "finish") Object.assign(t, { onboarded: true, enabled: act.tutorial, offer_until: act.tutorial ? null : now() + 7 * DAY });
      if (act.action === "seen" && !t.seen.includes(act.id)) t.seen.push(act.id);
      if (act.action === "restart") Object.assign(t, { enabled: true, seen: [], offer_until: null });
      if (act.action === "stop") Object.assign(t, { enabled: false, offer_until: null });
      if (act.action === "hide_offer") t.offer_until = null;
      saveConfig(c);
      return c as T;
    }
    case "open_data_dir":
    case "build_open_folder":
      return undefined as T;
    case "versions_list":
      await sleep(300);
      return VERSIONS.filter((v) => v.kind === "release" || a.snapshots) as T;
    case "builds_list":
      return d.builds.map((b) => ({
        ...b,
        state: b.archived ? "archived" : "active",
        has_cover: !!b.cover,
        archive_size: b.archived ? 310 * 1024 * 1024 : null,
      })) as Entry[] as T;
    case "builds_broken":
      return (url.has("broken")
        ? [{ id: "tehno", archived: false, error: "не удалось разобрать описание сборки: EOF while parsing a value" }]
        : []) as T;
    case "builds_groups":
      return [...new Set([...d.groups, ...d.builds.flatMap((b) => (b.group ? [b.group] : []))])] as T;
    // Каталог: в браузере — настоящий Modrinth (он отвечает и сайтам).
    case "catalog_search": {
      const r = a.req;
      const groups: string[][] = [[`project_type:${r.kind}`], ...r.categories.map((c: string) => [`categories:${c}`])];
      if (r.environment) groups.push([`${r.environment}_side:required`, `${r.environment}_side:optional`]);
      if (r.open_source) groups.push(["open_source:true"]);
      const facets = JSON.stringify(groups);
      const q = new URLSearchParams({ query: r.query, index: r.sort, offset: String(r.offset), limit: "20", facets });
      const found = await (await fetch(`https://api.modrinth.com/v2/search?${q}`)).json();
      return { ...found, hits: found.hits.map((h: { project_id: string }) => ({ ...h, id: h.project_id })) } as T;
    }
    case "catalog_categories": {
      const all = await (await fetch("https://api.modrinth.com/v2/tag/category")).json();
      return all.filter((c: { project_type: string }) => c.project_type === a.kind) as T;
    }
    case "catalog_project":
      return (await (await fetch(`https://api.modrinth.com/v2/project/${a.id}`)).json()) as T;
    case "catalog_versions": {
      const list = await (await fetch(`https://api.modrinth.com/v2/project/${a.project}/version`)).json();
      return list.map((v: object, i: number) => ({ ...v, compatible: i % 3 !== 2 })) as T;
    }
    case "catalog_installed":
      return [] as T;
    case "catalog_plan":
      await sleep(400);
      return {
        items: [
          { project_id: a.project, version_id: "v1", title: "Iris Shaders", icon_url: null, version_number: "1.8.14", size: 2900000, dependency: false, replaces: null },
          { project_id: "AANobbMI", version_id: "v2", title: "Sodium", icon_url: null, version_number: "0.8.13", size: 1200000, dependency: true, replaces: null },
        ],
        present: ["Fabric API"],
        missing: [],
        conflicts: [],
        optional: ["Mod Menu"],
      } as T;
    case "catalog_install":
      await sleep(800);
      return ["Iris Shaders", "Sodium"] as T;
    case "set_catalog":
      return config() as T;
    case "loader_games":
      await sleep(200);
      return (a.loader === "neoforge" ? ["1.20.1", "1.20.4", "1.21.1", "26.3"] : VERSIONS.map((v) => v.id).filter((v) => v !== "1.5.2")) as T;
    case "loader_versions": {
      await sleep(300);
      const base = { fabric: ["0.20.1", "0.19.5", "0.16.10"], quilt: ["0.31.0-beta.6", "0.30.2", "0.30.1", "0.20.1"], forge: ["52.1.2", "52.0.57", "51.0.33"], neoforge: ["21.1.257", "21.1.256-beta"] }[a.loader as "fabric"] ?? [];
      return base.map((version) => ({ version, stable: !version.includes("beta"), recommended: version === base.find((x) => !x.includes("beta")) })) as T;
    }
    case "build_create": {
      const id = a.name.toLowerCase().replace(/[^a-z0-9]+/g, "-") || "build";
      const b = inst(id + "-" + d.builds.length, a.name, a.version, {
        group: a.group,
        created: now(),
        loader: a.loader?.loader ?? "vanilla",
        loader_version: a.loader?.version ?? null,
      });
      d.builds.push(b);
      if (a.group && !d.groups.includes(a.group)) d.groups.push(a.group);
      return result(b);
    }
    case "build_update": {
      const b = find(a.id);
      const { loader, ...rest } = a.patch;
      Object.assign(b, rest);
      if (loader) Object.assign(b, { loader: loader.loader, loader_version: loader.version });
      if (b.group && !d.groups.includes(b.group)) d.groups.push(b.group);
      return result(b);
    }
    case "build_duplicate": {
      await sleep(800);
      const b = find(a.id);
      const copy = { ...b, id: b.id + "-copy", name: `${b.name} (копия)`, playtime: 0, last_played: null, pinned: false, created: now() };
      d.builds.push(copy);
      return result(copy);
    }
    case "build_trash": {
      const b = find(a.id);
      d.builds = d.builds.filter((x) => x !== b);
      d.trash.push({ trash_id: `${b.id}__${now()}`, instance: b, deleted_at: now(), size: 900 * 1024 * 1024 });
      return result(undefined);
    }
    case "build_archive":
      await sleep(1200);
      find(a.id).archived = now();
      return result(undefined);
    case "build_unarchive": {
      await sleep(800);
      const b = find(a.id);
      delete b.archived;
      return result(b);
    }
    case "build_size":
      await sleep(200);
      return ((a.id.length * 397) % 3000) * 1024 * 1024 as T;
    case "build_cover":
      return (find(a.id).cover ?? null) as T;
    case "build_set_cover":
      find(a.id).cover = `data:image/png;base64,${a.pngBase64}`;
      return result(undefined);
    case "build_remove_cover":
      delete find(a.id).cover;
      return result(undefined);
    case "group_add":
      if (!d.groups.includes(a.name)) d.groups.push(a.name);
      return result(undefined);
    case "group_delete":
      d.groups = d.groups.filter((g) => g !== a.name);
      d.builds.forEach((b) => b.group === a.name && (b.group = null));
      return result(undefined);
    case "trash_list":
      return d.trash as T;
    case "trash_restore": {
      const t = d.trash.find((x) => x.trash_id === a.trashId)!;
      d.trash = d.trash.filter((x) => x !== t);
      d.builds.push(t.instance);
      return result(t.instance);
    }
    case "trash_purge":
      d.trash = d.trash.filter((x) => x.trash_id !== a.trashId);
      return result(undefined);
    default:
      throw new Error(`нет заглушки для команды ${cmd}`);
  }
}
