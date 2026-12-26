// Рисование скина (раздел 5.9 ТЗ): что за пиксель на развёртке, кисть,
// заливка, зеркало, перевод старых скинов и смена ширины рук. Здесь только
// работа с пикселями — окно и мышь в components/skins/SkinEditor.svelte.

import { skinFaces, type PartId, type SkinFace } from "./skin3d";

export const SIZE = 64;
export type Rgba = [number, number, number, number];
/// Точка развёртки.
export type Point = [x: number, y: number];

export const PART_TITLES: Record<PartId, string> = {
  head: "Голова",
  body: "Тело",
  rArm: "Правая рука",
  lArm: "Левая рука",
  rLeg: "Правая нога",
  lLeg: "Левая нога",
};
const SIDE_TITLES = ["сверху", "снизу", "спереди", "сзади", "справа", "слева"];

/// Развёртка модели: чей каждый пиксель и какой ему зеркальный.
export interface Layout {
  faces: SkinFace[];
  /// Номер грани для каждого пикселя, −1 — пиксель не используется.
  owner: Int16Array;
  /// Зеркальный пиксель (левая рука ↔ правая, левая щека ↔ правая).
  mirror: Int32Array;
}

const layouts = new Map<boolean, Layout>();

export function layout(slim: boolean): Layout {
  const ready = layouts.get(slim);
  if (ready) return ready;
  const faces = skinFaces(slim);
  const owner = new Int16Array(SIZE * SIZE).fill(-1);
  const mirror = new Int32Array(SIZE * SIZE).fill(-1);
  // Зеркало — по месту на модели: тот же пиксель с другой стороны от x = 0.
  const place = new Map<string, number>();
  const key = (c: number[], n: number[], outer: boolean) =>
    `${outer}|${c.map((v) => Math.round(v * 100)).join()}|${n.map(Math.round).join()}`;
  const each = (use: (at: number, center: number[], f: SkinFace, i: number) => void) =>
    faces.forEach((f, i) => {
      const [u, v, w, h] = f.uv;
      const [a, b, c] = f.p;
      for (let y = 0; y < h; y++)
        for (let x = 0; x < w; x++) {
          const center = [0, 1, 2].map((k) => a[k] + ((x + 0.5) / w) * (b[k] - a[k]) + ((y + 0.5) / h) * (c[k] - a[k]));
          use((v + y) * SIZE + u + x, center, f, i);
        }
    });
  each((at, center, f, i) => {
    owner[at] = i;
    place.set(key(center, f.normal, f.outer), at);
  });
  each((at, [x, y, z], f) => {
    const [nx, ny, nz] = f.normal;
    mirror[at] = place.get(key([-x, y, z], [-nx, ny, nz], f.outer)) ?? -1;
  });
  const made = { faces, owner, mirror };
  layouts.set(slim, made);
  return made;
}

/// «Правая рука · спереди · внешний слой» — подпись под курсором.
export function describe(l: Layout, x: number, y: number): string {
  const i = l.owner[y * SIZE + x] ?? -1;
  if (i < 0) return "";
  const f = l.faces[i];
  return `${PART_TITLES[f.part]} · ${SIDE_TITLES[f.side]}${f.outer ? " · внешний слой" : ""}`;
}

export const get = (img: ImageData, x: number, y: number): Rgba => {
  const i = (y * SIZE + x) * 4;
  return [img.data[i], img.data[i + 1], img.data[i + 2], img.data[i + 3]];
};

const put = (img: ImageData, at: number, c: Rgba) => img.data.set(c, at * 4);

/// Что сделать с пикселем: `null` — не трогать.
export type Stroke = (now: Rgba, outer: boolean) => Rgba | null;

/// Точки прямой: быстрый росчерк мышью не оставляет дыр.
export function line([x0, y0]: Point, [x1, y1]: Point): Point[] {
  const steps = Math.max(Math.abs(x1 - x0), Math.abs(y1 - y0), 1);
  return Array.from({ length: steps + 1 }, (_, i): Point => [
    Math.round(x0 + ((x1 - x0) * i) / steps),
    Math.round(y0 + ((y1 - y0) * i) / steps),
  ]);
}

