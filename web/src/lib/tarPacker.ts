export interface SubAppHint {
  path: string;
  label: string;
}

export interface PackedDrop {
  blob: Blob;
  filename: string;
  fileCount: number;
  skippedCount: number;
  totalBytes: number;
  rootName: string;
  isArchivePassthrough: boolean;
  subAppHints?: SubAppHint[];
}

const IGNORED_DIRS = new Set([
  "node_modules",
  ".git",
  "target",
  ".next",
  ".nuxt",
  ".svelte-kit",
  ".venv",
  "venv",
  "__pycache__",
  ".cache",
  ".turbo",
]);

const IGNORED_FILES = new Set([".DS_Store", "Thumbs.db", "desktop.ini"]);
const ARCHIVE_RE = /\.(zip|tar\.gz|tgz|tar)$/i;
const MAX_UPLOAD_BYTES = 140 * 1024 * 1024;

function shouldSkipPath(relPath: string): boolean {
  const parts = relPath.split("/").filter(Boolean);
  if (parts.length === 0) return true;
  const last = parts[parts.length - 1];
  if (IGNORED_FILES.has(last)) return true;
  for (let i = 0; i < parts.length - 1; i++) {
    if (IGNORED_DIRS.has(parts[i])) return true;
  }
  return false;
}

function writeOctal(buf: Uint8Array, offset: number, length: number, value: number) {
  const str = value.toString(8).padStart(length - 1, "0");
  for (let i = 0; i < length - 1; i++) {
    buf[offset + i] = str.charCodeAt(i);
  }
  buf[offset + length - 1] = 0;
}

function writeAscii(buf: Uint8Array, offset: number, length: number, text: string) {
  const enc = new TextEncoder().encode(text);
  const n = Math.min(enc.length, length);
  buf.set(enc.subarray(0, n), offset);
}

function splitUstarPath(path: string): { name: string; prefix: string } {
  const clean = path.replace(/^\/+/, "");
  const enc = new TextEncoder().encode(clean);
  if (enc.length <= 100) {
    return { name: clean, prefix: "" };
  }
  const idx = clean.indexOf("/");
  if (idx > 0) {
    for (let i = clean.length - 1; i > 0; i--) {
      if (clean[i] === "/") {
        const prefix = clean.slice(0, i);
        const name = clean.slice(i + 1);
        if (prefix.length <= 155 && name.length <= 100) {
          return { name, prefix };
        }
      }
    }
  }
  return { name: clean.slice(-100), prefix: "" };
}

function createTarHeader(path: string, size: number, mtimeSec: number): Uint8Array {
  const hdr = new Uint8Array(512);
  const { name, prefix } = splitUstarPath(path);
  writeAscii(hdr, 0, 100, name);
  writeOctal(hdr, 100, 8, 0o644);
  writeOctal(hdr, 108, 8, 0);
  writeOctal(hdr, 116, 8, 0);
  writeOctal(hdr, 124, 12, size);
  writeOctal(hdr, 136, 12, mtimeSec);
  // Checksum field filled with spaces before calculation
  hdr.fill(32, 148, 156);
  hdr[156] = "0".charCodeAt(0);
  writeAscii(hdr, 257, 6, "ustar");
  hdr[263] = "0".charCodeAt(0);
  hdr[264] = "0".charCodeAt(0);
  if (prefix) {
    writeAscii(hdr, 345, 155, prefix);
  }
  let sum = 0;
  for (let i = 0; i < 512; i++) sum += hdr[i];
  const chk = sum.toString(8).padStart(6, "0");
  writeAscii(hdr, 148, 6, chk);
  hdr[154] = 0;
  hdr[155] = 32;
  return hdr;
}

const IGNORED_SUBAPP_HINTS = new Set([
  ...IGNORED_DIRS,
  "dist",
  "build",
  "out",
  "vendor",
  "firmware",
  "docs",
  "deploy",
  "migrations",
  "scripts",
  "tests",
]);

