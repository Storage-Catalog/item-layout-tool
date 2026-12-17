// Schematic export through the schematic library (`schematic-rs/schematic-io`), compiled into a standalone WASM
// module (`schematic-rs/schematic-wasm`, served at /schematic-io/schematic_io.wasm; build it with
// `npm run build:schematic`). There is no JS glue: the input goes in as bytes (the library's FXSE export input) and
// the file comes back as bytes, converted to the requested Minecraft data version.
//
// The module is compiled once and instantiated per export: converting and writing grows its linear memory, which
// never shrinks, so a long-lived instance would keep the largest export's peak.

import { withBasePath } from "../base-path";

/** The FXSE input version the module reads (`schematic-rs/schematic-io/src/input_abi.generated.rs`). */
const EXPORT_INPUT_VERSION = 2;
const WASM_PATH = "/schematic-io/schematic_io.wasm";

export type SchematicFileFormat = "litematic" | "schem" | "structure";

const FORMAT_CODE: Record<SchematicFileFormat, number> = { litematic: 0, schem: 1, structure: 2 };

export const SCHEMATIC_FILE_EXTENSIONS: Record<SchematicFileFormat, string> = {
  litematic: "litematic",
  schem: "schem",
  structure: "nbt",
};

/** A block state with the block's position. `blockEntity` is its block entity's inner NBT as SNBT (no id/pos). */
export type SchematicBlock = {
  x: number;
  y: number;
  z: number;
  name: string;
  properties: Record<string, string>;
  blockEntitySnbt?: string;
};

/** An entity: its type id, position and NBT as the externally tagged JSON carrier (`nbt/src/entity_json.rs`). */
export type SchematicEntity = {
  type: string;
  position: [number, number, number];
  nbtJson: string;
};

/** What to write: blocks, block entities and entities in the newest data version the module knows. */
export type SchematicContent = {
  name: string;
  author: string;
  description: string;
  blocks: SchematicBlock[];
  entities: SchematicEntity[];
};

/** One data-loss or approximation entry from converting down to an older version (the Rust `LossReport` JSON). */
export type ConversionLoss = {
  version: number;
  kind: string;
  severity: "loss" | "approximated";
  path: string;
  detail: string;
};

type SchematicExports = {
  memory: WebAssembly.Memory;
  schematic_alloc(len: number): number;
  schematic_free(ptr: number, len: number): void;
  schematic_result_ptr(): number;
  schematic_result_len(): number;
  schematic_canonical_data_version(): number;
  schematic_input_version(): number;
  schematic_export(ptr: number, len: number, format: number, targetDataVersion: number, nowMs: number): number;
};

let compiledModule: Promise<WebAssembly.Module> | null = null;

function compileModule(): Promise<WebAssembly.Module> {
  if (!compiledModule) {
    const attempt = loadModule().catch((error: unknown) => {
      compiledModule = null;
      throw error;
    });
    compiledModule = attempt;
  }
  return compiledModule;
}

async function loadModule(): Promise<WebAssembly.Module> {
  if (typeof window === "undefined") {
    throw new Error("Schematic export is only available in the browser.");
  }
  let lastError: unknown = null;
  for (const path of new Set([withBasePath(WASM_PATH), WASM_PATH])) {
    try {
      const response = await fetch(path);
      if (!response.ok) {
        throw new Error(`HTTP ${response.status} for ${path}`);
      }
      return await WebAssembly.compile(await response.arrayBuffer());
    } catch (error) {
      lastError = error;
    }
  }
  const detail = lastError instanceof Error ? lastError.message : String(lastError ?? "unknown");
  throw new Error(
    `Could not load the schematic module (${detail}). Build it with \`npm run build:schematic\`.`,
  );
}

async function instantiate(): Promise<SchematicExports> {
  const instance = await WebAssembly.instantiate(await compileModule(), {});
  const exports = instance.exports as unknown as SchematicExports;
  if (!(exports.memory instanceof WebAssembly.Memory) || typeof exports.schematic_export !== "function") {
    throw new Error("The schematic module does not export schematic_export.");
  }
  if (exports.schematic_input_version() !== EXPORT_INPUT_VERSION) {
    throw new Error(
      `The schematic module reads export input version ${exports.schematic_input_version()}, but the planner writes ${EXPORT_INPUT_VERSION}. Rebuild it with \`npm run build:schematic\`.`,
    );
  }
  return exports;
}

/** The newest data version the module can write (the one the planner's content is written in). */
export async function canonicalDataVersion(): Promise<number> {
  return (await instantiate()).schematic_canonical_data_version();
}

class InputWriter {
  private bytes = new Uint8Array(1 << 16);
  private view = new DataView(this.bytes.buffer);
  private at = 0;
  private readonly encoder = new TextEncoder();

  private room(n: number): void {
    if (this.at + n <= this.bytes.length) {
      return;
    }
    let size = this.bytes.length * 2;
    while (size < this.at + n) {
      size *= 2;
    }
    const grown = new Uint8Array(size);
    grown.set(this.bytes.subarray(0, this.at));
    this.bytes = grown;
    this.view = new DataView(grown.buffer);
  }

  u16(v: number): void {
    this.room(2);
    this.view.setUint16(this.at, v, true);
    this.at += 2;
  }

  u32(v: number): void {
    this.room(4);
    this.view.setUint32(this.at, v >>> 0, true);
    this.at += 4;
  }

  i32(v: number): void {
    this.room(4);
    this.view.setInt32(this.at, v | 0, true);
    this.at += 4;
  }

  f64(v: number): void {
    this.room(8);
    this.view.setFloat64(this.at, v, true);
    this.at += 8;
  }

