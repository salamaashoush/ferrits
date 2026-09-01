//! WebSockets, RFC 6455, on either side of the connection.
//!
//! One type for both ends. What may be asked of a client socket and of a
//! server's is the same, and the direction only decides which frames are
//! masked, which is under the wire rather than on the surface.
//!
//! **The event set is closed**, which is what `src/api/event.rs` needs and is
//! what makes a listener's parameter types decidable: `open`, `message`,
//! `close` and `error`, and nothing a program can add to. That was checked
//! rather than assumed, exactly as it was for `http.ClientRequest`.
//!
//! **A message is bytes and a flag.** That is the shape `ws` has had since
//! version 8 and it is the one that can be typed here: the Web standard's
//! `MessageEvent.data` is `string | ArrayBuffer | Blob`, which is a union this
//! compiler does not have, so `onmessage`, `addEventListener` and the event
//! object are refused by name rather than answered as one of the three. What
//! node's own `WebSocket` global shares with this one -- the constructor,
//! `send`, `close`, `readyState`, `url`, `protocol`, `bufferedAmount` and the
//! four ready-state constants -- behaves the way node's does.

use super::*;

/// What `wss.address()` answers, which is the record `net` and `http` use too.
fn wss_address(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "AddressInfo")
}

/// `send` takes a string or bytes, and which it is decides the opcode at the
/// call rather than at run time. A text frame and a binary frame are different
/// things on the wire and a receiver can tell them apart, so this is not a
/// convenience: it is the difference the standard draws.
fn send_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(Ty::inner) {
        Some(Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => Ok(Ty::Void),
        Some(Ty::TypedArray(_)) => Ok(Ty::Void),
        Some(other) => Err(format!(
            "`send` takes a string or bytes, and this is a `{other}`"
        )),
        None => Err("`send` needs something to send".into()),
    }
}

members! {
    "WebSocket.prototype" {
        // The four the standard gives a socket, and node's global has them
        // with the same numbers: 0 connecting, 1 open, 2 closing, 3 closed.
        // Five names, two operations, one lowering, exactly as a socket has
        // them: `addListener` is `on` and `removeListener` is `off`.
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);

        prop readyState() -> Num = Lower::Rt("ts_ws_ready_state", &[Recv]);
        prop url() -> Str = Lower::Rt("ts_ws_url", &[Recv]);
        // The subprotocol both ends agreed on, or the empty string.
        prop protocol() -> Str = Lower::Rt("ts_ws_protocol", &[Recv]);
        // What they agreed to speak on top of the framing, as the header value
        // they settled on: `permessage-deflate` with its parameters, or the
        // empty string where they settled nothing.
        prop extensions() -> Str = Lower::Rt("ts_ws_extensions", &[Recv]);
        // What is queued here and has not reached the socket, which includes
        // the write in flight: a program asking whether it is behind means
        // both.
        prop bufferedAmount() -> Num = Lower::Rt("ts_ws_buffered", &[Recv]);

        fn send(_) -> Void from send_ty = Lower::Custom(crate::build::lower::ws::send);

        // The rooms this socket is in, which is what `WebSocketServer.publish`
        // sends to. Neither node nor `ws` has these; bun does, and the reason
        // to is the measurement: a broadcast written as `send` in a loop
        // frames the message once per socket, and a server masks nothing, so
        // the bytes are the same for every recipient and can be built once.
        fn subscribe(Str) -> Void = Lower::Rt("ts_ws_subscribe", &[Recv, At(0)]);
        fn unsubscribe(Str) -> Void = Lower::Rt("ts_ws_unsubscribe", &[Recv, At(0)]);
        fn isSubscribed(Str) -> Bool =
            Lower::Rt("ts_ws_is_subscribed", &[Recv, At(0)]);
        // The code defaults to 1000, which is the one the standard calls
        // normal, and the reason to nothing.
        opt0 close(Num, Str) -> Void =
            Lower::Rt("ts_ws_close", &[Recv, AtOr(0, F(1000.0)), AtOr(1, Lit::Undef)]);

        // The hang-up, which is the other half of `close`. `close` starts a
        // handshake and waits for the peer to answer it; this closes the
        // connection now, and both ends see 1006 because there was no code on
        // the wire. It is what a server does to a client that has stopped
        // answering pings, which is the pattern `ws`'s documentation opens
        // with.
        fn terminate() -> Void = Lower::Rt("ts_ws_terminate", &[Recv]);

        // The two control frames a program may send itself. A `ping` is
        // answered by the peer and a `pong` answers one; an incoming `ping` is
        // answered here without the program being told, which is what the
        // standard requires of an endpoint.
        opt0 ping(Bytes) -> Void =
            Lower::Rt("ts_ws_ping", &[Recv, AtOr(0, Lit::Undef)]);
        opt0 pong(Bytes) -> Void =
            Lower::Rt("ts_ws_pong", &[Recv, AtOr(0, Lit::Undef)]);

        // Declared and refused by name. `MessageEvent` carries a `data` that
        // is `string | ArrayBuffer | Blob`, and there is no union here that
        // holds a string beside a typed array; `binaryType` is the property
        // that would decide between the last two and it decides it for the
        // socket rather than for a message, so it cannot make one decidable
        // either. The `message` event above is the same information with the
        // choice made at compile time.
        fn addEventListener(Str, _) -> Void = Lower::Todo;
        fn removeEventListener(Str, _) -> Void = Lower::Todo;
        prop binaryType() -> Str = Lower::Todo;
        set binaryType(Str) -> Void = Lower::Todo;

    }

    // `new WebSocketServer({ port })`, which is the `ws` package's shape.
    //
    // Node has no WebSocket server, so there is no name here whose behaviour
    // node's decides. `ws` is what a program written against a server expects
    // and its own source is what these were read off: `clients` is a set of
    // the open sockets, `path` is compared against the target up to its query,
    // and a `connection` listener is handed `(socket, request)`, which is the
    // reverse of the order `upgrade` uses.
    "WebSocketServer.prototype" {
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);

        // The set itself rather than a copy, which is what `ws` answers and
        // what a program iterating it to broadcast expects: a socket that
        // closes while the program holds this is gone from it.
        prop clients() -> (Set<WebSocket>) =
            Lower::Rt("ts_ws_server_clients", &[Recv]);
        fn address() -> _ from wss_address =
            Lower::Rt("ts_ws_server_address", &[Recv, Ops]);
        // The `path` compare on its own, which is the same test this server
        // runs before it answers a handshake. A program routing upgrades by
        // hand asks it.
        fn shouldHandle(IncomingMessage) -> Bool =
            Lower::Rt("ts_ws_server_should_handle", &[Recv, At(0)]);
        // Closing the server closes the sockets it has open, which is the same
        // decision `Server.close` made one layer down and is what `wss.close()`
        // plus a walk of `clients` is in `ws`.
        fn close() -> (Promise<Void>) = Lower::Rt("ts_ws_server_close", &[Recv]);

        // One message to every socket in a room, framed once for all of them,
        // answering how many it reached.
        //
        // `wss.clients.forEach(c => c.send(m))` is what a `ws` program writes
        // and it builds the frame once per socket; a server masks nothing, so
        // those bytes are identical and this builds them once. A socket that
        // negotiated `permessage-deflate` is framed for itself, its window
        // being its own.
        //
        // The room is a string a socket joined with `subscribe`. `publish`
        // with no room reaches every socket this server has open, which is the
        // `clients` walk without the framing.
        opt0 publish(Str, _) -> Num =
            Lower::Custom(crate::build::lower::ws::publish);
    }
}