function detectSubAppHints(relPaths: string[]): SubAppHint[] {
  const partsList = relPaths.map((p) => p.split("/").filter(Boolean)).filter((p) => p.length > 0);
  if (partsList.length === 0) return [];

  // Unwrap a single common top-level wrapper folder (e.g. dropped "KVDigitalID/...")
  const firstSegment = partsList[0][0];
  const allShareWrapper =
    partsList.every((p) => p.length > 1 && p[0] === firstSegment);
  const normalized = allShareWrapper ? partsList.map((p) => p.slice(1)) : partsList;

  const rootFiles = new Set(
    normalized.filter((p) => p.length === 1).map((p) => p[0].toLowerCase())
  );
  const hasRootMarker =
    rootFiles.has("dockerfile") ||
    rootFiles.has("package.json") ||
    rootFiles.has("cargo.toml") ||
    rootFiles.has("go.mod") ||
    rootFiles.has("requirements.txt") ||
    rootFiles.has("pyproject.toml") ||
    rootFiles.has("composer.json") ||
    rootFiles.has("artisan") ||
    rootFiles.has("index.php") ||
    Array.from(rootFiles).some((f) => f.endsWith(".html"));

  if (hasRootMarker) return [];

  const dirFiles = new Map<string, Set<string>>();
  for (const parts of normalized) {
    if (parts.length === 2) {
      const dir = parts[0];
      if (dir.startsWith(".") || IGNORED_SUBAPP_HINTS.has(dir.toLowerCase())) continue;
      if (!dirFiles.has(dir)) dirFiles.set(dir, new Set());
      dirFiles.get(dir)!.add(parts[1].toLowerCase());
    }
  }

  const hints: SubAppHint[] = [];
  for (const [dir, files] of dirFiles.entries()) {
    let label = "";
    if (files.has("dockerfile")) label = "Dockerfile";
    else if (files.has("cargo.toml")) label = "Rust";
    else if (files.has("package.json")) label = "Node / JS";
    else if (files.has("go.mod")) label = "Go";
    else if (files.has("requirements.txt") || files.has("pyproject.toml")) label = "Python";
    else if (files.has("composer.json") || files.has("artisan") || files.has("index.php")) label = "PHP";
    else if (files.has("index.html")) label = "Static HTML";
    if (label) {
      hints.push({ path: dir, label });
    }
  }
  return hints.sort((a, b) => a.path.localeCompare(b.path));
}

async function packEntriesToTarGz(
  entries: { relPath: string; file: File }[],
  rootName: string,
  skippedCount: number
): Promise<PackedDrop> {
  if (entries.length === 0) {
    throw new Error("No deployable source files found in selection.");
  }

  const subAppHints = detectSubAppHints(entries.map((e) => e.relPath));

  let totalBytes = 0;
  const chunks: Uint8Array[] = [];
  for (const item of entries) {
    totalBytes += item.file.size;
    if (totalBytes > MAX_UPLOAD_BYTES) {
      throw new Error("Bundle exceeds 140 MB unpacked upload limit.");
    }
    const bytes = new Uint8Array(await item.file.arrayBuffer());
    const mtime = Math.floor((item.file.lastModified || Date.now()) / 1000);
    chunks.push(createTarHeader(item.relPath, bytes.length, mtime));
    if (bytes.length > 0) {
      chunks.push(bytes);
      const rem = bytes.length % 512;
      if (rem !== 0) {
        chunks.push(new Uint8Array(512 - rem));
      }
    }
  }
  // End-of-archive marker (two 512-byte zero blocks)
  chunks.push(new Uint8Array(1024));

  const tarBlob = new Blob(chunks as BlobPart[], { type: "application/x-tar" });
  const safeRoot = rootName.replace(/[^a-zA-Z0-9._-]/g, "-") || "drop-bundle";

  if (typeof CompressionStream !== "undefined") {
    const gzStream = tarBlob.stream().pipeThrough(new CompressionStream("gzip"));
    const gzBlob = await new Response(gzStream).blob();
    return {
      blob: gzBlob,
      filename: `${safeRoot}.tar.gz`,
      fileCount: entries.length,
      skippedCount,
      totalBytes,
      rootName,
      isArchivePassthrough: false,
      subAppHints,
    };
  }

  return {
    blob: tarBlob,
    filename: `${safeRoot}.tar`,
    fileCount: entries.length,
    skippedCount,
    totalBytes,
    rootName,
    isArchivePassthrough: false,
    subAppHints,
  };
}

interface FsEntry {
  isFile: boolean;
  isDirectory: boolean;
  name: string;
  file?: (cb: (f: File) => void, err?: (e: unknown) => void) => void;
  createReader?: () => { readEntries: (cb: (entries: FsEntry[]) => void, err?: (e: unknown) => void) => void };
}

