// Where a browser product's saves rest. The product module's file system is
// in memory, so `mountSaves` mounts one directory of it whose files outlive
// the page: they are in memory for reading, and what the Engine makes
// lasting there goes to the origin's private file system (OPFS), through
// access handles that write and flush within the call. The Engine's stores
// (`csharp-engine-services/src/persistence.rs`) decide everything about a
// save and write files there as on a desktop disk; nothing here knows what
// a save is.
//
// OPFS opens a file only asynchronously, and a product may save under a new
// name in any call, so the files are kept in one log that is open from the
// start: a record for each file put in place and for each removed, the
// latest of a path standing. There are two log files, the second for
// rewriting the first without its dead records.

// A record: its header, the path and the file's bytes. The first byte says
// that the rest is there: a synced file's record is flushed before it is set.
const RECORD = 16;
// A log file starts with its generation; the greater one is the log.
const START = 8;
const COMPLETE = 1;
const [PUT, REMOVED] = [0, 1];
// The log is rewritten when more than this, and more than what stands, is dead.
const DEAD_BYTES = 16 * 1024 * 1024;
// How long a start waits for another page's hold on the files to end. A
// page that is reloaded lets go of them some milliseconds after its
// successor starts.
const HELD_MS = 2000;
// What the browser says of a file another page has open.
const HELD = 'NoModificationAllowedError';

const text = new TextDecoder();
const encoder = new TextEncoder();

/// The log over two open access handles.
export class SaveLog {
    #logs;
    #current;
    #generation;
    #end;
    #deadBytes;
    // Each standing file's record: where its bytes are, how many they are,
    // and the record's whole size.
    #records = new Map();
    // What those records come to.
    #standing = 0;
    // The other log may have the greater generation, though it is not in use.
    #contested = false;

    /// `logs` are two `FileSystemSyncAccessHandle`s, or what stands in for
    /// them where the browser gives none (`refusing`).
    constructor(logs, deadBytes = DEAD_BYTES) {
        this.#logs = logs;
        this.#deadBytes = deadBytes;
        const generations = logs.map(generationOf);
        this.#current = generations[1] > generations[0] ? 1 : 0;
        this.#generation = generations[this.#current];
    }

