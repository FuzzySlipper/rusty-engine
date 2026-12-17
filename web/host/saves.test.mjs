// node --test web/host/saves.test.mjs: the saves' log, on stand-ins for the
// browser's access handles.
import assert from 'node:assert/strict';
import test from 'node:test';

import { SaveLog, openSaves } from './saves.mjs';

// An access handle over bytes in memory. `flushed` is the file as the last
// flush left it; `room` is how far the browser lets it grow.
function handle() {
    let bytes = new Uint8Array(0);
    const file = {
        flushed: bytes,
        room: Infinity,
        getSize: () => bytes.length,
        read: (into, { at }) => into.set(bytes.subarray(at, at + into.length)),
        write(from, { at }) {
            const taken = from.subarray(0, Math.max(0, Math.min(from.length, file.room - at)));
            if (at + taken.length > bytes.length) file.truncate(at + taken.length);
            bytes.set(taken, at);
            return taken.length;
        },
        truncate(size) {
            const next = new Uint8Array(size);
            next.set(bytes.subarray(0, size));
            bytes = next;
        },
        flush: () => {
            file.flushed = bytes.slice();
        },
        image: () => bytes.slice(),
        become: (image) => {
            bytes = image.slice();
        },
    };
    return file;
}

const body = (text) => new TextEncoder().encode(text);
const standing = (logs) => Object.fromEntries(new SaveLog(logs).read().map(([path, bytes]) => [path, new TextDecoder().decode(bytes)]));
function open(logs, deadBytes) {
    const log = new SaveLog(logs, deadBytes);
    log.read();
    return log;
}

test('the next page reads the latest of each file and none that was removed', () => {
    const logs = [handle(), handle()];
    const log = open(logs);
    log.put('saves/one', body('first'), true);
    log.put('saves/two', body(''), false);
    log.put('saves/one', body('second'), true);
    log.put('gone', body('x'), true);
    log.remove('gone');
    log.remove('never there');
    assert.deepEqual(standing(logs), { 'saves/one': 'second', 'saves/two': '' });
    open(logs).put('saves/two', body('later'), true);
    assert.deepEqual(standing(logs), { 'saves/one': 'second', 'saves/two': 'later' });
});

test('a synced file is whole in storage, and one cut off leaves the file before it', () => {
    const logs = [handle(), handle()];
    const log = open(logs);
    log.put('slot', body('before'), true);
    log.flush();
    const { flushed } = logs[0];
    log.put('slot', body('after'), true);
    // The machine stops before the record is marked whole.
    const unmarked = logs[0].flushed;
    logs[0].become(unmarked);
    assert.deepEqual(standing(logs), { slot: 'before' });
    // It stops while the record is being written.
    logs[0].become(unmarked.subarray(0, flushed.length + 7));
    assert.deepEqual(standing(logs), { slot: 'before' });
    // The record after a cut is read, whatever the cut left behind.
    logs[0].become(unmarked);
    open(logs).put('s', body(''), true);
    assert.deepEqual(standing(logs), { slot: 'before', s: '' });
});

test('storage that runs out fails the save and keeps what was saved', () => {
    const logs = [handle(), handle()];
    const log = open(logs);
    log.put('slot', body('kept'), true);
    logs[0].room = logs[0].getSize() + 20;
    assert.throws(() => log.put('slot', body('too long for the room left'), true), { name: 'QuotaExceededError' });
    assert.deepEqual(standing(logs), { slot: 'kept' });
    logs[0].room = Infinity;
    log.put('other', body('fits'), true);
    assert.deepEqual(standing(logs), { slot: 'kept', other: 'fits' });
});

