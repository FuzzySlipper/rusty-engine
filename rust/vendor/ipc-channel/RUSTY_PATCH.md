# ipc-channel patch

Source: crates.io `ipc-channel` 0.23.1, https://github.com/servo/ipc-channel
License: MIT OR Apache-2.0. The integration tests, their helper program and the
benches are left out, with their entries in `Cargo.toml`.

## A set of receivers goes while its senders do (Engine #12881)

On Windows, dropping a receiver set cancels the reads it has in flight and
fetches their completion packets. A read that had just finished, because its
sender closed, cannot be cancelled. 0.23.1 then forgot that receiver but still
fetched its packet, and panicked: "Windows IPC ReceiverSet got notification for
a receiver it doesn't know about". The second panic, in the drop of the other
receivers, aborted the process.

Servo drops such sets as it shuts down: its router's and its resource
threads'. The router holds a receiver for the body of each request the page
sends, so a window that closed while a POST was ending could end the game as a
crash, and its supervisor started it again.

`src/platform/windows/mod.rs` (`MessageReader::issue_async_cancel`): a receiver
in a set stays in it until its packet is fetched, also when its read cannot be
cancelled any more.

Servo has met it too, https://github.com/servo/servo/issues/37187. 0.23.2 still
has the fault.

## When the copy goes

When Servo takes an ipc-channel release that has the change. Keep the version
at the one Servo asks for.
