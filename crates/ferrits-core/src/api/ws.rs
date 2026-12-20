//! WebSockets, RFC 6455, on either side of the connection.
//!
//! One type for both ends. What may be asked of a client socket and of a
//! server's is the same, and the direction only decides which frames are
//! masked, which is under the wire rather than on the surface.
//!
//! **The event set is closed**, which is what `src/api/event.rs` needs and is
//! what makes a listener's parameter types decidable: `open`, `message`,
//! `close` and `error`, and nothing a program can add to. That was checked
//! rather than assumed.
//!
//! **Both spellings are built.** `ws`'s hands a `message` listener the bytes
//! and a flag; the standard's hands it a `MessageEvent` whose `data` is
//! `string | ArrayBuffer | Blob`, which `Ty::Sum` is and which is why this
//! surface waited. They share one listener list per event, so a program that
//! mixes them runs its listeners in the order it registered them, and the
//! event object is built inside the walk only where something wants one.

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
    // What `lib/node/internal/http/server.ts` hands a WebSocket server an
    // upgrade with: the server, the socket's handle, the request line, the
    // raw header list and the bytes read past it. 1 is taken, 400 refused.
    "ferrits:internal/ws_upgrade" {
        fn accept(WsServer, StreamWrap, Str, Str, [Str], Buffer) -> Num =
            Lower::Rt("ts_ws_server_accept", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn chain(WsServer, WsServer) -> Void =
            Lower::Rt("ts_ws_server_chain", &[At(0), At(1)]);
    }

    "WebSocket" {
        prop CONNECTING() -> Num = Lower::Const(I(0));
        prop OPEN() -> Num = Lower::Const(I(1));
        prop CLOSING() -> Num = Lower::Const(I(2));
        prop CLOSED() -> Num = Lower::Const(I(3));
    }

    "WebSocket.prototype" {
        prop CONNECTING() -> Num = Lower::Const(I(0));
        prop OPEN() -> Num = Lower::Const(I(1));
        prop CLOSING() -> Num = Lower::Const(I(2));
        prop CLOSED() -> Num = Lower::Const(I(3));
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

        // The standard's spelling of the same four events, which is what
        // node's own `WebSocket` global has and `ws`'s does not. A listener
        // registered here takes an event object rather than the arguments,
        // and both spellings share one list so that they run in the order
        // they were registered in.
        //
        // The name decides the listener's parameter exactly as it does for
        // `on`, and `src/api/event.rs` is the same table with the standard's
        // half of it marked: `open` is handed an `Event`, `message` a
        // `MessageEvent`, `close` a `CloseEvent` and `error` an `ErrorEvent`.
        fn addEventListener(Str, _) -> Void =
            Lower::Custom(crate::build::lower::event::on);
        fn removeEventListener(Str, _) -> Void =
            Lower::Custom(crate::build::lower::event::on);

        // Which of `MessageEvent.data`'s two binary shapes a binary frame
        // arrives as. Node defaults to `"blob"` and so does this, and a value
        // that is neither name is ignored rather than refused, which is what
        // node does: both read off node 26 rather than out of the standard.
        prop binaryType() -> Str = Lower::Rt("ts_ws_binary_type", &[Recv]);
        set binaryType(Str) -> Void =
            Lower::Rt("ts_ws_set_binary_type", &[Recv, At(0)]);

        // The event handler attributes. Assigning one replaces the last
        // assignment in place rather than registering a second listener,
        // which is what the standard says and is the `TS_LISTEN_SET` mode the
        // constant below passes; a listener added with `addEventListener`
        // either side of it keeps its position.
        set onopen((Null<(Fn(Event) -> Void)>)) -> Void =
            Lower::Rt("ts_ws_add_open", &[Recv, At(0), Const(F(3.0)), Ops]);
        set onmessage((Null<(Fn(MessageEvent) -> Void)>)) -> Void =
            Lower::Rt("ts_ws_add_message", &[Recv, At(0), Const(F(3.0)), Ops]);
        set onclose((Null<(Fn(CloseEvent) -> Void)>)) -> Void =
            Lower::Rt("ts_ws_add_close", &[Recv, At(0), Const(F(3.0)), Ops]);
        set onerror((Null<(Fn(ErrorEvent) -> Void)>)) -> Void =
            Lower::Rt("ts_ws_add_error", &[Recv, At(0), Const(F(3.0)), Ops]);

        prop onopen() -> (Null<(Fn(Event) -> Void)>) =
            Lower::Rt("ts_ws_get_open", &[Recv]);
        prop onmessage() -> (Null<(Fn(MessageEvent) -> Void)>) =
            Lower::Rt("ts_ws_get_message", &[Recv]);
        prop onclose() -> (Null<(Fn(CloseEvent) -> Void)>) =
            Lower::Rt("ts_ws_get_close", &[Recv]);
        prop onerror() -> (Null<(Fn(ErrorEvent) -> Void)>) =
            Lower::Rt("ts_ws_get_error", &[Recv]);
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
