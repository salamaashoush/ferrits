//! `Proxy` static surface (`Proxy.revocable`).

use std::sync::Arc;
use super::*;

fn revocable_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(target) = r.args().first().cloned() else {
        return Err("`Proxy.revocable` expects 2 arguments (target, handler)".into());
    };
    let revoke = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![], Ty::Void)));
    let shape = r.intern_shape(vec![
        crate::infer::Field {
            name: "proxy".into(),
            ty: target,
            repr: crate::ty::Repr::F64,
            optional: false,
        },
        crate::infer::Field {
            name: "revoke".into(),
            ty: revoke,
            repr: crate::ty::Repr::F64,
            optional: false,
        },
    ]);
    Ok(Ty::Shape(shape))
}

members! {
    "Proxy" {
        fn revocable(_, _) -> _ from revocable_ty =
            Lower::Custom(crate::build::lower::proxy::revocable);
    }
}
