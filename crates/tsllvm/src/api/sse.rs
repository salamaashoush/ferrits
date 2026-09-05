//! Server-sent events, both ends.
//!
//! `text/event-stream` is a stream of bytes with a framing on it, and this is
//! that framing under two objects: one a server writes through and one a
//! client reads. Neither name is node's. Node has no server side at all, and
//! its `EventSource` is behind `--experimental-eventsource` in node 26; bun
//! 1.4 has neither. So there is no engine here whose behaviour decides these,
//! and what they were written against is the format itself and the answers
//! node's flagged client gives, read off a socket rather than out of its
//! documentation.
//!
//! **The client's event set is open and this surface's is closed.** A server
//! chooses an `event:` name while it is running, so there is no listener
//! signature for `src/api/event.rs` to resolve for one. Every event therefore
//! reaches the `message` listener carrying the name the server gave it, which
//! is what a program reads out of `ev.type` anyway. Node's client sends a
//! named event only to `addEventListener(name)` and an unnamed one only to
//! `onmessage`; this sends both to one listener and says which it was.
//!
//! The other divergence follows from the same shortage. The standard's event
//! object carries `data`, `type` and `lastEventId` together, and there is no
//! record here that a listener parameter could be without interning one per
//! program, so the three are three arguments. `EventSource.lastEventId` is the
//! same value read off the source, which is what it would send as
//! `Last-Event-ID` if it reconnected now.

use super::*;

members! {
    // What a server writes an event stream through. `new ServerSentEvents()`
    // and then `events.response()`, which is a `Response` whose body is the
    // stream and which carries the two headers the format needs.
    "ServerSentEvents.prototype" {
        // The data, and the two things that may go with it: the name of the
        // event and the id a client is to send back after it. A newline in the
        // data is a second `data:` line rather than a byte, which is the one
        // rule a program writing this framing by hand gets wrong.
        opt1 send(Str, Str, Str) -> Void =
            Lower::Rt("ts_sse_send", &[Recv, At(0), AtOr(1, Lit::Undef), AtOr(2, Lit::Undef)]);
        // How long a client waits before reconnecting, which it remembers
        // until something changes it.
        fn retry(Num) -> Void = Lower::Rt("ts_sse_retry", &[Recv, At(0)]);
        // A comment line, which dispatches no event and is what a keep-alive
        // is: the only thing that gets through an intermediary that would
        // otherwise time the connection out.
        fn comment(Str) -> Void = Lower::Rt("ts_sse_comment", &[Recv, At(0)]);
        fn close() -> Void = Lower::Rt("ts_sse_close", &[Recv]);
        // What is queued here and has not reached the socket, which is the
        // question `WebSocket.bufferedAmount` answers and the only way a
        // program sending faster than a client reads can find out.
        prop bufferedAmount() -> Num = Lower::Rt("ts_sse_buffered", &[Recv]);
        // The stream on its own, for a program building its own `Response`, and
        // the response with the headers already on it for one that is not.
        prop body() -> (Stream<Bytes>) = Lower::Rt("ts_sse_body", &[Recv]);
        fn response() -> Response = Lower::Rt("ts_sse_response", &[Recv]);
    }

    "EventSource.prototype" {
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);

        prop url() -> Str = Lower::Rt("ts_eventsource_url", &[Recv]);
        // 0 connecting, 1 open, 2 closed, and the three constants below are the
        // same numbers under the names the standard gives them. A source that
        // is reconnecting reads 0 again, which is what node's does.
        prop readyState() -> Num = Lower::Rt("ts_eventsource_ready_state", &[Recv]);
        // Where the standard puts `lastEventId` on the event object, which is
        // one object and a union this compiler does not have. It is the id this
        // would send as `Last-Event-ID` if it reconnected now.
        prop lastEventId() -> Str = Lower::Rt("ts_eventsource_last_id", &[Recv]);
        fn close() -> Void = Lower::Rt("ts_eventsource_close", &[Recv]);

        // Declared and refused by name, for the reason the module comment
        // gives: `addEventListener("tick", ...)` names an event the server
        // chose while it was running, and the listener's parameter types are
        // resolved from the name at compile time. The `message` listener is
        // the same information with the name handed over rather than looked
        // up.
        fn addEventListener(Str, _) -> Void = Lower::Todo;
        fn removeEventListener(Str, _) -> Void = Lower::Todo;
        // Every request this makes carries no credentials, so the flag would
        // answer a constant `false` under a name that means something else in
        // a browser.
        prop withCredentials() -> Bool = Lower::Todo;
    }

    "EventSource" {
        prop CONNECTING() -> Num = Lower::Const(I(0));
        prop OPEN() -> Num = Lower::Const(I(1));
        prop CLOSED() -> Num = Lower::Const(I(2));
    }
}
