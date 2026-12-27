# servo-script patch

Source: crates.io `servo-script` 0.7.0, https://github.com/servo/servo/tree/v0.7.0/components/script
License: MPL-2.0. The desktop pack ships this modified source in
`share/third-party/servo-script`.

Engine #10389 changes `event_loop/svg_font.rs`: the SVG font resolver caches
each font's face (its data and index) rather than its `fontdb::ID`, and finds
or loads that face in the database it is given.

Servo draws an inline `<svg>` by rasterizing its serialized markup, and every
parse starts from an empty font database. 0.7.0 cached the ID a font got in
the first parse, which in any later parse names no face or another one, so
text in a font that had drawn once was missing when the picture was redrawn
or another `<svg>` used it.

Engine #10397 changes `dom/element/focus.rs`: an element inside an inline
`<svg>` counts as rendered for focus when the `<svg>` that draws it has a
layout box and neither it nor an SVG ancestor has a `display="none"`
attribute. Its own computed `display` is `none` (nothing inside the picture
gets a box), so 0.7.0 refused it as a focusable area: a `<g tabindex="0">`
took focus neither from `focus()` nor from Tab.

Engine #10401 changes `dom/document/document_event_handler.rs`: a gamepad
input event queues its gamepad task when it arrives. 0.7.0 held it with the
other input events until the next "update the rendering", so a page's
`navigator.getGamepads()` could show a pad press after a network message the
press had already brought about (in the desktop window, the UI projection of
the panel the press opened), and the page then took the held button as a new
press.

Engine #12924 changes `dom/document/document_event_handler.rs`: a click goes
to the nearest common ancestor of the element the button went down on and the
one it came up on. 0.7.0 sent it to the one it came up on. A player who held
the mouse in a game, switched to another window and let go there pressed
whatever button of the pause menu had come up under the pointer.
`scripts/green-path/check.py --only drag` ("press here, release there") shows
it. Where the pressed element has left the document by then, the click still
goes to the released one, so a page that draws a list anew under the pointer
keeps its clicks.

Engine #12704 changes `event_loop/script_thread.rs`: a key is handled when it
arrives, after the input events queued before it. 0.7.0 held it until the next
"update the rendering", 20 to 30 ms later or more, so a page could have the
game's answer to a key before the key: a text field focused by the answer got
the key typed into it. `scripts/green-path/check.py --only probe` ("key before
a message") shows it.

Engine #10661 changes `dom/clipboard/clipboard.rs`: `navigator.clipboard.readText()`
rejects with `NotAllowedError`, as a browser does when its read prompt is
denied. Servo asks the embedder for the clipboard's text the same way for a
page's read and for the person's own paste, so with the read refused there
the desktop window can answer every request it gets with the system
clipboard, and `Ctrl+V` pastes into a focused field.

Engine #11416 carries Servo's own fix for servo/servo#48538 (servo/servo#48548,
commit 3ae0049380fefea2f27905663c8ea7031ce801c2, in Servo 0.8.0) in
`event_loop/timers.rs` and `dom/globalscope/globalscope.rs`: the timers a
timer event fires are rooted while they run. 0.7.0 took the due timers out of
the traced timer list into a plain vector first, so a garbage collection in
one timer's callback freed the callbacks of the timers due with it, and
calling the next read a dead object (`JS::GetNonCCWObjectGlobal`): the host
process died, minutes into a game, whenever a collection fell inside a timer
callback that had others due with it. `scripts/green-path/check.py --only
timers` reproduces it.

Remove this vendored copy once a Servo release carries these fixes (and the
read refusal can be told apart by the embedder).
