//! The Web platform's event objects: `Event`, `MessageEvent`, `CloseEvent`,
//! `ErrorEvent` and `CustomEvent`, and the `EventTarget` they are dispatched
//! at.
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
//! **What is not built is what needs a tree.** `composedPath`,
//! `stopPropagation` and the rest describe an event travelling through a DOM,
//! and there is none here. `target` and `currentTarget` are refused for a
//! second reason that outlives the first: one `TsEvent` serves five surfaces,
//! so what a socket's `open` fired on is a `WebSocket` and what
//! `dispatchEvent` fired is an `EventTarget`, and a property that answered
//! both would be a union of every emitter there is.
//!
//! `EventTarget` is the open-set half of `src/api/event.rs`. There the name at
//! the call decides the listener's signature, which needs a closed set; here
//! the standard fixes the signature instead, so the set may be open and a
//! listener always takes one `Event`.

use super::*;

/// `MessageEvent.data`, which is the union this surface waited on.
///
/// A text frame is a `string`. A binary one is an `ArrayBuffer` or a `Blob`
/// depending on the socket's `binaryType`, which is why both are here rather
/// than one: the property is the socket's and can change between messages.
fn message_data(r: &mut dyn Ret) -> Result<Ty, String> {
    // A port's carries what the other end sent, which is its own type.
    if let Ty::PortEvent(t) = r.recv().inner() {
        return Ok((**t).clone());
    }
    Ok(r.intern_sum(vec![Ty::Str, Ty::ArrayBuffer, Ty::Blob]))
}

/// `EventTarget.dispatchEvent`: accepts `Event` (and every event subtype,
/// including `MessageEvent<T>` constructed via `new MessageEvent(...)`).
fn dispatch_event_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let [ev] = r.args() else {
        return Err("`dispatchEvent` takes one `Event`".into());
    };
    if !ev.is_opt() && (r.compatible(ev, &Ty::Event) || matches!(ev.inner(), Ty::PortEvent(_))) {
        return Ok(Ty::Bool);
    }
    Err(format!(
        "`dispatchEvent` takes an `Event`, and this is a `{}`",
        r.show(ev)
    ))
}