async function readFileFromEntry(entry: FsEntry): Promise<File> {
  return new Promise((resolve, reject) => {
    if (!entry.file) {
      reject(new Error("Missing file reader"));
      return;
    }
    entry.file(resolve, reject);
  });
}

async function readAllDirectoryEntries(entry: FsEntry): Promise<FsEntry[]> {
  if (!entry.createReader) return [];
  const reader = entry.createReader();
  const all: FsEntry[] = [];
  while (true) {
    const batch = await new Promise<FsEntry[]>((resolve, reject) => {
      reader.readEntries(resolve, reject);
    });
    if (batch.length === 0) break;
    all.push(...batch);
  }
  return all;
}

async function walkEntry(
  entry: FsEntry,
  prefix: string,
  out: { relPath: string; file: File }[],
  counters: { skipped: number }
): Promise<void> {
  const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
  if (entry.isDirectory) {
    if (IGNORED_DIRS.has(entry.name)) {
      counters.skipped += 1;
      return;
    }
    const children = await readAllDirectoryEntries(entry);
    for (const child of children) {
      await walkEntry(child, rel, out, counters);
    }
    return;
  }
  if (entry.isFile) {
    if (shouldSkipPath(rel)) {
      counters.skipped += 1;
      return;
    }
    const f = await readFileFromEntry(entry);
    out.push({ relPath: rel, file: f });
  }
}

export async function packDataTransfer(dt: DataTransfer): Promise<PackedDrop> {
  const items = Array.from(dt.items || []);
  const fsEntries = items
    .map(
      (item) =>
        (item as DataTransferItem & { webkitGetAsEntry?: () => unknown }).webkitGetAsEntry?.() as
          | FsEntry
          | null
          | undefined
    )
    .filter((e): e is FsEntry => Boolean(e));

  if (fsEntries.length === 1 && fsEntries[0].isFile && ARCHIVE_RE.test(fsEntries[0].name)) {
    const file = await readFileFromEntry(fsEntries[0]);
    if (file.size > MAX_UPLOAD_BYTES) {
      throw new Error("Archive exceeds 140 MB upload limit.");
    }
    return {
      blob: file,
      filename: file.name,
      fileCount: 1,
      skippedCount: 0,
      totalBytes: file.size,
      rootName: file.name.replace(ARCHIVE_RE, ""),
      isArchivePassthrough: true,
    };
  }

  if (fsEntries.length > 0) {
    const out: { relPath: string; file: File }[] = [];
    const counters = { skipped: 0 };
    for (const entry of fsEntries) {
      await walkEntry(entry, "", out, counters);
    }
    const rootName = fsEntries[0].name.replace(ARCHIVE_RE, "") || "project";
    return packEntriesToTarGz(out, rootName, counters.skipped);
  }

  if (dt.files && dt.files.length > 0) {
    return packFileList(dt.files);
  }
  throw new Error("Drop a project folder or a .zip / .tar.gz archive.");
}

export async function packFileList(files: FileList): Promise<PackedDrop> {
  const arr = Array.from(files);
  if (arr.length === 0) {
    throw new Error("No files selected.");
  }
  if (arr.length === 1 && ARCHIVE_RE.test(arr[0].name)) {
    const file = arr[0];
    if (file.size > MAX_UPLOAD_BYTES) {
      throw new Error("Archive exceeds 140 MB upload limit.");
    }
    return {
      blob: file,
      filename: file.name,
      fileCount: 1,
      skippedCount: 0,
      totalBytes: file.size,
      rootName: file.name.replace(ARCHIVE_RE, ""),
      isArchivePassthrough: true,
    };
  }

  const out: { relPath: string; file: File }[] = [];
  let skipped = 0;
  let rootName = "project";

  for (const f of arr) {
    const rel = ((f as File & { webkitRelativePath?: string }).webkitRelativePath || f.name).replace(/^\/+/, "");
    if (rootName === "project" && rel.includes("/")) {
      rootName = rel.split("/")[0];
    }
    if (shouldSkipPath(rel)) {
      skipped += 1;
      continue;
    }
    out.push({ relPath: rel, file: f });
  }

  return packEntriesToTarGz(out, rootName, skipped);
}
