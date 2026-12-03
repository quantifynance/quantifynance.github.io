// Where fetched data is kept: a folder the user picks (Chrome, Edge) or the
// browser's private file storage (OPFS). Both are a FileSystemDirectoryHandle.
// The chosen folder's handle is remembered in IndexedDB; the browser asks
// again for access after a restart unless the user allowed it permanently.

export type Files = { kind: "folder" | "browser"; name: string; read(file: string): Promise<string | null>; write(file: string, text: string): Promise<void>; list(): Promise<string[]> };

type Dir = FileSystemDirectoryHandle & {
  queryPermission?(o: { mode: "readwrite" }): Promise<PermissionState>;
  requestPermission?(o: { mode: "readwrite" }): Promise<PermissionState>;
  values(): AsyncIterable<FileSystemHandle>;
};

function wrap(dir: Dir, kind: Files["kind"]): Files {
  return {
    kind,
    name: kind === "folder" ? dir.name : "this browser",
    async read(file) {
      try {
        return await (await (await dir.getFileHandle(file)).getFile()).text();
      } catch {
        return null;
      }
    },
    async write(file, text) {
      const w = await (await dir.getFileHandle(file, { create: true })).createWritable();
      await w.write(text);
      await w.close();
    },
    async list() {
      const out: string[] = [];
      for await (const h of dir.values()) if (h.kind === "file") out.push(h.name);
      return out;
    },
  };
}

function idb<T>(op: (s: IDBObjectStore) => IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    const open = indexedDB.open("quantifynance", 1);
    open.onupgradeneeded = () => open.result.createObjectStore("kv");
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const r = op(open.result.transaction("kv", "readwrite").objectStore("kv"));
      r.onsuccess = () => resolve(r.result);
      r.onerror = () => reject(r.error);
    };
  });
}

export const canPickFolder = () => typeof (window as { showDirectoryPicker?: unknown }).showDirectoryPicker === "function";

export async function browserFiles(): Promise<Files | null> {
  try {
    return wrap((await navigator.storage.getDirectory()) as Dir, "browser");
  } catch {
    return null;
  }
}

/** The remembered folder if access is still granted, else null (`needsGrant` tells whether one is remembered). */
export async function rememberedFolder(): Promise<{ files: Files | null; needsGrant: string | null }> {
  try {
    const dir = (await idb((s) => s.get("folder"))) as Dir | undefined;
    if (!dir) return { files: null, needsGrant: null };
    if ((await dir.queryPermission?.({ mode: "readwrite" })) === "granted") return { files: wrap(dir, "folder"), needsGrant: null };
    return { files: null, needsGrant: dir.name };
  } catch {
    return { files: null, needsGrant: null };
  }
}

/** Needs a click (user gesture): pick a new folder, or re-grant the remembered one. */
export async function pickFolder(reuse: boolean): Promise<Files> {
  let dir = reuse ? ((await idb((s) => s.get("folder"))) as Dir | undefined) : undefined;
  if (dir && (await dir.requestPermission?.({ mode: "readwrite" })) !== "granted") dir = undefined;
  if (!dir) {
    dir = (await (window as unknown as { showDirectoryPicker(o: object): Promise<Dir> }).showDirectoryPicker({ id: "quantifynance", mode: "readwrite" })) as Dir;
    await idb((s) => s.put(dir, "folder"));
  }
  return wrap(dir, "folder");
}

export async function forgetFolder() {
  await idb((s) => s.delete("folder"));
}
