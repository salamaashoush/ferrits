//! The order an `ordered` layout's value defined its properties in, which the
//! emitter keeps beside its presence bits. `runtime/order.c` has the list.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_order_add", "void", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_order_forget", "void", &["ptr", "i32", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_order_copy", "void", &["ptr", "i32", "ptr", "i32", "ptr"], Flag::NOUNWIND),
    rt("ts_rest_mark", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_rest_note", "void", &["ptr", "ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_rest_forget", "void", &["ptr", "ptr", "i32", "i32", "i32"], Flag::NOUNWIND),
];