test('a log of mostly dead records is rewritten, and a stop on the way loses nothing', () => {
    const logs = [handle(), handle()];
    const log = open(logs, 200);
    log.put('still', body('here'), true);
    for (let save = 0; save < 100; save += 1) log.put('slot', body(`save ${save}`), true);
    assert.deepEqual(standing(logs), { still: 'here', slot: 'save 99' });
    assert.ok(logs[0].getSize() + logs[1].getSize() < 1000, 'the dead records are gone');
    // Without room for the copy the log goes on growing where it is.
    const other = logs[0].getSize() ? logs[1] : logs[0];
    other.room = 10;
    const warn = console.warn;
    console.warn = () => {};
    for (let save = 0; save < 100; save += 1) log.put('slot', body(`again ${save}`), true);
    console.warn = warn;
    assert.deepEqual(standing(logs), { still: 'here', slot: 'again 99' });
});

// Every call a rewrite makes on either log, failing in turn, before it takes
// effect and after: whatever a later put says was saved, the next page reads.
test('a rewrite that fails anywhere hides no later save from the next page', () => {
    const warn = console.warn;
    console.warn = () => {};
    const calls = ['truncate', 'write', 'flush', 'read'];
    let failed = 0;
    for (const which of [0, 1]) {
        for (const call of calls) {
            for (const after of [false, true]) {
                for (let nth = 0; nth < 12; nth += 1) {
                    for (const times of [1, 4]) {
                        const logs = [handle(), handle()];
                        const log = open(logs, 100);
                        log.put('slot', body('x'.repeat(40)), true);
                        log.put('slot', body('x'.repeat(40)), true);
                        const real = logs[which][call];
                        let count = 0;
                        logs[which][call] = (...given) => {
                            const fails = count >= nth && count < nth + times;
                            count += 1;
                            if (fails && !after) throw new Error('the disk failed');
                            const result = real(...given);
                            if (fails) throw new Error('the disk failed');
                            return result;
                        };
                        for (const next of ['y'.repeat(40), 'z'.repeat(200), 'w'.repeat(50), 'v'.repeat(50), 'u'.repeat(300)]) {
                            try {
                                log.put('slot', body(next), true);
                                log.flush();
                            } catch {
                                failed += 1;
                                continue;
                            }
                            // The page closes, or the machine stops.
                            for (const images of [logs.map((each) => each.image()), logs.map((each) => each.flushed)]) {
                                const fresh = images.map((image) => {
                                    const each = handle();
                                    each.become(image);
                                    return each;
                                });
                                assert.deepEqual(standing(fresh), { slot: next }, `${call} ${nth} of log ${which}, ${times} times, after ${after}`);
                            }
                        }
                    }
                }
            }
        }
    }
    console.warn = warn;
    assert.ok(failed > 0);
});

test('storage that cannot be read starts the page without saves and is left as it is', async () => {
    const logs = [handle(), handle()];
    open(logs).put('slot', body('kept'), true);
    const before = logs[0].flushed;
    const { read } = logs[0];
    const failure = new Error('the disk failed');
    let closed = 0;
    for (const log of logs) log.close = () => (closed += 1);
    const directory = {
        getDirectoryHandle: async () => directory,
        getFileHandle: async (name) => ({ createSyncAccessHandle: async () => logs[Number(name)] }),
    };
    const navigator = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
    Object.defineProperty(globalThis, 'navigator', { value: { storage: { getDirectory: async () => directory } }, configurable: true });
    const warn = console.warn;
    console.warn = () => {};
    try {
        // The first read is the generation's, the second the records'.
        for (const reads of [0, 1]) {
            let left = reads;
            logs[0].read = (into, at) => {
                if (left-- === 0) throw failure;
                return read(into, at);
            };
            closed = 0;
            const { log, files, lasting } = await openSaves('product');
            assert.deepEqual([files, lasting], [[], false]);
            assert.equal(closed, 2);
            assert.throws(() => log.put('slot', body('lost'), true), failure);
        }
    } finally {
        console.warn = warn;
        Object.defineProperty(globalThis, 'navigator', navigator);
    }
    logs[0].read = read;
    assert.deepEqual(logs[0].flushed, before);
    assert.deepEqual(standing(logs), { slot: 'kept' });
});
