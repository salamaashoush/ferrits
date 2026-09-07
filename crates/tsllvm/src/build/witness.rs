//! Structural interface entries use the same MIR adapters as function values.

use super::*;
use super::lambda::AdapterInput;

impl<'a> Builder<'a> {
    pub(in crate::build) fn ensure_witness_table(&mut self, symbol: &str, receiver: &Ty, shape: u32) {
        if self.witnesses.contains_key(symbol) { return; }
        // Register before adapting recursive signatures, which may need this
        // same table while building an argument or return conversion.
        self.witnesses.insert(symbol.to_string(), WitnessTable {
            receiver: receiver.clone(), entries: Vec::new(),
        });
        let fields = self.a.shapes[shape as usize].fields.clone();
        let mut entries = Vec::new();
        for (slot, field) in fields.iter().enumerate() {
            let Ty::Fn(target) = field.ty.inner() else { entries.push(None); continue };
            let boxed = std::cell::RefCell::default();
            let assuming = std::cell::RefCell::default();
            let relation = crate::relation::TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming };
            let Some(source) = relation.bound_method(receiver, &field.name) else {
                entries.push(None);
                continue;
            };
            let name = format!("{symbol}.{slot}");
            let saved = self.swap_out();
            let built = self.witness_entry(&name, receiver, &field.name, &source, target);
            self.swap_in(saved);
            match built {
                Ok(body) => self.extra.push(body),
                Err(error) => self.refusals.push(error),
            }
            entries.push(Some(name));
        }
        self.witnesses.get_mut(symbol).expect("registered witness").entries = entries;
    }

    /// Bound closures and interface entries share class dispatch and ABI
    /// adaptation. Lookup and `this` are distinct for `a.method.bind(b)`.
    pub(in crate::build) fn adapter_method_call(
        &mut self, input: &AdapterInput<'_>, class: &str, member: &str,
        looked_up: Operand, recv: Operand,
    ) -> (RValue, Ty, Repr) {
        let sig = self.a.classes[class].methods[member].clone();
        let mut args = vec![recv];
        args.extend(self.adapter_arguments(input, &sig.as_value(), &sig.param_repr));
        if !sig.rest && sig.params.len() > sig.min_args {
            args.push(Operand::Copy(Place::Local(input.count)));
        }
        let method = crate::infer::VSlot::Method(member.to_string());
        let callee = match self.virtual_slot(class, &method) {
            Some(slot) => Callee::Virtual { recv: looked_up, class: class.to_string(), slot },
            None => Callee::Static(self.exact_impl(class, &method).unwrap_or(sig.ll_name)),
        };
        (self.call_with(callee, args, sig.ret.clone(), sig.ret_repr), sig.ret, sig.ret_repr)
    }

    fn witness_entry(
        &mut self, symbol: &str, receiver: &Ty, member: &str,
        source: &crate::ty::FnTy, target: &crate::ty::FnTy,
    ) -> R<Body> {
        let (data, taken, count) = self.start_adapter_body(symbol, target, receiver.clone(), None);
        let input = AdapterInput { sig: target, taken: &taken, count };
        let recv = Operand::Copy(Place::Local(data));
        let (rv, ret, repr) = if let Ty::Class(class) = receiver {
            self.adapter_method_call(&input, class, member, recv.clone(), recv)
        } else if let Some((value, ty, repr)) = self.named_field_value(&recv, receiver, member, self.span)? {
            let callee = self.materialise(value, ty, repr);
            let args = self.adapter_arguments(&input, source, &[]);
            (self.closure_call_n(Callee::Closure(callee), args,
                Operand::Copy(Place::Local(count)), source.ret.clone(), Repr::F64),
                source.ret.clone(), Repr::F64)
        } else {
            let Some(method) = crate::api::method(receiver, member) else {
                return err(self.file, self.span, "a witness entry needs a declared method");
            };
            let crate::api::Lower::Rt(helper, _) = method.lower else {
                return err(self.file, self.span, "a witness entry needs a callable runtime method");
            };
            let (reprs, repr) = crate::api::member_reprs(method, source.params.len())
                .expect("a checked witness has a runtime signature");
            let mut args = vec![recv];
            args.extend(self.adapter_arguments(&input, source, &reprs));
            (self.rt_call(helper, args, source.ret.clone(), repr), source.ret.clone(), repr)
        };
        Ok(self.finish_adapter_body(rv, ret, repr, &target.ret))
    }
}