members! {
    "Event" {
        prop NONE() -> Num = Lower::Const(I(0));
        prop CAPTURING_PHASE() -> Num = Lower::Const(I(1));
        prop AT_TARGET() -> Num = Lower::Const(I(2));
        prop BUBBLING_PHASE() -> Num = Lower::Const(I(3));
    }

    "Event.prototype" {
        prop NONE() -> Num = Lower::Const(I(0));
        prop CAPTURING_PHASE() -> Num = Lower::Const(I(1));
        prop AT_TARGET() -> Num = Lower::Const(I(2));
        prop BUBBLING_PHASE() -> Num = Lower::Const(I(3));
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
        prop cancelBubble() -> Bool = Lower::Rt("ts_event_get_cancel_bubble", &[Recv]);
        set cancelBubble(Bool) -> Void = Lower::Rt("ts_event_set_cancel_bubble", &[Recv, At(0)]);
        prop returnValue() -> Bool = Lower::Rt("ts_event_get_return_value", &[Recv]);
        set returnValue(Bool) -> Void = Lower::Rt("ts_event_set_return_value", &[Recv, At(0)]);
        prop srcElement() -> (Null<EventTarget>) = Lower::Rt("ts_event_target", &[Recv]);
        opt1 initEvent(Str, Bool, Bool) -> Void =
            Lower::Rt("ts_event_init", &[Recv, At(0), AtOr(1, B(false)), AtOr(2, B(false)), Const(B(false))]);

        // `performance.now()` at construction, which is the one member here
        // whose value an example cannot pin.
        prop timeStamp() -> Num = Lower::Rt("ts_event_time_stamp", &[Recv]);
        // `NONE` outside a dispatch and `AT_TARGET` inside one, which are the
        // only two an event here is ever in: the phase is about a tree and
        // there is none, so nothing is ever capturing or bubbling.
        prop eventPhase() -> Num = Lower::Rt("ts_event_phase_of", &[Recv]);
        // Whether the platform fired this or a program constructed it, which
        // is node's rule exactly.
        prop isTrusted() -> Bool = Lower::Rt("ts_event_is_trusted", &[Recv]);
        // What the constructor was told. It decides nothing here, saying
        // whether the event would cross a shadow boundary, and answering what
        // was written is still what a program sees.
        prop composed() -> Bool = Lower::Rt("ts_event_composed", &[Recv]);
        // The first stops nothing, the walk it would have stopped being over
        // other objects' listeners and there being no tree to reach them
        // through; the second stops the walk before the next listener on this
        // object, which is exactly what the standard says of it.
        fn stopPropagation() -> Void =
            Lower::Rt("ts_event_stop_propagation", &[Recv]);
        fn stopImmediatePropagation() -> Void =
            Lower::Rt("ts_event_stop_immediate", &[Recv]);
        prop target() -> (Null<EventTarget>) = Lower::Rt("ts_event_target", &[Recv]);
        prop currentTarget() -> (Null<EventTarget>) = Lower::Rt("ts_event_current_target", &[Recv]);
        fn composedPath() -> [EventTarget] = Lower::Rt("ts_event_composed_path", &[Recv]);
    }

    "MessageEvent.prototype" {
        prop data() -> _ from message_data =
            Lower::CustomProp(crate::build::lower::webevent::data);
        // The origin the message came from, which for a socket is the scheme,
        // host and port it connected to, and the id of the last event a
        // server named. The second is `EventSource`'s and is empty here.
        prop origin() -> Str = Lower::Rt("ts_event_origin", &[Recv]);
        prop lastEventId() -> Str = Lower::Rt("ts_event_last_id", &[Recv]);
        prop source() -> (Null<EventTarget>) = Lower::Rt("ts_event_source", &[Recv]);
        prop ports() -> [EventTarget] = Lower::Rt("ts_event_ports", &[Recv]);
        opt1 initMessageEvent(Str, Bool, Bool, Unknown, Str, Str, (Null<EventTarget>), [EventTarget]) -> Self =
            Lower::Custom(crate::build::lower::webevent::init_message_event);
    }

    "CloseEvent.prototype" {
        prop code() -> Num = Lower::Rt("ts_event_code", &[Recv]);
        prop reason() -> Str = Lower::Rt("ts_event_reason", &[Recv]);
        // Whether the close handshake finished, rather than the connection
        // dropping under it. 1006 is the code that says it did not.
        prop wasClean() -> Bool = Lower::Rt("ts_event_was_clean", &[Recv]);
    }

    "CustomEvent.prototype" {
        // Whatever the program put in it, which is an `unknown` rather than
        // node's `any`: the same value, said honestly, and narrowable with
        // `typeof` or `instanceof` before it is read.
        prop detail() -> Unknown = Lower::Rt("ts_event_detail", &[Recv]);
    }

    "EventTarget.prototype" {
        // The third argument is the options object, and `once` is the whole of
        // what it may carry here: `capture` and `passive` describe a tree
        // there is none of, and `signal` wants an `AbortSignal` on a surface
        // that has no other use for one. Each is refused where it is written,
        // by name.
        opt2 addEventListener(Str, (Fn(Event) -> Void), _) -> Void =
            Lower::Custom(crate::build::lower::webevent::add_listener);
        fn removeEventListener(Str, (Fn(Event) -> Void)) -> Void =
            Lower::Rt("ts_target_remove", &[Recv, At(0), At(1)]);
        // False where a cancelable event had `preventDefault` called on it and
        // true otherwise, which is the standard's answer and node's.
        fn dispatchEvent(_) -> _ from dispatch_event_ty =
            Lower::Rt("ts_target_dispatch", &[Recv, At(0)]);
    }

    "ErrorEvent.prototype" {
        // Node's for a socket's `error` fills neither of the first two: node
        // 26 answers `""` for `message` and a `TypeError` with an empty
        // message for `error`. What this end knows about the failure is on the
        // `Error`, which is the same object the `ws` spelling's `error`
        // listener is handed, so a program reading the reason has it there.
        // `error` is `any` in node's types, and so an `unknown` here.
        prop message() -> Str = Lower::Rt("ts_event_message", &[Recv]);
        prop error() -> Unknown = Lower::Rt("ts_event_error", &[Recv]);
        // Where the error was raised, as a constructor was told: a socket's
        // says nothing and answers node's `""` and zeros.
        prop filename() -> Str = Lower::Rt("ts_event_filename", &[Recv]);
        prop lineno() -> Num = Lower::Rt("ts_event_lineno", &[Recv]);
        prop colno() -> Num = Lower::Rt("ts_event_colno", &[Recv]);
    }
}
