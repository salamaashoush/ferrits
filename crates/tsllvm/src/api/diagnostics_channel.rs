//! `node:diagnostics_channel`, which is a named publish/subscribe that costs a
//! null check when nobody is listening.
//!
//! A channel is a listener list under a name, and the lists are
//! `runtime/emitter.c`'s: registration order, `off` by function identity, and
//! a subscriber that removes another while the walk is in progress are all
//! rules that already exist and would drift if a second list were written.
//!
//! A channel carries the type of the message it publishes, which is what
//! node's own declarations are generic in. Without it a subscriber would be
//! handed an `unknown` and would have to narrow a value the publisher wrote
//! three lines earlier, which is not a thing a program should have to do about
//! its own data. The type argument is written at the `channel` call, exactly
//! as it is against node's types.
//!
//! What is refused, and each says why on its line: `bindStore` and `runStores`
//! bind an `AsyncLocalStorage` around a publish, and `traceSync`,
//! `tracePromise` and `traceCallback` call a function with a `this` and a
//! variadic argument list. Both are shapes this compiler does not build rather
//! than members that are merely missing.

use std::sync::Arc;
use super::*;

/// The message type a channel carries, written as a type argument.
///
/// `unknown` where none was written, which is node's own default and is what a
/// program subscribing to somebody else's channel has.
fn channel_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let msg = r.type_args().first().cloned().unwrap_or(Ty::Unknown);
    Ok(Ty::Channel(Arc::new(msg)))
}

fn tracing_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let msg = r.type_args().first().cloned().unwrap_or(Ty::Unknown);
    Ok(Ty::TracingChannel(Arc::new(msg)))
}

members! {
    "diagnostics_channel" {
        fn channel(Str) -> _ from channel_ty =
            Lower::Rt("ts_channel_get", &[At(0)]);
        fn tracingChannel(Str) -> _ from tracing_ty =
            Lower::Rt("ts_tracing_get", &[At(0)]);

        // The same operations reached by name rather than through a channel
        // the program is holding, which is what a subscriber that does not
        // own the channel has.
        fn subscribe(Str, (Fn(Unknown, Str) -> Void)) -> Void =
            Lower::Rt("ts_dc_subscribe", &[At(0), At(1), Const(I(0))]);
        fn unsubscribe(Str, (Fn(Unknown, Str) -> Void)) -> Bool =
            Lower::Rt("ts_dc_subscribe", &[At(0), At(1), Const(I(2))]);
        fn hasSubscribers(Str) -> Bool = Lower::Rt("ts_dc_has_subscribers", &[At(0)]);
    }

    "Channel.prototype" {
        prop name() -> Str = Lower::Rt("ts_channel_name", &[Recv]);
        // The one member on the fast path. A publisher asks this before it
        // builds the message, which is the whole reason it is on the surface.
        prop hasSubscribers() -> Bool = Lower::Rt("ts_channel_has_subscribers", &[Recv]);
        fn publish(Val) -> Void = Lower::Rt("ts_channel_publish", &[Recv, At(0)]);
        // A subscriber is handed the message and the channel's name, in that
        // order, which is node's signature.
        fn subscribe((Fn(Val, Str) -> Void)) -> Void =
            Lower::Rt("ts_channel_subscribe", &[Recv, At(0), Const(I(0))]);
        fn unsubscribe((Fn(Val, Str) -> Void)) -> Bool =
            Lower::Rt("ts_channel_subscribe", &[Recv, At(0), Const(I(2))]);

        // Declared and not built. Both bind an `AsyncLocalStorage` around a
        // publish, which is two surfaces meeting: what a store is here is the
        // type the storage carries, and a channel has no way to say which
        // storage it will be given.
        fn bindStore(_, _) -> Void = Lower::Todo;
        fn runStores(Val, (Fn() -> _)) -> _ = Lower::Todo;
    }

    "TracingChannel.prototype" {
        prop start() -> (Channel<Val>) = Lower::Rt("ts_tracing_start", &[Recv]);
        prop end() -> (Channel<Val>) = Lower::Rt("ts_tracing_end", &[Recv]);
        prop asyncStart() -> (Channel<Val>) =
            Lower::Rt("ts_tracing_async_start", &[Recv]);
        prop asyncEnd() -> (Channel<Val>) = Lower::Rt("ts_tracing_async_end", &[Recv]);
        prop error() -> (Channel<Val>) = Lower::Rt("ts_tracing_error", &[Recv]);

        // Node's answer is whether any of the five has a subscriber, which is
        // what a caller asks before it builds a store it would throw away.
        prop hasSubscribers() -> Bool = Lower::Rt("ts_tracing_has_subscribers", &[Recv]);

        // A handler per named sub-channel, written out at the call. The
        // answer is node's and is not "did anything happen": unsubscribing
        // `{ start, end }` where only `start` was subscribed removes `start`
        // and answers false, so it is an `and` over the names written.
        fn subscribe(Opts) -> Void =
            Lower::Custom(crate::build::lower::diagnostics::subscribe);
        fn unsubscribe(Opts) -> Bool =
            Lower::Custom(crate::build::lower::diagnostics::subscribe);

        // Declared and not built. Each takes a function, a `this` to call it
        // with and a variadic argument list, and a function here has no
        // receiver to bind one to; `tracePromise` and `traceCallback` also
        // decide what to publish from how the call ends, which is a shape the
        // five channels above make reachable by hand.
        fn traceSync(_, _, _) -> _ = Lower::Todo;
        fn tracePromise(_, _, _) -> _ = Lower::Todo;
        fn traceCallback(_, _, _) -> _ = Lower::Todo;
    }
}