/// Мазок в точке: квадрат `size`×`size`, не выходя за грань, на которой он
/// начался, — иначе кисть на краю руки пачкала бы соседнюю сторону.
/// `done` — уже тронутые за этот росчерк: «светлее» не удваивается.
export function dab(
  img: ImageData,
  l: Layout,
  [x, y]: Point,
  size: number,
  symmetric: boolean,
  stroke: Stroke,
  done: Set<number>,
): boolean {
  const face = l.owner[y * SIZE + x] ?? -1;
  if (face < 0) return false;
  let changed = false;
  const touch = (at: number) => {
    if (at < 0 || done.has(at)) return;
    done.add(at);
    const now = get(img, at % SIZE, Math.floor(at / SIZE));
    const next = stroke(now, l.faces[l.owner[at]].outer);
    if (next && next.some((v, i) => v !== now[i])) {
      put(img, at, next);
      changed = true;
    }
  };
  const from = -Math.floor((size - 1) / 2);
  for (let dy = from; dy < from + size; dy++)
    for (let dx = from; dx < from + size; dx++) {
      const [px, py] = [x + dx, y + dy];
      if (px < 0 || py < 0 || px >= SIZE || py >= SIZE) continue;
      const at = py * SIZE + px;
      if (l.owner[at] !== face) continue;
      touch(at);
      if (symmetric) touch(l.mirror[at]);
    }
  return changed;
}

/// Заливка одного цвета в пределах грани.
export function fill(img: ImageData, l: Layout, [x, y]: Point, symmetric: boolean, stroke: Stroke): boolean {
  const start = y * SIZE + x;
  const face = l.owner[start] ?? -1;
  if (face < 0) return false;
  const from = get(img, x, y).join();
  const seen = new Set([start]);
  const queue = [start];
  while (queue.length) {
    const at = queue.pop()!;
    for (const next of [at - 1, at + 1, at - SIZE, at + SIZE]) {
      if (seen.has(next) || l.owner[next] !== face) continue;
      if (get(img, next % SIZE, Math.floor(next / SIZE)).join() !== from) continue;
      seen.add(next);
      queue.push(next);
    }
  }
  const done = new Set<number>();
  let changed = false;
  for (const at of seen) changed = dab(img, l, [at % SIZE, Math.floor(at / SIZE)], 1, symmetric, stroke, done) || changed;
  return changed;
}

/// Светлее (`k` > 0) или темнее: сдвиг к белому или чёрному.
export const shade =
  (k: number): Stroke =>
  ([r, g, b, a]) =>
    a === 0
      ? null
      : ([r, g, b].map((v) => Math.round(k > 0 ? v + (255 - v) * k : v * (1 + k))).concat(a) as Rgba);

/// Старый скин 64×32 → 64×64: левые рука и нога — зеркало правых, как
/// делает сама игра.
export function modern(src: ImageData): ImageData {
  const out = new ImageData(SIZE, SIZE);
  out.data.set(src.data.subarray(0, SIZE * Math.min(src.height, SIZE) * 4));
  if (src.height >= SIZE) return out;
  const flip = (x: number, y: number, dx: number, dy: number, w: number, h: number) => {
    for (let j = 0; j < h; j++)
      for (let i = 0; i < w; i++) put(out, (y + dy + j) * SIZE + x + dx + (w - 1 - i), get(out, x + i, y + j));
  };
  flip(4, 16, 16, 32, 4, 4);
  flip(8, 16, 16, 32, 4, 4);
  flip(0, 20, 24, 32, 4, 12);
  flip(4, 20, 16, 32, 4, 12);
  flip(8, 20, 8, 32, 4, 12);
  flip(12, 20, 16, 32, 4, 12);
  flip(44, 16, -8, 32, 4, 4);
  flip(48, 16, -8, 32, 4, 4);
  flip(40, 20, 0, 32, 4, 12);
  flip(44, 20, -8, 32, 4, 12);
  flip(48, 20, -16, 32, 4, 12);
  flip(52, 20, -8, 32, 4, 12);
  // У старых скинов «шлем» бывает залит сплошным цветом — игра его прячет.
  let solid = true;
  for (let y = 0; y < 16 && solid; y++) for (let x = 32; x < 64; x++) if (get(out, x, y)[3] < 128) solid = false;
  if (solid) for (let y = 0; y < 16; y++) for (let x = 32; x < 64; x++) put(out, y * SIZE + x, [0, 0, 0, 0]);
  return out;
}

/// Те же рисунки на руках другой ширины.
export function resizeArms(src: ImageData, toSlim: boolean): ImageData {
  const [from, to] = [layout(!toSlim), layout(toSlim)];
  const out = new ImageData(new Uint8ClampedArray(src.data), SIZE, SIZE);
  to.faces.forEach((f, i) => {
    if (f.part !== "rArm" && f.part !== "lArm") return;
    const [u, v, w, h] = f.uv;
    const [u0, v0, w0] = from.faces[i].uv;
    for (let y = 0; y < h; y++)
      for (let x = 0; x < w; x++)
        put(out, (v + y) * SIZE + u + x, get(src, u0 + Math.floor(((x + 0.5) * w0) / w), v0 + y));
  });
  return clean(out, toSlim);
}