    get #log() {
        return this.#logs[this.#current];
    }

    /// Reads the log: every standing file's path and bytes. A record that
    /// was being written when the machine stopped ends it.
    read() {
        const log = this.#log;
        const bytes = new Uint8Array(log.getSize());
        log.read(bytes, { at: 0 });
        const view = new DataView(bytes.buffer);
        let at = START;
        while (at + RECORD <= bytes.length && bytes[at] === COMPLETE) {
            const [pathBytes, bodyBytes] = [view.getUint32(at + 4, true), view.getFloat64(at + 8, true)];
            const body = at + RECORD + pathBytes;
            if (!(body + bodyBytes <= bytes.length)) break;
            const path = text.decode(bytes.subarray(at + RECORD, body));
            this.#stand(path, bytes[at + 1] === PUT ? { at: body, length: bodyBytes, size: body + bodyBytes - at } : undefined);
            at = body + bodyBytes;
        }
        this.#end = at;
        return [...this.#records].map(([path, record]) => [path, bytes.slice(record.at, record.at + record.length)]);
    }

    /// Puts a file in place, or fails and leaves the log as it was. The
    /// next `flush` makes it lasting; until then a machine that stops may
    /// leave a `synced` file's record out, but never half of it.
    put(path, body, synced) {
        this.#append(PUT, path, body, synced);
    }

    /// Takes a file away, when the log has it.
    remove(path) {
        if (this.#records.has(path)) this.#append(REMOVED, path, new Uint8Array(0), false);
    }

    /// Everything the log took is in storage when this returns.
    flush() {
        this.#log.flush();
    }

    #append(kind, path, body, synced) {
        this.#settle();
        const log = this.#log;
        // What an append that failed left past the end is not a record.
        if (log.getSize() > this.#end) log.truncate(this.#end);
        const at = this.#end;
        const name = encoder.encode(path);
        const head = record(kind, name, body.length, !synced);
        write(log, head, at);
        write(log, body, at + head.length);
        if (synced) {
            log.flush();
            write(log, Uint8Array.of(COMPLETE), at);
        }
        const size = head.length + body.length;
        this.#end = at + size;
        this.#stand(path, kind === PUT ? { at: at + head.length, length: body.length, size } : undefined);
        this.#rewrite();
    }

    #stand(path, record) {
        this.#standing += (record?.size ?? 0) - (this.#records.get(path)?.size ?? 0);
        if (record) this.#records.set(path, record);
        else this.#records.delete(path);
    }

    // A rewrite that failed in its last write may have left a log that the
    // next page would read in place of this one. It has every save so far;
    // no other is taken until it is gone.
    #settle() {
        if (!this.#contested) return;
        const other = this.#logs[1 - this.#current];
        other.truncate(0);
        other.flush();
        this.#contested = false;
    }

    // Copies what stands to the other file once most of the log is dead.
    // The new generation is written last and makes the copy the log, so a
    // stop or a failure on the way leaves the old log standing, and the next
    // append tries again.
    #rewrite() {
        if (this.#end - this.#standing <= Math.max(this.#standing, this.#deadBytes)) return;
        const from = this.#log;
        const to = this.#logs[1 - this.#current];
        const records = new Map();
        let at = START;
        try {
            to.truncate(0);
            for (const [path, { at: start, length, size }] of this.#records) {
                const head = record(PUT, encoder.encode(path), length, true);
                const body = new Uint8Array(length);
                from.read(body, { at: start });
                write(to, head, at);
                write(to, body, at + head.length);
                records.set(path, { at: at + head.length, length, size });
                at += size;
            }
            to.flush();
            const generation = new Uint8Array(START);
            new DataView(generation.buffer).setFloat64(0, this.#generation + 1, true);
            this.#contested = true;
            write(to, generation, 0);
        } catch (error) {
            console.warn(`the saves' log was not rewritten: ${error}`);
            return;
        }
        [this.#current, this.#generation, this.#end, this.#records] = [1 - this.#current, this.#generation + 1, at, records];
        this.#contested = false;
        try {
            // Until the generation is in storage the old log may be needed.
            to.flush();
            from.truncate(0);
        } catch (error) {
            console.warn(`the saves' old log was not cleared: ${error}`);
        }
    }
}

function generationOf(log) {
    if (log.getSize() < START) return 0;
    const view = new DataView(new ArrayBuffer(START));
    log.read(new Uint8Array(view.buffer), { at: 0 });
    return view.getFloat64(0, true);
}

function record(kind, name, bodyBytes, complete) {
    const head = new Uint8Array(RECORD + name.length);
    const view = new DataView(head.buffer);
    head[0] = complete ? COMPLETE : 0;
    head[1] = kind;
    view.setUint32(4, name.length, true);
    view.setFloat64(8, bodyBytes, true);
    head.set(name, RECORD);
    return head;
}

// Storage that runs out may take part of a write and say so by its count.
function write(log, bytes, at) {
    if (log.write(bytes, { at }) !== bytes.length) throw new DOMException('the browser gave the saves no more room', 'QuotaExceededError');
}

/// In place of an access handle the browser did not give: what is stored is
/// read, and nothing is written.
function refusing(bytes, reason) {
    const refuse = () => {
        throw reason;
    };
    return { getSize: () => bytes.length, read: (into, { at }) => into.set(bytes.subarray(at, at + into.length)), write: refuse, truncate: refuse, flush: refuse };
}

async function contents(file) {
    return new Uint8Array(await (await file.getFile()).arrayBuffer());
}

/// Opens the saves of the product `id`. Products of one origin keep theirs
/// apart. One page at a time may write a product's: a second page starts
/// from what is there, and each of its saves fails, so neither page's are
/// lost unsaid. So does each save of a page whose browser gives it no
/// storage, or cannot read what is there, which stays as it is. `lasting`
/// is whether this page's saves are kept at all.
export async function openSaves(id) {
    let logs;
    let lasting = true;
    try {
        const root = await navigator.storage.getDirectory();
        const saves = await root.getDirectoryHandle('rusty-saves', { create: true });
        const directory = await saves.getDirectoryHandle(encodeURIComponent(id), { create: true });
        const files = [await directory.getFileHandle('0', { create: true }), await directory.getFileHandle('1', { create: true })];
        for (const until = performance.now() + HELD_MS; !logs;) {
            const opened = [];
            try {
                for (const file of files) opened.push(await file.createSyncAccessHandle());
                logs = opened;
            } catch (error) {
                for (const handle of opened) handle.close();
                if (error.name !== HELD) throw error;
                if (performance.now() > until) {
                    console.warn('another page of this product is open and holds its saves: nothing this page saves will be kept');
                    logs = [refusing(await contents(files[0]), error), refusing(await contents(files[1]), error)];
                    lasting = false;
                } else await new Promise((resolve) => setTimeout(resolve, 20));
            }
        }
        return replayed(logs, lasting);
    } catch (error) {
        console.warn(`the browser gives this page no storage, and nothing it saves will be kept: ${error}`);
        for (const log of logs ?? []) log.close?.();
        return replayed([0, 1].map(() => refusing(new Uint8Array(0), error)), false);
    }
}

function replayed(logs, lasting) {
    const log = new SaveLog(logs);
    return { log, files: log.read(), lasting };
}

// Emscripten's error numbers (WASI's), which its C library puts in words.
const ERRNO = { [HELD]: 10 /* EBUSY */, QuotaExceededError: 51 /* ENOSPC */ };
const EIO = 29;

/// Mounts opened saves at `root` in the module's file system `FS`. The mount
/// is Emscripten's in-memory file system, where a file is lasting from the
/// moment it is renamed to its name, which is how the Engine replaces each
/// of its files. As on a disk, a file synced before its rename is never
/// found half written, and the rename is in storage once the directory is
/// synced. A storage failure is the file call's error, and changes nothing
/// here.
export function mountSaves(FS, root, { log, files }) {
    const { MEMFS } = FS.filesystems;
    const lasting = (call) => {
        try {
            call();
            return 0;
        } catch (error) {
            console.warn(`a save was not stored: ${error}`);
            throw new FS.ErrnoError(ERRNO[error.name] ?? EIO);
        }
    };
    const synced = new WeakSet();
    const pathOf = (directory, name) => `${FS.getPath(directory)}/${name}`.slice(root.length + 1);
    const directoryNode = {
        ...MEMFS.node_ops,
        mknod: (parent, name, mode, device) => own(MEMFS.createNode(parent, name, mode, device)),
        rename(file, to, name) {
            lasting(() => log.put(pathOf(to, name), MEMFS.getFileDataAsTypedArray(file), synced.has(file)));
            const replaced = to.contents[name];
            MEMFS.node_ops.rename(file, to, name);
            // Emscripten would keep the file that was renamed over.
            if (replaced) FS.destroyNode(replaced);
        },
        unlink(parent, name) {
            lasting(() => log.remove(pathOf(parent, name)));
            MEMFS.node_ops.unlink(parent, name);
        },
    };
    const directoryStream = { llseek: MEMFS.stream_ops.llseek, fsync: () => lasting(() => log.flush()) };
    const fileStream = { ...MEMFS.stream_ops, fsync: ({ node }) => (synced.add(node), 0) };
    function own(node) {
        if (FS.isDir(node.mode)) {
            [node.node_ops, node.stream_ops] = [directoryNode, directoryStream];
            // Emscripten's table of entries is a plain object, where a file
            // named `constructor` seems to be there already.
            node.contents = Object.create(null);
        } else node.stream_ops = fileStream;
        return node;
    }
    FS.mkdirTree(root);
    FS.mount({ mount: (mount) => own(MEMFS.mount(mount)) }, {}, root);
    for (const [path, bytes] of files) {
        const at = `${root}/${path}`;
        FS.mkdirTree(at.slice(0, at.lastIndexOf('/')));
        FS.writeFile(at, bytes);
    }
}
