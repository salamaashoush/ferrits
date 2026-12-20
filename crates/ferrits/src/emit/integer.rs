use super::*;

// Late constant discovery must retain LLVM's strength reduction. For dynamic
// divisors, reducing the high word below the divisor prevents a divq overflow.
pub(super) const WORD_DIVISION: &str = r#"
declare i1 @llvm.is.constant.i64(i64)

define private { i128, i64 } @ts.udivmod.word(i128 %n, i64 %d) alwaysinline nounwind memory(none) {
entry:
  %constant = call i1 @llvm.is.constant.i64(i64 %d)
  br i1 %constant, label %constant_divide, label %dynamic
constant_divide:
  %d128 = zext i64 %d to i128
  %cq = udiv i128 %n, %d128
  %cr128 = urem i128 %n, %d128
  %cr = trunc i128 %cr128 to i64
  %cresult = insertvalue { i128, i64 } poison, i128 %cq, 0
  %ccomplete = insertvalue { i128, i64 } %cresult, i64 %cr, 1
  ret { i128, i64 } %ccomplete
dynamic:
  %lo = trunc i128 %n to i64
  %upper = lshr i128 %n, 64
  %hi = trunc i128 %upper to i64
  %fits = icmp ult i64 %hi, %d
  br i1 %fits, label %divide, label %reduce
reduce:
  %qhi = udiv i64 %hi, %d
  %rhi = urem i64 %hi, %d
  br label %divide
divide:
  %qh = phi i64 [ 0, %dynamic ], [ %qhi, %reduce ]
  %rh = phi i64 [ %hi, %dynamic ], [ %rhi, %reduce ]
  %pair = call { i64, i64 } asm "divq $4", "={ax},={dx},0,1,r,~{dirflag},~{fpsr},~{flags}"(i64 %lo, i64 %rh, i64 %d)
  %ql = extractvalue { i64, i64 } %pair, 0
  %r = extractvalue { i64, i64 } %pair, 1
  %ql128 = zext i64 %ql to i128
  %qh128 = zext i64 %qh to i128
  %shifted = shl i128 %qh128, 64
  %q = or i128 %ql128, %shifted
  %result = insertvalue { i128, i64 } poison, i128 %q, 0
  %complete = insertvalue { i128, i64 } %result, i64 %r, 1
  ret { i128, i64 } %complete
}
"#;

impl Emitter<'_> {
    fn integer_magnitude(&mut self, value: &str, width: u32) -> (String, String) {
        let negative = self.t();
        self.line(format!("{negative} = icmp slt i{width} {value}, 0"));
        let negated = self.t();
        self.line(format!("{negated} = sub i{width} 0, {value}"));
        let magnitude = self.t();
        self.line(format!("{magnitude} = select i1 {negative}, i{width} {negated}, i{width} {value}"));
        (magnitude, negative)
    }

    pub(super) fn word_division(&mut self, signed: bool, remainder: bool, dividend: &IntegerExpr, divisor: &IntegerExpr, args: &[String]) -> String {
        let dividend = self.integer_expr(dividend, args);
        let divisor = self.integer_expr(divisor, args);
        if self.a.target.arch != "x86_64" {
            let divisor = self.integer_resize(divisor, 64, 128, signed);
            let out = self.t();
            let op = match (signed, remainder) {
                (true, false) => "sdiv", (true, true) => "srem",
                (false, false) => "udiv", (false, true) => "urem",
            };
            self.line(format!("{out} = {op} i128 {dividend}, {divisor}"));
            return out;
        }
        self.word_division_used = true;
        let (dividend, divisor, negative) = if signed {
            let (dividend, dividend_negative) = self.integer_magnitude(&dividend, 128);
            let (divisor, divisor_negative) = self.integer_magnitude(&divisor, 64);
            let negative = if remainder { dividend_negative } else {
                let sign = self.t();
                self.line(format!("{sign} = xor i1 {dividend_negative}, {divisor_negative}"));
                sign
            };
            (dividend, divisor, Some(negative))
        } else { (dividend, divisor, None) };
        let pair = self.t();
        self.line(format!("{pair} = call {{ i128, i64 }} @ts.udivmod.word(i128 {dividend}, i64 {divisor})"));
        let result = self.t();
        let index = usize::from(remainder);
        self.line(format!("{result} = extractvalue {{ i128, i64 }} {pair}, {index}"));
        let result = if remainder { self.integer_resize(result, 64, 128, false) } else { result };
        if let Some(negative) = negative {
            let negated = self.t();
            self.line(format!("{negated} = sub i128 0, {result}"));
            let out = self.t();
            self.line(format!("{out} = select i1 {negative}, i128 {negated}, i128 {result}"));
            out
        } else { result }
    }
}