/// Убрать всё, что не попадает на модель: по пустым столбцам рук игра и
/// моды узнают тонкие руки. Основной слой прозрачным не бывает.
export function clean(src: ImageData, slim: boolean): ImageData {
  const out = new ImageData(new Uint8ClampedArray(src.data), SIZE, SIZE);
  const l = layout(slim);
  for (let at = 0; at < SIZE * SIZE; at++) {
    const face = l.owner[at];
    if (face < 0) put(out, at, [0, 0, 0, 0]);
    else if (!l.faces[face].outer) out.data[at * 4 + 3] = 255;
  }
  return out;
}

const hex = (s: string): Rgba => [1, 3, 5].map((i) => parseInt(s.slice(i, i + 2), 16)).concat(255) as Rgba;
export const toRgba = hex;
export const toHex = ([r, g, b]: Rgba) => `#${[r, g, b].map((v) => v.toString(16).padStart(2, "0")).join("")}`;

/// Пустая фигура: у каждой части свой оттенок, чтобы не путаться.
export function blank(slim: boolean): ImageData {
  const out = new ImageData(SIZE, SIZE);
  const l = layout(slim);
  const tone: Record<PartId, string> = {
    head: "#c9c9ce",
    body: "#a9a9b0",
    rArm: "#bcbcc2",
    lArm: "#bcbcc2",
    rLeg: "#93939b",
    lLeg: "#93939b",
  };
  for (let at = 0; at < SIZE * SIZE; at++) {
    const f = l.faces[l.owner[at]];
    if (f && !f.outer) put(out, at, hex(tone[f.part]));
  }
  return out;
}

/// Заготовка: простой человек, с которого удобно начать. Нарисован здесь,
/// без чужих текстур.
export function starter(slim: boolean): ImageData {
  const out = new ImageData(SIZE, SIZE);
  const l = layout(slim);
  const [skin, hair, shirt, trousers, shoes] = ["#d9a77f", "#5a3d2b", "#4f7fb5", "#3b4254", "#2a2523"].map(hex);
  for (let at = 0; at < SIZE * SIZE; at++) {
    const f = l.faces[l.owner[at]];
    if (!f || f.outer) continue;
    // Строка внутри боковой грани сверху вниз; у верха и низа её нет.
    const row = f.side >= 2 ? Math.floor(at / SIZE) - f.uv[1] : -1;
    let c = skin;
    if (f.part === "head") c = f.side === 0 || f.side === 3 || (row >= 0 && row < (f.side === 2 ? 2 : 5)) ? hair : skin;
    else if (f.part === "body") c = shirt;
    else if (f.part === "rArm" || f.part === "lArm") c = f.side === 0 || (row >= 0 && row < 5) ? shirt : skin;
    else c = f.side === 1 || row >= 10 ? shoes : trousers;
    put(out, at, c);
  }
  // Лицо: глаза и рот.
  const face = (x: number, y: number, s: string) => put(out, (8 + y) * SIZE + 8 + x, hex(s));
  for (const x of [1, 6]) face(x, 4, "#ffffff");
  for (const x of [2, 5]) face(x, 4, "#3f6fb0");
  for (const x of [3, 4]) face(x, 6, "#a8705a");
  return out;
}

/// Цвета скина, частые первыми, — палитра «из этого скина».
export function colors(img: ImageData, slim: boolean, limit = 16): string[] {
  const count = new Map<string, number>();
  const l = layout(slim);
  for (let at = 0; at < SIZE * SIZE; at++) {
    if (l.owner[at] < 0 || img.data[at * 4 + 3] === 0) continue;
    const c = toHex(get(img, at % SIZE, Math.floor(at / SIZE)));
    count.set(c, (count.get(c) ?? 0) + 1);
  }
  return [...count.entries()]
    .sort((a, b) => b[1] - a[1])
    .slice(0, limit)
    .map(([c]) => c);
}

/// Пиксели строкой — для ядра и черновика.
export function toBase64(data: Uint8ClampedArray): string {
  let s = "";
  for (let i = 0; i < data.length; i += 4096) s += String.fromCharCode(...data.subarray(i, i + 4096));
  return btoa(s);
}

export function fromBase64(s: string): ImageData | null {
  try {
    const raw = atob(s);
    if (raw.length !== SIZE * SIZE * 4) return null;
    return new ImageData(Uint8ClampedArray.from(raw, (c) => c.charCodeAt(0)), SIZE, SIZE);
  } catch {
    return null;
  }
}
