//! The Web platform's event objects: `Event`, `MessageEvent`, `CloseEvent` and
//! `ErrorEvent`.
//!
//! These are what `addEventListener` and the `on*` setters hand a listener,
//! against the positional arguments `on` hands one. Both spellings reach the
//! same lists in `runtime/ws.c` and neither is a translation of the other: a
//! `ws`-shaped `message` listener is handed the bytes and a flag, and a
//! standard one is handed an event whose `data` is `string | ArrayBuffer |
//! Blob`. Which of those three it is, is the socket's `binaryType` rather than
//! the message's, so it is decided where the value is read.
//!
//! That union is what blocked this surface, and `Ty::Sum` is now it. `data`
//! is the one member here that is not a load: it reads which of the three the
//! box holds and wraps the value under that member's tag, which is control
//! flow and so a `CustomProp` lowering.
//!
//! **What is not built is what needs a tree.** `target`, `currentTarget`,
//! `composedPath`, `stopPropagation` and the rest describe an event travelling
//! through a DOM, and there is none here; `target` is also the one that needs
//! `EventTarget` to be a type, which `NEXT-WEB.md` item 2 is about.

use super::*;

/// `MessageEvent.data`, which is the union this surface waited on.
///
/// A text frame is a `string`. A binary one is an `ArrayBuffer` or a `Blob`
/// depending on the socket's `binaryType`, which is why both are here rather
/// than one: the property is the socket's and can change between messages.
fn message_data(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(r.intern_sum(vec![Ty::Str, Ty::ArrayBuffer, Ty::Blob]))
}

members! {
    "Event.prototype" {
        // `type` is the name it fired under, which is the whole of a plain
        // event: `open` on a socket carries nothing else.
        prop r#type() -> Str = Lower::Rt("ts_event_type", &[Recv]);
        // Both are false on everything constructed here and both answer rather
        // than refusing, which is what the standard says of an event that
        // travels nowhere and cancels nothing.
        prop bubbles() -> Bool = Lower::Rt("ts_event_bubbles", &[Recv]);
        prop cancelable() -> Bool = Lower::Rt("ts_event_cancelable", &[Recv]);
        prop defaultPrevented() -> Bool =
            Lower::Rt("ts_event_default_prevented", &[Recv]);
        fn preventDefault() -> Void = Lower::Rt("ts_event_prevent_default", &[Recv]);

        // `performance.now()` at construction. The clock is `sys.c`'s and no
        // header exports it, nothing else in the runtime having needed one;
        // it is also the only member here whose value an example cannot pin.
        prop timeStamp() -> Num = Lower::Todo;
        // What the event fired on, which is an `EventTarget` in node and has
        // no type here until there is one.
        prop target() -> Void = Lower::Todo;
        prop currentTarget() -> Void = Lower::Todo;
        // The tree walk, and there is no tree: an event here is delivered to
        // one object's listeners and to nothing else.
        prop eventPhase() -> Num = Lower::Todo;
        prop composed() -> Bool = Lower::Todo;
        prop isTrusted() -> Bool = Lower::Todo;
        fn stopPropagation() -> Void = Lower::Todo;
        fn stopImmediatePropagation() -> Void = Lower::Todo;
        fn composedPath() -> Void = Lower::Todo;
    }

    "MessageEvent.prototype" {
        prop data() -> _ from message_data =
            Lower::CustomProp(crate::build::lower::webevent::data);
        // The origin the message came from, which for a socket is the scheme,
        // host and port it connected to, and the id of the last event a
        // server named. The second is `EventSource`'s and is empty here.
        prop origin() -> Str = Lower::Rt("ts_event_origin", &[Recv]);
        prop lastEventId() -> Str = Lower::Rt("ts_event_last_id", &[Recv]);
        // The port a message came through and the ports it carries, both of
        // which are `MessagePort`, which `ROADMAP.md`'s parallelism item is.
        prop source() -> Void = Lower::Todo;
        prop ports() -> Void = Lower::Todo;
    }

    "CloseEvent.prototype" {
        prop code() -> Num = Lower::Rt("ts_event_code", &[Recv]);
        prop reason() -> Str = Lower::Rt("ts_event_reason", &[Recv]);
        // Whether the close handshake finished, rather than the connection
        // dropping under it. 1006 is the code that says it did not.
        prop wasClean() -> Bool = Lower::Rt("ts_event_was_clean", &[Recv]);
    }

    "ErrorEvent.prototype" {
        // Both are node's for a socket's `error`, which fills neither: node 26
        // answers `""` for `message` and a `TypeError` with an empty message
        // for `error`. What this end knows about the failure is on the
        // `Error`, which is the same object the `ws` spelling's `error`
        // listener is handed, so a program reading the reason has it there.
        prop message() -> Str = Lower::Rt("ts_event_message", &[Recv]);
        prop error() -> Error = Lower::Rt("ts_event_error", &[Recv]);
        // Where the error was raised, which is a script location and there is
        // no script: this is compiled.
        prop filename() -> Str = Lower::Todo;
        prop lineno() -> Num = Lower::Todo;
        prop colno() -> Num = Lower::Todo;
    }
}