  align(to: number): void {
    const pad = (to - (this.at % to)) % to;
    this.room(pad);
    this.bytes.fill(0, this.at, this.at + pad);
    this.at += pad;
  }

  /** `u32 byteLength` + UTF-8, padded to 4. */
  str(s: string): void {
    const encoded = this.encoder.encode(s);
    this.u32(encoded.length);
    this.room(encoded.length);
    this.bytes.set(encoded, this.at);
    this.at += encoded.length;
    this.align(4);
  }

  int32Column(values: Int32Array): void {
    const raw = new Uint8Array(values.buffer, values.byteOffset, values.byteLength);
    this.room(raw.length);
    this.bytes.set(raw, this.at);
    this.at += raw.length;
  }

  finish(): Uint8Array {
    return this.bytes.subarray(0, this.at);
  }
}

/** The module's input: the author/description header, then the FXSE export input (`schematic-io/src/input.rs`). */
function encodeExportInput(content: SchematicContent): Uint8Array {
  const stateIndex = new Map<string, number>();
  const states: { name: string; properties: [string, string][] }[] = [];
  const { blocks } = content;
  const x = new Int32Array(blocks.length);
  const y = new Int32Array(blocks.length);
  const z = new Int32Array(blocks.length);
  const state = new Int32Array(blocks.length);
  for (let i = 0; i < blocks.length; i += 1) {
    const block = blocks[i];
    const properties = Object.entries(block.properties);
    let key = block.name;
    for (const [k, v] of properties) {
      key += `\u0000${k}\u0000${v}`;
    }
    let index = stateIndex.get(key);
    if (index === undefined) {
      index = states.length;
      stateIndex.set(key, index);
      states.push({ name: block.name, properties });
    }
    x[i] = block.x;
    y[i] = block.y;
    z[i] = block.z;
    state[i] = index;
  }
  const blockEntities = blocks.filter((block) => block.blockEntitySnbt !== undefined);

  const w = new InputWriter();
  w.str(content.author);
  w.str(content.description);
  // The FXSE input starts here: its strings and entity records align relative to this point, which is 4-aligned.
  const fxse = new InputWriter();
  fxse.u32(0x45535846); // "FXSE"
  fxse.u16(EXPORT_INPUT_VERSION);
  fxse.u16(0);
  fxse.u32(states.length);
  fxse.u32(blocks.length);
  fxse.u32(blockEntities.length);
  fxse.u32(content.entities.length);
  fxse.str(content.name);
  for (const s of states) {
    fxse.str(s.name);
    fxse.u32(s.properties.length);
    for (const [k, v] of s.properties) {
      fxse.str(k);
      fxse.str(v);
    }
  }
  fxse.int32Column(x);
  fxse.int32Column(y);
  fxse.int32Column(z);
  fxse.int32Column(state);
  for (const block of blockEntities) {
    fxse.i32(block.x);
    fxse.i32(block.y);
    fxse.i32(block.z);
    fxse.str(block.name);
    fxse.str(block.blockEntitySnbt ?? "");
  }
  for (const entity of content.entities) {
    fxse.align(8);
    fxse.f64(entity.position[0]);
    fxse.f64(entity.position[1]);
    fxse.f64(entity.position[2]);
    fxse.str(entity.type);
    fxse.str(entity.nbtJson);
  }

  const header = w.finish();
  const body = fxse.finish();
  const out = new Uint8Array(header.length + body.length);
  out.set(header, 0);
  out.set(body, header.length);
  return out;
}

const RESULT_MAGIC = 0x58535846; // "FXSX"
const ERROR_MAGIC = 0x52455846; // "FXER"

function parseLosses(json: string): ConversionLoss[] {
  if (json === "") {
    return [];
  }
  const parsed: unknown = JSON.parse(json);
  if (!Array.isArray(parsed)) {
    return [];
  }
  return parsed.filter(
    (entry): entry is ConversionLoss =>
      typeof entry === "object" && entry !== null && typeof (entry as ConversionLoss).kind === "string",
  );
}

/**
 * Write `content` as a schematic file in `format`, converted to `targetDataVersion` first (0 or the canonical
 * version: no conversion). Returns the file and what converting down lost or approximated (empty when nothing was).
 */
export async function exportSchematic(
  content: SchematicContent,
  format: SchematicFileFormat,
  targetDataVersion: number,
): Promise<{ bytes: Uint8Array; losses: ConversionLoss[] }> {
  const input = encodeExportInput(content);
  const exports = await instantiate();
  const ptr = exports.schematic_alloc(input.length);
  new Uint8Array(exports.memory.buffer, ptr, input.length).set(input);
  try {
    exports.schematic_export(ptr, input.length, FORMAT_CODE[format], targetDataVersion, Date.now());
  } catch (error) {
    // A trap (a panic in the module aborts): this instance is dropped with it.
    const detail = error instanceof Error ? error.message : String(error);
    throw new Error(`The schematic module failed while exporting (${detail}).`);
  }
  const out = new Uint8Array(
    exports.memory.buffer,
    exports.schematic_result_ptr(),
    exports.schematic_result_len(),
  ).slice();
  const view = new DataView(out.buffer);
  const magic = out.length >= 4 ? view.getUint32(0, true) : 0;
  if (magic === ERROR_MAGIC) {
    throw new Error(new TextDecoder().decode(out.subarray(4)));
  }
  if (magic !== RESULT_MAGIC || out.length < 8) {
    throw new Error("The schematic module returned an unexpected result.");
  }
  const lossLength = view.getUint32(4, true);
  const losses = parseLosses(new TextDecoder().decode(out.subarray(8, 8 + lossLength)));
  return { bytes: out.subarray(8 + Math.ceil(lossLength / 4) * 4), losses };
}
