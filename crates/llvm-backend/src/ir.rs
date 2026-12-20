//! Safe Rust wrapper over LLVM's C IR Builder API (`LLVMContextRef`,
//! `LLVMModuleRef`, `LLVMBuilderRef`).
//!
//! All `unsafe` FFI calls into `libLLVM` live strictly inside this module so
//! downstream crates (`crates/ferrits`) keep `#![forbid(unsafe_code)]`.
//!
//! Modules built here compile directly through `Module::compile` (New Pass
//! Manager + `TargetMachine` object/bitcode emission) without formatting or
//! parsing textual `.ll` IR.

#![cfg(ferrits_has_llvm)]

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::marker::PhantomData;
use std::path::Path;

use crate::{CodegenOpts, CompileStats, take_owned_cstr};

// Opaque LLVM C API handle types.
#[repr(C)]
pub struct LLVMOpaqueContext {
    _private: [u8; 0],
}
#[repr(C)]
pub struct LLVMOpaqueModule {
    _private: [u8; 0],
}
#[repr(C)]
pub struct LLVMOpaqueBuilder {
    _private: [u8; 0],
}
#[repr(C)]
pub struct LLVMOpaqueType {
    _private: [u8; 0],
}
#[repr(C)]
pub struct LLVMOpaqueValue {
    _private: [u8; 0],
}
#[repr(C)]
pub struct LLVMOpaqueBasicBlock {
    _private: [u8; 0],
}
#[repr(C)]
pub struct LLVMOpaqueAttributeRef {
    _private: [u8; 0],
}

pub type LLVMContextRef = *mut LLVMOpaqueContext;
pub type LLVMModuleRef = *mut LLVMOpaqueModule;
pub type LLVMBuilderRef = *mut LLVMOpaqueBuilder;
pub type LLVMTypeRef = *mut LLVMOpaqueType;
pub type LLVMValueRef = *mut LLVMOpaqueValue;
pub type LLVMBasicBlockRef = *mut LLVMOpaqueBasicBlock;
pub type LLVMAttributeRef = *mut LLVMOpaqueAttributeRef;
type LLVMBool = c_int;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntPred {
    Eq = 32,
    Ne = 33,
    Ugt = 34,
    Uge = 35,
    Ult = 36,
    Ule = 37,
    Sgt = 38,
    Sge = 39,
    Slt = 40,
    Sle = 41,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RealPred {
    False = 0,
    Oeq = 1,
    Ogt = 2,
    Oge = 3,
    Olt = 4,
    Ole = 5,
    One = 6,
    Ord = 7,
    Uno = 8,
    Ueq = 9,
    Ugt = 10,
    Uge = 11,
    Ult = 12,
    Ule = 13,
    Une = 14,
    True = 15,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Linkage {
    External = 0,
    AvailableExternally = 1,
    LinkOnceAny = 2,
    LinkOnceOdr = 3,
    WeakAny = 5,
    WeakOdr = 6,
    Appending = 7,
    Internal = 8,
    Private = 9,
    ExternalWeak = 12,
    Common = 14,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnnamedAddr {
    None = 0,
    Local = 1,
    Global = 2,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadLocalMode {
    NotThreadLocal = 0,
    GeneralDynamic = 1,
    LocalDynamic = 2,
    InitialExec = 3,
    LocalExec = 4,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TailCallKind {
    None = 0,
    Tail = 1,
    MustTail = 2,
    NoTail = 3,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtomicOrdering {
    NotAtomic = 0,
    Unordered = 1,
    Monotonic = 2,
    Acquire = 4,
    Release = 5,
    AcquireRelease = 6,
    SequentiallyConsistent = 7,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtomicRmwBinOp {
    Xchg = 0,
    Add = 1,
    Sub = 2,
    And = 3,
    Nand = 4,
    Or = 5,
    Xor = 6,
    Max = 7,
    Min = 8,
    UMax = 9,
    UMin = 10,
}

/// Fast-math flags matching LLVM's `LLVMFastMath*` bitmask.
pub const FAST_MATH_ALL: c_uint = (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4) | (1 << 5) | (1 << 6);

/// `LLVMAttributeFunctionIndex` = `(unsigned)-1`.
pub const ATTR_FN_INDEX: c_uint = c_uint::MAX;
/// `LLVMAttributeReturnIndex` = `0`.
pub const ATTR_RET_INDEX: c_uint = 0;

unsafe extern "C" {
    // Context
    fn LLVMContextCreate() -> LLVMContextRef;
    fn LLVMContextSetDiscardValueNames(c: LLVMContextRef, discard: LLVMBool);
    fn LLVMContextDispose(c: LLVMContextRef);

    // Module
    fn LLVMModuleCreateWithNameInContext(module_id: *const c_char, c: LLVMContextRef) -> LLVMModuleRef;
    fn LLVMDisposeModule(m: LLVMModuleRef);
    fn LLVMPrintModuleToString(m: LLVMModuleRef) -> *mut c_char;
    fn LLVMDisposeMessage(msg: *mut c_char);
    fn LLVMVerifyModule(m: LLVMModuleRef, action: c_int, out_message: *mut *mut c_char) -> LLVMBool;

    // Types
    fn LLVMVoidTypeInContext(c: LLVMContextRef) -> LLVMTypeRef;
    fn LLVMInt1TypeInContext(c: LLVMContextRef) -> LLVMTypeRef;
    fn LLVMInt8TypeInContext(c: LLVMContextRef) -> LLVMTypeRef;
    fn LLVMInt16TypeInContext(c: LLVMContextRef) -> LLVMTypeRef;
    fn LLVMInt32TypeInContext(c: LLVMContextRef) -> LLVMTypeRef;
    fn LLVMInt64TypeInContext(c: LLVMContextRef) -> LLVMTypeRef;
    fn LLVMFloatTypeInContext(c: LLVMContextRef) -> LLVMTypeRef;
    fn LLVMDoubleTypeInContext(c: LLVMContextRef) -> LLVMTypeRef;
    fn LLVMPointerTypeInContext(c: LLVMContextRef, address_space: c_uint) -> LLVMTypeRef;
    fn LLVMFunctionType(
        return_type: LLVMTypeRef,
        param_types: *mut LLVMTypeRef,
        param_count: c_uint,
        is_var_arg: LLVMBool,
    ) -> LLVMTypeRef;
    fn LLVMStructTypeInContext(
        c: LLVMContextRef,
        element_types: *mut LLVMTypeRef,
        element_count: c_uint,
        packed: LLVMBool,
    ) -> LLVMTypeRef;
    fn LLVMStructCreateNamed(c: LLVMContextRef, name: *const c_char) -> LLVMTypeRef;
    fn LLVMStructSetBody(
        struct_ty: LLVMTypeRef,
        element_types: *mut LLVMTypeRef,
        element_count: c_uint,
        packed: LLVMBool,
    );
    fn LLVMArrayType2(element_type: LLVMTypeRef, element_count: u64) -> LLVMTypeRef;

    // Constants
    fn LLVMConstInt(int_ty: LLVMTypeRef, n: u64, sign_extend: LLVMBool) -> LLVMValueRef;
    fn LLVMConstReal(real_ty: LLVMTypeRef, n: f64) -> LLVMValueRef;
    fn LLVMConstNull(ty: LLVMTypeRef) -> LLVMValueRef;
    fn LLVMConstPointerNull(ty: LLVMTypeRef) -> LLVMValueRef;
    fn LLVMGetUndef(ty: LLVMTypeRef) -> LLVMValueRef;
    fn LLVMGetPoison(ty: LLVMTypeRef) -> LLVMValueRef;
    fn LLVMConstStringInContext2(
        c: LLVMContextRef,
        str_ptr: *const c_char,
        length: usize,
        dont_null_terminate: LLVMBool,
    ) -> LLVMValueRef;
    fn LLVMConstStructInContext(
        c: LLVMContextRef,
        constant_vals: *mut LLVMValueRef,
        count: c_uint,
        packed: LLVMBool,
    ) -> LLVMValueRef;
    fn LLVMConstNamedStruct(
        struct_ty: LLVMTypeRef,
        constant_vals: *mut LLVMValueRef,
        count: c_uint,
    ) -> LLVMValueRef;
    fn LLVMConstArray2(
        element_ty: LLVMTypeRef,
        constant_vals: *mut LLVMValueRef,
        length: u64,
    ) -> LLVMValueRef;
    fn LLVMConstInBoundsGEP2(
        ty: LLVMTypeRef,
        constant_val: LLVMValueRef,
        constant_indices: *mut LLVMValueRef,
        num_indices: c_uint,
    ) -> LLVMValueRef;
    fn LLVMConstPtrToInt(constant_val: LLVMValueRef, to_type: LLVMTypeRef) -> LLVMValueRef;
    fn LLVMConstBitCast(constant_val: LLVMValueRef, to_type: LLVMTypeRef) -> LLVMValueRef;

    // Globals & Functions
    fn LLVMAddGlobalInAddressSpace(
        m: LLVMModuleRef,
        ty: LLVMTypeRef,
        name: *const c_char,
        address_space: c_uint,
    ) -> LLVMValueRef;
    fn LLVMGetNamedGlobal(m: LLVMModuleRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMSetInitializer(global_var: LLVMValueRef, constant_val: LLVMValueRef);
    fn LLVMSetGlobalConstant(global_var: LLVMValueRef, is_constant: LLVMBool);
    fn LLVMSetLinkage(global: LLVMValueRef, linkage: Linkage);
    fn LLVMSetUnnamedAddress(global: LLVMValueRef, unnamed_addr: UnnamedAddr);
    fn LLVMSetAlignment(v: LLVMValueRef, bytes: c_uint);
    fn LLVMSetThreadLocalMode(global_var: LLVMValueRef, mode: ThreadLocalMode);
    fn LLVMAddAlias2(
        m: LLVMModuleRef,
        value_ty: LLVMTypeRef,
        addr_space: c_uint,
        aliasee: LLVMValueRef,
        name: *const c_char,
    ) -> LLVMValueRef;
    fn LLVMAddFunction(m: LLVMModuleRef, name: *const c_char, function_ty: LLVMTypeRef) -> LLVMValueRef;
    fn LLVMGetNamedFunction(m: LLVMModuleRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMGetParam(fn_val: LLVMValueRef, index: c_uint) -> LLVMValueRef;
    fn LLVMSetPersonalityFn(fn_val: LLVMValueRef, personality_fn: LLVMValueRef);
    fn LLVMSetFunctionCallConv(fn_val: LLVMValueRef, cc: c_uint);
    fn LLVMSetInstructionCallConv(instr: LLVMValueRef, cc: c_uint);

    // Attributes & Intrinsics
    fn LLVMGetEnumAttributeKindForName(name: *const c_char, slen: usize) -> c_uint;
    fn LLVMCreateEnumAttribute(c: LLVMContextRef, kind_id: c_uint, val: u64) -> LLVMAttributeRef;
    fn LLVMCreateStringAttribute(
        c: LLVMContextRef,
        k: *const c_char,
        k_length: c_uint,
        v: *const c_char,
        v_length: c_uint,
    ) -> LLVMAttributeRef;
    fn LLVMAddAttributeAtIndex(f: LLVMValueRef, idx: c_uint, a: LLVMAttributeRef);
    fn LLVMLookupIntrinsicID(name: *const c_char, name_len: usize) -> c_uint;
    fn LLVMGetIntrinsicDeclaration(
        mod_ref: LLVMModuleRef,
        id: c_uint,
        param_types: *mut LLVMTypeRef,
        param_count: usize,
    ) -> LLVMValueRef;
    fn LLVMIntrinsicGetType(
        ctx: LLVMContextRef,
        id: c_uint,
        param_types: *mut LLVMTypeRef,
        param_count: usize,
    ) -> LLVMTypeRef;

    // Basic Blocks & Builder
    fn LLVMAppendBasicBlockInContext(
        c: LLVMContextRef,
        fn_val: LLVMValueRef,
        name: *const c_char,
    ) -> LLVMBasicBlockRef;
    fn LLVMCreateBuilderInContext(c: LLVMContextRef) -> LLVMBuilderRef;
    fn LLVMPositionBuilderAtEnd(builder: LLVMBuilderRef, block: LLVMBasicBlockRef);
    fn LLVMGetInsertBlock(builder: LLVMBuilderRef) -> LLVMBasicBlockRef;
    fn LLVMDisposeBuilder(builder: LLVMBuilderRef);

    // Terminators
    fn LLVMBuildRetVoid(b: LLVMBuilderRef) -> LLVMValueRef;
    fn LLVMBuildRet(b: LLVMBuilderRef, v: LLVMValueRef) -> LLVMValueRef;
    fn LLVMBuildBr(b: LLVMBuilderRef, dest: LLVMBasicBlockRef) -> LLVMValueRef;
    fn LLVMBuildCondBr(
        b: LLVMBuilderRef,
        cond: LLVMValueRef,
        then_bb: LLVMBasicBlockRef,
        else_bb: LLVMBasicBlockRef,
    ) -> LLVMValueRef;
    fn LLVMBuildSwitch(
        b: LLVMBuilderRef,
        v: LLVMValueRef,
        else_bb: LLVMBasicBlockRef,
        num_cases: c_uint,
    ) -> LLVMValueRef;
    fn LLVMAddCase(switch_val: LLVMValueRef, on_val: LLVMValueRef, dest: LLVMBasicBlockRef);
    fn LLVMBuildInvoke2(
        b: LLVMBuilderRef,
        ty: LLVMTypeRef,
        fn_val: LLVMValueRef,
        args: *mut LLVMValueRef,
        num_args: c_uint,
        then_bb: LLVMBasicBlockRef,
        catch_bb: LLVMBasicBlockRef,
        name: *const c_char,
    ) -> LLVMValueRef;
    fn LLVMBuildResume(b: LLVMBuilderRef, exn: LLVMValueRef) -> LLVMValueRef;
    fn LLVMBuildUnreachable(b: LLVMBuilderRef) -> LLVMValueRef;

    // Memory
    fn LLVMBuildAlloca(b: LLVMBuilderRef, ty: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildLoad2(
        b: LLVMBuilderRef,
        ty: LLVMTypeRef,
        ptr: LLVMValueRef,
        name: *const c_char,
    ) -> LLVMValueRef;
    fn LLVMBuildStore(b: LLVMBuilderRef, val: LLVMValueRef, ptr: LLVMValueRef) -> LLVMValueRef;
    fn LLVMBuildGEP2(
        b: LLVMBuilderRef,
        ty: LLVMTypeRef,
        ptr: LLVMValueRef,
        indices: *mut LLVMValueRef,
        num_indices: c_uint,
        name: *const c_char,
    ) -> LLVMValueRef;
    fn LLVMBuildInBoundsGEP2(
        b: LLVMBuilderRef,
        ty: LLVMTypeRef,
        ptr: LLVMValueRef,
        indices: *mut LLVMValueRef,
        num_indices: c_uint,
        name: *const c_char,
    ) -> LLVMValueRef;
    fn LLVMBuildStructGEP2(
        b: LLVMBuilderRef,
        ty: LLVMTypeRef,
        ptr: LLVMValueRef,
        idx: c_uint,
        name: *const c_char,
    ) -> LLVMValueRef;
    fn LLVMBuildFence(
        b: LLVMBuilderRef,
        ordering: AtomicOrdering,
        single_thread: LLVMBool,
        name: *const c_char,
    ) -> LLVMValueRef;
    fn LLVMBuildAtomicRMW(
        b: LLVMBuilderRef,
        op: AtomicRmwBinOp,
        ptr: LLVMValueRef,
        val: LLVMValueRef,
        ordering: AtomicOrdering,
        single_thread: LLVMBool,
    ) -> LLVMValueRef;
    fn LLVMBuildAtomicCmpXchg(
        b: LLVMBuilderRef,
        ptr: LLVMValueRef,
        cmp: LLVMValueRef,
        new_val: LLVMValueRef,
        success_ordering: AtomicOrdering,
        failure_ordering: AtomicOrdering,
        single_thread: LLVMBool,
    ) -> LLVMValueRef;

    // Integer / Float Arithmetic
    fn LLVMBuildAdd(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildNSWAdd(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildNUWAdd(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildSub(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildNSWSub(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildNUWSub(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildMul(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildNSWMul(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildNUWMul(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildUDiv(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildSDiv(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildURem(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildSRem(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildShl(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildLShr(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildAShr(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildAnd(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildOr(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildXor(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildNeg(b: LLVMBuilderRef, v: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildNot(b: LLVMBuilderRef, v: LLVMValueRef, name: *const c_char) -> LLVMValueRef;

    fn LLVMBuildFAdd(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildFSub(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildFMul(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildFDiv(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildFRem(b: LLVMBuilderRef, lhs: LLVMValueRef, rhs: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildFNeg(b: LLVMBuilderRef, v: LLVMValueRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMSetFastMathFlags(fp_math_inst: LLVMValueRef, fmf: c_uint);
    fn LLVMCanValueUseFastMathFlags(inst: LLVMValueRef) -> LLVMBool;

    // Casts
    fn LLVMBuildTrunc(b: LLVMBuilderRef, val: LLVMValueRef, dest_ty: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildZExt(b: LLVMBuilderRef, val: LLVMValueRef, dest_ty: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildSExt(b: LLVMBuilderRef, val: LLVMValueRef, dest_ty: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildFPToUI(b: LLVMBuilderRef, val: LLVMValueRef, dest_ty: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildFPToSI(b: LLVMBuilderRef, val: LLVMValueRef, dest_ty: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildUIToFP(b: LLVMBuilderRef, val: LLVMValueRef, dest_ty: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildSIToFP(b: LLVMBuilderRef, val: LLVMValueRef, dest_ty: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildFPTrunc(b: LLVMBuilderRef, val: LLVMValueRef, dest_ty: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildFPExt(b: LLVMBuilderRef, val: LLVMValueRef, dest_ty: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildPtrToInt(b: LLVMBuilderRef, val: LLVMValueRef, dest_ty: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildIntToPtr(b: LLVMBuilderRef, val: LLVMValueRef, dest_ty: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMBuildBitCast(b: LLVMBuilderRef, val: LLVMValueRef, dest_ty: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;

    // Comparisons, Select, Phi, Aggregates, Calls, EH
    fn LLVMBuildICmp(
        b: LLVMBuilderRef,
        op: IntPred,
        lhs: LLVMValueRef,
        rhs: LLVMValueRef,
        name: *const c_char,
    ) -> LLVMValueRef;
    fn LLVMBuildFCmp(
        b: LLVMBuilderRef,
        op: RealPred,
        lhs: LLVMValueRef,
        rhs: LLVMValueRef,
        name: *const c_char,
    ) -> LLVMValueRef;
    fn LLVMBuildSelect(
        b: LLVMBuilderRef,
        cond: LLVMValueRef,
        then_val: LLVMValueRef,
        else_val: LLVMValueRef,
        name: *const c_char,
    ) -> LLVMValueRef;
    fn LLVMBuildPhi(b: LLVMBuilderRef, ty: LLVMTypeRef, name: *const c_char) -> LLVMValueRef;
    fn LLVMAddIncoming(
        phi_node: LLVMValueRef,
        incoming_values: *mut LLVMValueRef,
        incoming_blocks: *mut LLVMBasicBlockRef,
        count: c_uint,
    );
    fn LLVMBuildExtractValue(
        b: LLVMBuilderRef,
        agg_val: LLVMValueRef,
        index: c_uint,
        name: *const c_char,
    ) -> LLVMValueRef;
    fn LLVMBuildInsertValue(
        b: LLVMBuilderRef,
        agg_val: LLVMValueRef,
        elt_val: LLVMValueRef,
        index: c_uint,
        name: *const c_char,
    ) -> LLVMValueRef;
    fn LLVMBuildCall2(
        b: LLVMBuilderRef,
        ty: LLVMTypeRef,
        fn_val: LLVMValueRef,
        args: *mut LLVMValueRef,
        num_args: c_uint,
        name: *const c_char,
    ) -> LLVMValueRef;
    fn LLVMSetTailCallKind(call_inst: LLVMValueRef, kind: TailCallKind);
    fn LLVMBuildLandingPad(
        b: LLVMBuilderRef,
        ty: LLVMTypeRef,
        pers_fn: LLVMValueRef,
        num_clauses: c_uint,
        name: *const c_char,
    ) -> LLVMValueRef;
    fn LLVMAddClause(landing_pad: LLVMValueRef, clause_val: LLVMValueRef);
    fn LLVMSetCleanup(landing_pad: LLVMValueRef, val: LLVMBool);

    // Our C++ bridge helpers in cpp/backend.cpp
    fn ferrits_compile_module(
        mod_ref: LLVMModuleRef,
        out_path: *const c_char,
        triple_cstr: *const c_char,
        cpu_cstr: *const c_char,
        features_cstr: *const c_char,
        opt_level: i32,
        lto_mode: i32,
        reloc_pic: i32,
        function_sections: i32,
        data_sections: i32,
        o3_extra_tuning: i32,
        stats_out: *mut CompileStats,
        err_out: *mut *mut c_char,
    ) -> i32;
    fn ferrits_link_ir_text(
        dst_ref: LLVMModuleRef,
        ir_ptr: *const c_char,
        ir_len: usize,
        err_out: *mut *mut c_char,
    ) -> i32;
    fn ferrits_attach_branch_weights(inst_ref: LLVMValueRef, weights: *const u32, count: usize);
    fn ferrits_attach_range_md(inst_ref: LLVMValueRef, lo: u64, hi: u64, bits: u32);
    fn ferrits_attach_tbaa(
        inst_ref: LLVMValueRef,
        root_name: *const c_char,
        type_name: *const c_char,
        offset: u64,
        is_const: i32,
    );
}

#[inline]
fn empty_cstr() -> *const c_char {
    c"".as_ptr()
}

/// Helper converting an optional Rust string into a NUL-terminated `CString`.
#[inline]
fn to_cstr(s: &str) -> CString {
    CString::new(s.as_bytes()).expect("LLVM identifier must not contain NUL byte")
}

/// Owned `LLVMContextRef`. One per compilation thread (not `Sync`).
pub struct Context {
    raw: LLVMContextRef,
}

impl Context {
    pub fn new() -> Self {
        crate::init();
        // SAFETY: `LLVMContextCreate` allocates a fresh thread-owned context.
        let raw = unsafe { LLVMContextCreate() };
        assert!(!raw.is_null(), "LLVMContextCreate returned null");
        Self { raw }
    }

    /// Discards names for non-global SSA values (reduces memory and CPU in release builds).
    pub fn set_discard_value_names(&self, discard: bool) {
        // SAFETY: `self.raw` is a valid live `LLVMContextRef`.
        unsafe { LLVMContextSetDiscardValueNames(self.raw, LLVMBool::from(discard)) };
    }

    pub fn create_module<'ctx>(&'ctx self, name: &str) -> Module<'ctx> {
        let cname = to_cstr(name);
        // SAFETY: `self.raw` outlives the returned `Module<'ctx>` by borrow lifetime.
        let raw = unsafe { LLVMModuleCreateWithNameInContext(cname.as_ptr(), self.raw) };
        assert!(!raw.is_null(), "LLVMModuleCreateWithNameInContext returned null");
        Module { raw, ctx: self }
    }

    pub fn create_builder<'ctx>(&'ctx self) -> Builder<'ctx> {
        // SAFETY: `self.raw` outlives `Builder<'ctx>` by borrow lifetime.
        let raw = unsafe { LLVMCreateBuilderInContext(self.raw) };
        assert!(!raw.is_null(), "LLVMCreateBuilderInContext returned null");
        Builder { raw, _ctx: PhantomData }
    }

    pub fn void_ty(&self) -> Type<'_> {
        // SAFETY: `self.raw` is valid.
        Type::from_raw(unsafe { LLVMVoidTypeInContext(self.raw) })
    }
    pub fn i1_ty(&self) -> Type<'_> {
        // SAFETY: `self.raw` is valid.
        Type::from_raw(unsafe { LLVMInt1TypeInContext(self.raw) })
    }
    pub fn i8_ty(&self) -> Type<'_> {
        // SAFETY: `self.raw` is valid.
        Type::from_raw(unsafe { LLVMInt8TypeInContext(self.raw) })
    }
    pub fn i16_ty(&self) -> Type<'_> {
        // SAFETY: `self.raw` is valid.
        Type::from_raw(unsafe { LLVMInt16TypeInContext(self.raw) })
    }
    pub fn i32_ty(&self) -> Type<'_> {
        // SAFETY: `self.raw` is valid.
        Type::from_raw(unsafe { LLVMInt32TypeInContext(self.raw) })
    }
    pub fn i64_ty(&self) -> Type<'_> {
        // SAFETY: `self.raw` is valid.
        Type::from_raw(unsafe { LLVMInt64TypeInContext(self.raw) })
    }
    pub fn f32_ty(&self) -> Type<'_> {
        // SAFETY: `self.raw` is valid.
        Type::from_raw(unsafe { LLVMFloatTypeInContext(self.raw) })
    }
    pub fn f64_ty(&self) -> Type<'_> {
        // SAFETY: `self.raw` is valid.
        Type::from_raw(unsafe { LLVMDoubleTypeInContext(self.raw) })
    }
    pub fn ptr_ty(&self) -> Type<'_> {
        // SAFETY: `self.raw` is valid; address space 0 is default opaque `ptr`.
        Type::from_raw(unsafe { LLVMPointerTypeInContext(self.raw, 0) })
    }

    pub fn fn_ty<'ctx>(&'ctx self, ret: Type<'ctx>, params: &[Type<'ctx>], varargs: bool) -> Type<'ctx> {
        let mut raw_params: Vec<LLVMTypeRef> = params.iter().map(|t| t.raw).collect();
        // SAFETY: All `LLVMTypeRef` values belong to `self`.
        let raw = unsafe {
            LLVMFunctionType(
                ret.raw,
                raw_params.as_mut_ptr(),
                raw_params.len() as c_uint,
                LLVMBool::from(varargs),
            )
        };
        Type::from_raw(raw)
    }

    pub fn struct_ty<'ctx>(&'ctx self, fields: &[Type<'ctx>], packed: bool) -> Type<'ctx> {
        let mut raw_fields: Vec<LLVMTypeRef> = fields.iter().map(|t| t.raw).collect();
        // SAFETY: All `LLVMTypeRef` values belong to `self`.
        let raw = unsafe {
            LLVMStructTypeInContext(
                self.raw,
                raw_fields.as_mut_ptr(),
                raw_fields.len() as c_uint,
                LLVMBool::from(packed),
            )
        };
        Type::from_raw(raw)
    }

    pub fn named_struct_ty<'ctx>(&'ctx self, name: &str) -> Type<'ctx> {
        let cname = to_cstr(name);
        // SAFETY: `self.raw` is valid and `cname` is NUL-terminated.
        Type::from_raw(unsafe { LLVMStructCreateNamed(self.raw, cname.as_ptr()) })
    }

    pub fn set_struct_body<'ctx>(&'ctx self, struct_ty: Type<'ctx>, fields: &[Type<'ctx>], packed: bool) {
        let mut raw_fields: Vec<LLVMTypeRef> = fields.iter().map(|t| t.raw).collect();
        // SAFETY: `struct_ty` and `fields` belong to `self`.
        unsafe {
            LLVMStructSetBody(
                struct_ty.raw,
                raw_fields.as_mut_ptr(),
                raw_fields.len() as c_uint,
                LLVMBool::from(packed),
            );
        }
    }

    pub fn array_ty<'ctx>(&'ctx self, elem: Type<'ctx>, count: u64) -> Type<'ctx> {
        // SAFETY: `elem.raw` belongs to `self`.
        Type::from_raw(unsafe { LLVMArrayType2(elem.raw, count) })
    }

    pub fn const_i1(&self, v: bool) -> Value<'_> {
        self.const_int(self.i1_ty(), u64::from(v), false)
    }
    pub fn const_i8(&self, v: u8) -> Value<'_> {
        self.const_int(self.i8_ty(), u64::from(v), false)
    }
    pub fn const_i32(&self, v: i32) -> Value<'_> {
        self.const_int(self.i32_ty(), v as u64, true)
    }
    pub fn const_i64(&self, v: i64) -> Value<'_> {
        self.const_int(self.i64_ty(), v as u64, true)
    }
    pub fn const_f64(&self, v: f64) -> Value<'_> {
        // SAFETY: `f64_ty` is a valid real type.
        Value::from_raw(unsafe { LLVMConstReal(self.f64_ty().raw, v) })
    }
    pub fn const_int<'ctx>(&'ctx self, ty: Type<'ctx>, v: u64, sign_extend: bool) -> Value<'ctx> {
        // SAFETY: `ty.raw` belongs to `self`.
        Value::from_raw(unsafe { LLVMConstInt(ty.raw, v, LLVMBool::from(sign_extend)) })
    }
    pub fn const_null<'ctx>(&'ctx self, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: `ty.raw` belongs to `self`.
        Value::from_raw(unsafe { LLVMConstNull(ty.raw) })
    }
    pub fn const_null_ptr(&self) -> Value<'_> {
        // SAFETY: `ptr_ty` is an opaque pointer type.
        Value::from_raw(unsafe { LLVMConstPointerNull(self.ptr_ty().raw) })
    }
    pub fn undef<'ctx>(&'ctx self, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: `ty.raw` belongs to `self`.
        Value::from_raw(unsafe { LLVMGetUndef(ty.raw) })
    }
    pub fn poison<'ctx>(&'ctx self, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: `ty.raw` belongs to `self`.
        Value::from_raw(unsafe { LLVMGetPoison(ty.raw) })
    }
    pub fn const_bytes(&self, bytes: &[u8], null_terminate: bool) -> Value<'_> {
        // SAFETY: `bytes` is valid for `bytes.len()` bytes; `LLVMConstStringInContext2` copies it.
        Value::from_raw(unsafe {
            LLVMConstStringInContext2(
                self.raw,
                bytes.as_ptr().cast::<c_char>(),
                bytes.len(),
                LLVMBool::from(!null_terminate),
            )
        })
    }
    pub fn const_struct<'ctx>(&'ctx self, fields: &[Value<'ctx>], packed: bool) -> Value<'ctx> {
        let mut raw: Vec<LLVMValueRef> = fields.iter().map(|v| v.raw).collect();
        // SAFETY: All values belong to `self`.
        Value::from_raw(unsafe {
            LLVMConstStructInContext(self.raw, raw.as_mut_ptr(), raw.len() as c_uint, LLVMBool::from(packed))
        })
    }
    pub fn const_named_struct<'ctx>(&'ctx self, ty: Type<'ctx>, fields: &[Value<'ctx>]) -> Value<'ctx> {
        let mut raw: Vec<LLVMValueRef> = fields.iter().map(|v| v.raw).collect();
        // SAFETY: `ty` and `fields` belong to `self`.
        Value::from_raw(unsafe { LLVMConstNamedStruct(ty.raw, raw.as_mut_ptr(), raw.len() as c_uint) })
    }
    pub fn const_array<'ctx>(&'ctx self, elem_ty: Type<'ctx>, vals: &[Value<'ctx>]) -> Value<'ctx> {
        let mut raw: Vec<LLVMValueRef> = vals.iter().map(|v| v.raw).collect();
        // SAFETY: `elem_ty` and `vals` belong to `self`.
        Value::from_raw(unsafe { LLVMConstArray2(elem_ty.raw, raw.as_mut_ptr(), raw.len() as u64) })
    }
    pub fn const_inbounds_gep<'ctx>(
        &'ctx self,
        pointee_ty: Type<'ctx>,
        base: Value<'ctx>,
        indices: &[Value<'ctx>],
    ) -> Value<'ctx> {
        let mut raw: Vec<LLVMValueRef> = indices.iter().map(|v| v.raw).collect();
        // SAFETY: `pointee_ty`, `base`, and `indices` belong to `self`.
        Value::from_raw(unsafe {
            LLVMConstInBoundsGEP2(pointee_ty.raw, base.raw, raw.as_mut_ptr(), raw.len() as c_uint)
        })
    }
    pub fn const_ptr_to_int<'ctx>(&'ctx self, val: Value<'ctx>, int_ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: `val` and `int_ty` belong to `self`.
        Value::from_raw(unsafe { LLVMConstPtrToInt(val.raw, int_ty.raw) })
    }
    pub fn const_bitcast<'ctx>(&'ctx self, val: Value<'ctx>, dest_ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: `val` and `dest_ty` belong to `self`.
        Value::from_raw(unsafe { LLVMConstBitCast(val.raw, dest_ty.raw) })
    }

    pub fn append_block<'ctx>(&'ctx self, func: Function<'ctx>, name: &str) -> BasicBlock<'ctx> {
        let cname = to_cstr(name);
        // SAFETY: `self.raw` and `func.raw` belong to `self`.
        BasicBlock::from_raw(unsafe { LLVMAppendBasicBlockInContext(self.raw, func.raw, cname.as_ptr()) })
    }

    pub fn add_enum_attr<'ctx>(&'ctx self, func: Function<'ctx>, idx: c_uint, attr_name: &str, val: u64) {
        // SAFETY: `attr_name` bytes are passed with exact length.
        let kind = unsafe { LLVMGetEnumAttributeKindForName(attr_name.as_ptr().cast::<c_char>(), attr_name.len()) };
        if kind == 0 {
            return;
        }
        // SAFETY: `kind` is a valid non-zero LLVM enum attribute kind in `self.raw`.
        unsafe {
            let attr = LLVMCreateEnumAttribute(self.raw, kind, val);
            LLVMAddAttributeAtIndex(func.raw, idx, attr);
        }
    }

    pub fn add_str_attr<'ctx>(&'ctx self, func: Function<'ctx>, idx: c_uint, key: &str, val: &str) {
        // SAFETY: `key` and `val` slices are passed with exact lengths.
        unsafe {
            let attr = LLVMCreateStringAttribute(
                self.raw,
                key.as_ptr().cast::<c_char>(),
                key.len() as c_uint,
                val.as_ptr().cast::<c_char>(),
                val.len() as c_uint,
            );
            LLVMAddAttributeAtIndex(func.raw, idx, attr);
        }
    }
}

impl Default for Context {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: `self.raw` was created by `LLVMContextCreate` and all modules/builders
        // borrowed `&self` so they have already been dropped.
        unsafe { LLVMContextDispose(self.raw) };
    }
}

/// Owned `LLVMModuleRef` tied to a [`Context`].
pub struct Module<'ctx> {
    raw: LLVMModuleRef,
    ctx: &'ctx Context,
}

impl<'ctx> Module<'ctx> {
    pub fn ctx(&self) -> &'ctx Context {
        self.ctx
    }

    pub fn add_global(&self, ty: Type<'ctx>, name: &str) -> Global<'ctx> {
        let cname = to_cstr(name);
        // SAFETY: `self.raw` and `ty.raw` belong to `self.ctx`.
        let raw = unsafe { LLVMAddGlobalInAddressSpace(self.raw, ty.raw, cname.as_ptr(), 0) };
        Global { raw, _ctx: PhantomData }
    }

    pub fn get_global(&self, name: &str) -> Option<Global<'ctx>> {
        let cname = to_cstr(name);
        // SAFETY: `self.raw` is valid.
        let raw = unsafe { LLVMGetNamedGlobal(self.raw, cname.as_ptr()) };
        if raw.is_null() { None } else { Some(Global { raw, _ctx: PhantomData }) }
    }

    pub fn add_alias(&self, ty: Type<'ctx>, aliasee: Value<'ctx>, name: &str) -> Global<'ctx> {
        let cname = to_cstr(name);
        // SAFETY: `self.raw`, `ty.raw`, and `aliasee.raw` belong to `self.ctx`.
        let raw = unsafe { LLVMAddAlias2(self.raw, ty.raw, 0, aliasee.raw, cname.as_ptr()) };
        Global { raw, _ctx: PhantomData }
    }

    pub fn add_function(&self, name: &str, fn_ty: Type<'ctx>) -> Function<'ctx> {
        let cname = to_cstr(name);
        // SAFETY: `self.raw` and `fn_ty.raw` belong to `self.ctx`.
        let raw = unsafe { LLVMAddFunction(self.raw, cname.as_ptr(), fn_ty.raw) };
        Function { raw, _ctx: PhantomData }
    }

    pub fn get_function(&self, name: &str) -> Option<Function<'ctx>> {
        let cname = to_cstr(name);
        // SAFETY: `self.raw` is valid.
        let raw = unsafe { LLVMGetNamedFunction(self.raw, cname.as_ptr()) };
        if raw.is_null() { None } else { Some(Function { raw, _ctx: PhantomData }) }
    }

    pub fn get_or_add_function(&self, name: &str, fn_ty: Type<'ctx>) -> Function<'ctx> {
        self.get_function(name).unwrap_or_else(|| self.add_function(name, fn_ty))
    }

    /// Looks up and declares an LLVM intrinsic (e.g. `"llvm.fptosi.sat"`, `"llvm.fabs"`, `"llvm.memcpy"`).
    /// Returns `(fn_value, fn_type)`.
    pub fn declare_intrinsic(&self, name: &str, overloaded_tys: &[Type<'ctx>]) -> Option<(Function<'ctx>, Type<'ctx>)> {
        // SAFETY: `name` bytes are passed with exact length.
        let id = unsafe { LLVMLookupIntrinsicID(name.as_ptr().cast::<c_char>(), name.len()) };
        if id == 0 {
            return None;
        }
        let mut raw_tys: Vec<LLVMTypeRef> = overloaded_tys.iter().map(|t| t.raw).collect();
        // SAFETY: `id` is a valid LLVM intrinsic ID and `raw_tys` belong to `self.ctx`.
        let fn_raw = unsafe { LLVMGetIntrinsicDeclaration(self.raw, id, raw_tys.as_mut_ptr(), raw_tys.len()) };
        // SAFETY: same valid `id` and `raw_tys`.
        let ty_raw = unsafe { LLVMIntrinsicGetType(self.ctx.raw, id, raw_tys.as_mut_ptr(), raw_tys.len()) };
        if fn_raw.is_null() || ty_raw.is_null() {
            None
        } else {
            Some((Function { raw: fn_raw, _ctx: PhantomData }, Type::from_raw(ty_raw)))
        }
    }

    /// Parses textual LLVM IR and links it into this module via `llvm::Linker::linkModules`.
    pub fn link_ir_text(&self, ir: &str) -> Result<(), String> {
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        // SAFETY: `self.raw` is valid; `ir` bytes live for the duration of the call.
        let rc = unsafe { ferrits_link_ir_text(self.raw, ir.as_ptr().cast::<c_char>(), ir.len(), &mut err_ptr) };
        if rc == 0 {
            if !err_ptr.is_null() {
                let _ = take_owned_cstr(err_ptr);
            }
            Ok(())
        } else {
            let msg = take_owned_cstr(err_ptr);
            Err(if msg.is_empty() { format!("link_ir_text failed with code {rc}") } else { msg })
        }
    }

    /// Verifies the module with LLVM's IR verifier (`LLVMReturnStatusAction`).
    pub fn verify(&self) -> Result<(), String> {
        let mut msg: *mut c_char = std::ptr::null_mut();
        // SAFETY: `action = 2` is `LLVMReturnStatusAction`; `msg` is freed via `LLVMDisposeMessage`.
        let failed = unsafe { LLVMVerifyModule(self.raw, 2, &mut msg) };
        let text = if msg.is_null() {
            String::new()
        } else {
            // SAFETY: `msg` was allocated by `LLVMVerifyModule` and is NUL-terminated.
            let s = unsafe { CStr::from_ptr(msg) }.to_string_lossy().into_owned();
            // SAFETY: `msg` must be disposed with `LLVMDisposeMessage`.
            unsafe { LLVMDisposeMessage(msg) };
            s
        };
        if failed == 0 { Ok(()) } else { Err(text) }
    }

    /// Formats the module to textual LLVM IR (for `--emit llvm-ir` or diagnostics).
    pub fn print_to_string(&self) -> String {
        // SAFETY: `self.raw` is valid; result is freed via `LLVMDisposeMessage`.
        let ptr = unsafe { LLVMPrintModuleToString(self.raw) };
        if ptr.is_null() {
            return String::new();
        }
        // SAFETY: `ptr` is NUL-terminated and allocated by LLVM.
        let s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
        // SAFETY: `ptr` must be disposed with `LLVMDisposeMessage`.
        unsafe { LLVMDisposeMessage(ptr) };
        s
    }

    /// Compiles this module directly through LLVM's New Pass Manager and `TargetMachine`
    /// without formatting or reparsing textual `.ll`.
    pub fn compile(&self, out_path: &Path, opts: &CodegenOpts) -> Result<CompileStats, String> {
        let out_c = CString::new(out_path.to_string_lossy().as_bytes())
            .map_err(|_| format!("output path contains NUL byte: {}", out_path.display()))?;
        let triple_c = CString::new(opts.triple.as_bytes())
            .map_err(|_| "target triple contains NUL byte".to_string())?;
        let cpu_c = CString::new(opts.cpu.as_bytes())
            .map_err(|_| "target CPU contains NUL byte".to_string())?;
        let features_c = CString::new(opts.features.as_bytes())
            .map_err(|_| "target features contain NUL byte".to_string())?;
        let mut stats = CompileStats::default();
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        // SAFETY: `self.raw` is a valid `LLVMModuleRef`; all C strings are NUL-terminated.
        let rc = unsafe {
            ferrits_compile_module(
                self.raw,
                out_c.as_ptr(),
                triple_c.as_ptr(),
                cpu_c.as_ptr(),
                features_c.as_ptr(),
                opts.opt.as_i32(),
                opts.lto.as_i32(),
                i32::from(opts.pic),
                i32::from(opts.function_sections),
                i32::from(opts.data_sections),
                i32::from(opts.o3_extra_tuning),
                &mut stats,
                &mut err_ptr,
            )
        };
        if rc == 0 {
            if !err_ptr.is_null() {
                let _ = take_owned_cstr(err_ptr);
            }
            Ok(stats)
        } else {
            let msg = take_owned_cstr(err_ptr);
            Err(if msg.is_empty() { format!("LLVM module codegen failed with code {rc}") } else { msg })
        }
    }
}

impl Drop for Module<'_> {
    fn drop(&mut self) {
        // SAFETY: `self.raw` was created by `LLVMModuleCreateWithNameInContext` and not yet disposed.
        unsafe { LLVMDisposeModule(self.raw) };
    }
}

#[derive(Clone, Copy)]
pub struct Type<'ctx> {
    raw: LLVMTypeRef,
    _ctx: PhantomData<&'ctx Context>,
}

impl<'ctx> Type<'ctx> {
    fn from_raw(raw: LLVMTypeRef) -> Self {
        debug_assert!(!raw.is_null());
        Self { raw, _ctx: PhantomData }
    }
}

#[derive(Clone, Copy)]
pub struct Value<'ctx> {
    raw: LLVMValueRef,
    _ctx: PhantomData<&'ctx Context>,
}

impl<'ctx> Value<'ctx> {
    fn from_raw(raw: LLVMValueRef) -> Self {
        debug_assert!(!raw.is_null());
        Self { raw, _ctx: PhantomData }
    }

    pub fn set_alignment(self, bytes: u32) -> Self {
        // SAFETY: `self.raw` is a valid instruction/alloca/global in its context.
        unsafe { LLVMSetAlignment(self.raw, bytes) };
        self
    }

    pub fn set_tail_call(self, kind: TailCallKind) -> Self {
        // SAFETY: `self.raw` is a call instruction.
        unsafe { LLVMSetTailCallKind(self.raw, kind) };
        self
    }

    pub fn set_call_conv(self, cc: u32) -> Self {
        // SAFETY: `self.raw` is a call/invoke instruction.
        unsafe { LLVMSetInstructionCallConv(self.raw, cc) };
        self
    }

    pub fn set_fast_math(self, flags: c_uint) -> Self {
        // SAFETY: `LLVMCanValueUseFastMathFlags` guards against constant-folded
        // FP operations (`ConstantFP`), which cannot accept fast-math flags.
        unsafe {
            if LLVMCanValueUseFastMathFlags(self.raw) != 0 {
                LLVMSetFastMathFlags(self.raw, flags);
            }
        }
        self
    }

    pub fn attach_branch_weights(self, weights: &[u32]) -> Self {
        // SAFETY: `weights` slice is valid for the call duration.
        unsafe { ferrits_attach_branch_weights(self.raw, weights.as_ptr(), weights.len()) };
        self
    }

    pub fn attach_range(self, lo: u64, hi: u64, bits: u32) -> Self {
        // SAFETY: `self.raw` is a valid instruction.
        unsafe { ferrits_attach_range_md(self.raw, lo, hi, bits) };
        self
    }

    pub fn attach_tbaa(self, root: &str, ty_name: &str, offset: u64, is_const: bool) -> Self {
        let c_root = to_cstr(root);
        let c_ty = to_cstr(ty_name);
        // SAFETY: `self.raw` is a valid load/store instruction and strings are NUL-terminated.
        unsafe { ferrits_attach_tbaa(self.raw, c_root.as_ptr(), c_ty.as_ptr(), offset, i32::from(is_const)) };
        self
    }

    pub fn add_case(self, on_val: Value<'ctx>, dest: BasicBlock<'ctx>) {
        // SAFETY: `self.raw` is a switch instruction.
        unsafe { LLVMAddCase(self.raw, on_val.raw, dest.raw) };
    }

    pub fn add_incoming(self, values: &[Value<'ctx>], blocks: &[BasicBlock<'ctx>]) {
        assert_eq!(values.len(), blocks.len());
        let mut raw_v: Vec<LLVMValueRef> = values.iter().map(|v| v.raw).collect();
        let mut raw_b: Vec<LLVMBasicBlockRef> = blocks.iter().map(|b| b.raw).collect();
        // SAFETY: `self.raw` is a phi node and slices have equal length.
        unsafe { LLVMAddIncoming(self.raw, raw_v.as_mut_ptr(), raw_b.as_mut_ptr(), raw_v.len() as c_uint) };
    }

    pub fn add_clause(self, clause: Value<'ctx>) {
        // SAFETY: `self.raw` is a landingpad instruction.
        unsafe { LLVMAddClause(self.raw, clause.raw) };
    }

    pub fn set_cleanup(self, cleanup: bool) {
        // SAFETY: `self.raw` is a landingpad instruction.
        unsafe { LLVMSetCleanup(self.raw, LLVMBool::from(cleanup)) };
    }
}

#[derive(Clone, Copy)]
pub struct Global<'ctx> {
    raw: LLVMValueRef,
    _ctx: PhantomData<&'ctx Context>,
}

impl<'ctx> Global<'ctx> {
    pub fn as_value(self) -> Value<'ctx> {
        Value::from_raw(self.raw)
    }
    pub fn set_initializer(self, val: Value<'ctx>) -> Self {
        // SAFETY: `self.raw` is a global variable and `val` is a constant in the same context.
        unsafe { LLVMSetInitializer(self.raw, val.raw) };
        self
    }
    pub fn set_constant(self, is_const: bool) -> Self {
        // SAFETY: `self.raw` is a global variable.
        unsafe { LLVMSetGlobalConstant(self.raw, LLVMBool::from(is_const)) };
        self
    }
    pub fn set_linkage(self, linkage: Linkage) -> Self {
        // SAFETY: `self.raw` is a global value.
        unsafe { LLVMSetLinkage(self.raw, linkage) };
        self
    }
    pub fn set_unnamed_addr(self, ua: UnnamedAddr) -> Self {
        // SAFETY: `self.raw` is a global value.
        unsafe { LLVMSetUnnamedAddress(self.raw, ua) };
        self
    }
    pub fn set_alignment(self, bytes: u32) -> Self {
        // SAFETY: `self.raw` is a global value.
        unsafe { LLVMSetAlignment(self.raw, bytes) };
        self
    }
    pub fn set_thread_local(self, mode: ThreadLocalMode) -> Self {
        // SAFETY: `self.raw` is a global variable.
        unsafe { LLVMSetThreadLocalMode(self.raw, mode) };
        self
    }
}

#[derive(Clone, Copy)]
pub struct Function<'ctx> {
    raw: LLVMValueRef,
    _ctx: PhantomData<&'ctx Context>,
}

impl<'ctx> Function<'ctx> {
    pub fn as_value(self) -> Value<'ctx> {
        Value::from_raw(self.raw)
    }
    pub fn param(self, index: u32) -> Value<'ctx> {
        // SAFETY: `self.raw` is a valid function value; caller guarantees index < param_count.
        Value::from_raw(unsafe { LLVMGetParam(self.raw, index) })
    }
    pub fn set_linkage(self, linkage: Linkage) -> Self {
        // SAFETY: `self.raw` is a function global value.
        unsafe { LLVMSetLinkage(self.raw, linkage) };
        self
    }
    pub fn set_personality(self, pers: Function<'ctx>) -> Self {
        // SAFETY: `self.raw` and `pers.raw` are function values in the same context.
        unsafe { LLVMSetPersonalityFn(self.raw, pers.raw) };
        self
    }
    pub fn set_call_conv(self, cc: u32) -> Self {
        // SAFETY: `self.raw` is a function value.
        unsafe { LLVMSetFunctionCallConv(self.raw, cc) };
        self
    }
}

#[derive(Clone, Copy)]
pub struct BasicBlock<'ctx> {
    raw: LLVMBasicBlockRef,
    _ctx: PhantomData<&'ctx Context>,
}

impl<'ctx> BasicBlock<'ctx> {
    fn from_raw(raw: LLVMBasicBlockRef) -> Self {
        debug_assert!(!raw.is_null());
        Self { raw, _ctx: PhantomData }
    }
}

/// Owned `LLVMBuilderRef` tied to a [`Context`].
pub struct Builder<'ctx> {
    raw: LLVMBuilderRef,
    _ctx: PhantomData<&'ctx Context>,
}

impl<'ctx> Builder<'ctx> {
    pub fn position_at_end(&self, bb: BasicBlock<'ctx>) {
        // SAFETY: `self.raw` and `bb.raw` belong to the same context.
        unsafe { LLVMPositionBuilderAtEnd(self.raw, bb.raw) };
    }

    pub fn current_block(&self) -> Option<BasicBlock<'ctx>> {
        // SAFETY: `self.raw` is valid.
        let bb = unsafe { LLVMGetInsertBlock(self.raw) };
        if bb.is_null() { None } else { Some(BasicBlock::from_raw(bb)) }
    }

    // Terminators
    pub fn ret_void(&self) -> Value<'ctx> {
        // SAFETY: builder is positioned at a valid block.
        Value::from_raw(unsafe { LLVMBuildRetVoid(self.raw) })
    }
    pub fn ret(&self, v: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: builder is positioned and `v` belongs to the same context.
        Value::from_raw(unsafe { LLVMBuildRet(self.raw, v.raw) })
    }
    pub fn br(&self, dest: BasicBlock<'ctx>) -> Value<'ctx> {
        // SAFETY: builder is positioned and `dest` belongs to the same function.
        Value::from_raw(unsafe { LLVMBuildBr(self.raw, dest.raw) })
    }
    pub fn cond_br(&self, cond: Value<'ctx>, then_bb: BasicBlock<'ctx>, else_bb: BasicBlock<'ctx>) -> Value<'ctx> {
        // SAFETY: builder is positioned and operands belong to the same context.
        Value::from_raw(unsafe { LLVMBuildCondBr(self.raw, cond.raw, then_bb.raw, else_bb.raw) })
    }
    pub fn switch(&self, val: Value<'ctx>, default_bb: BasicBlock<'ctx>, num_cases: u32) -> Value<'ctx> {
        // SAFETY: builder is positioned and operands belong to the same context.
        Value::from_raw(unsafe { LLVMBuildSwitch(self.raw, val.raw, default_bb.raw, num_cases) })
    }
    pub fn invoke(
        &self,
        fn_ty: Type<'ctx>,
        callee: Value<'ctx>,
        args: &[Value<'ctx>],
        then_bb: BasicBlock<'ctx>,
        catch_bb: BasicBlock<'ctx>,
    ) -> Value<'ctx> {
        let mut raw_args: Vec<LLVMValueRef> = args.iter().map(|v| v.raw).collect();
        // SAFETY: all handles belong to the same context.
        Value::from_raw(unsafe {
            LLVMBuildInvoke2(
                self.raw,
                fn_ty.raw,
                callee.raw,
                raw_args.as_mut_ptr(),
                raw_args.len() as c_uint,
                then_bb.raw,
                catch_bb.raw,
                empty_cstr(),
            )
        })
    }
    pub fn resume(&self, exn: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: builder is positioned.
        Value::from_raw(unsafe { LLVMBuildResume(self.raw, exn.raw) })
    }
    pub fn unreachable(&self) -> Value<'ctx> {
        // SAFETY: builder is positioned.
        Value::from_raw(unsafe { LLVMBuildUnreachable(self.raw) })
    }

    // Memory
    pub fn alloca(&self, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: builder is positioned and `ty` belongs to the same context.
        Value::from_raw(unsafe { LLVMBuildAlloca(self.raw, ty.raw, empty_cstr()) })
    }
    pub fn load(&self, ty: Type<'ctx>, ptr: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: builder is positioned and operands belong to the same context.
        Value::from_raw(unsafe { LLVMBuildLoad2(self.raw, ty.raw, ptr.raw, empty_cstr()) })
    }
    pub fn store(&self, val: Value<'ctx>, ptr: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: builder is positioned and operands belong to the same context.
        Value::from_raw(unsafe { LLVMBuildStore(self.raw, val.raw, ptr.raw) })
    }
    pub fn gep(&self, ty: Type<'ctx>, ptr: Value<'ctx>, indices: &[Value<'ctx>]) -> Value<'ctx> {
        let mut raw: Vec<LLVMValueRef> = indices.iter().map(|v| v.raw).collect();
        // SAFETY: all handles belong to the same context.
        Value::from_raw(unsafe {
            LLVMBuildGEP2(self.raw, ty.raw, ptr.raw, raw.as_mut_ptr(), raw.len() as c_uint, empty_cstr())
        })
    }
    pub fn inbounds_gep(&self, ty: Type<'ctx>, ptr: Value<'ctx>, indices: &[Value<'ctx>]) -> Value<'ctx> {
        let mut raw: Vec<LLVMValueRef> = indices.iter().map(|v| v.raw).collect();
        // SAFETY: all handles belong to the same context.
        Value::from_raw(unsafe {
            LLVMBuildInBoundsGEP2(self.raw, ty.raw, ptr.raw, raw.as_mut_ptr(), raw.len() as c_uint, empty_cstr())
        })
    }
    pub fn struct_gep(&self, ty: Type<'ctx>, ptr: Value<'ctx>, idx: u32) -> Value<'ctx> {
        // SAFETY: all handles belong to the same context.
        Value::from_raw(unsafe { LLVMBuildStructGEP2(self.raw, ty.raw, ptr.raw, idx, empty_cstr()) })
    }
    pub fn fence(&self, ordering: AtomicOrdering, single_thread: bool) -> Value<'ctx> {
        // SAFETY: builder is positioned.
        Value::from_raw(unsafe { LLVMBuildFence(self.raw, ordering, LLVMBool::from(single_thread), empty_cstr()) })
    }
    pub fn atomic_rmw(
        &self,
        op: AtomicRmwBinOp,
        ptr: Value<'ctx>,
        val: Value<'ctx>,
        ordering: AtomicOrdering,
        single_thread: bool,
    ) -> Value<'ctx> {
        // SAFETY: all handles belong to the same context.
        Value::from_raw(unsafe {
            LLVMBuildAtomicRMW(self.raw, op, ptr.raw, val.raw, ordering, LLVMBool::from(single_thread))
        })
    }
    pub fn cmpxchg(
        &self,
        ptr: Value<'ctx>,
        cmp: Value<'ctx>,
        new_val: Value<'ctx>,
        success_ordering: AtomicOrdering,
        failure_ordering: AtomicOrdering,
        single_thread: bool,
    ) -> Value<'ctx> {
        // SAFETY: all handles belong to the same context.
        Value::from_raw(unsafe {
            LLVMBuildAtomicCmpXchg(
                self.raw,
                ptr.raw,
                cmp.raw,
                new_val.raw,
                success_ordering,
                failure_ordering,
                LLVMBool::from(single_thread),
            )
        })
    }

    // Integer / Bitwise / Float ops
    pub fn add(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildAdd(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn nsw_add(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildNSWAdd(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn nuw_add(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildNUWAdd(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn sub(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildSub(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn nsw_sub(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildNSWSub(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn nuw_sub(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildNUWSub(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn mul(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildMul(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn nsw_mul(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildNSWMul(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn nuw_mul(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildNUWMul(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn udiv(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildUDiv(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn sdiv(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildSDiv(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn urem(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildURem(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn srem(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildSRem(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn shl(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildShl(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn lshr(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildLShr(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn ashr(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildAShr(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn and(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildAnd(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn or(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildOr(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn xor(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildXor(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn neg(&self, v: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and value.
        Value::from_raw(unsafe { LLVMBuildNeg(self.raw, v.raw, empty_cstr()) })
    }
    pub fn not(&self, v: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and value.
        Value::from_raw(unsafe { LLVMBuildNot(self.raw, v.raw, empty_cstr()) })
    }

    pub fn fadd(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildFAdd(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn fsub(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildFSub(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn fmul(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildFMul(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn fdiv(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildFDiv(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn frem(&self, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and values.
        Value::from_raw(unsafe { LLVMBuildFRem(self.raw, l.raw, r.raw, empty_cstr()) })
    }
    pub fn fneg(&self, v: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and value.
        Value::from_raw(unsafe { LLVMBuildFNeg(self.raw, v.raw, empty_cstr()) })
    }

    // Casts
    pub fn trunc(&self, v: Value<'ctx>, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and operands.
        Value::from_raw(unsafe { LLVMBuildTrunc(self.raw, v.raw, ty.raw, empty_cstr()) })
    }
    pub fn zext(&self, v: Value<'ctx>, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and operands.
        Value::from_raw(unsafe { LLVMBuildZExt(self.raw, v.raw, ty.raw, empty_cstr()) })
    }
    pub fn sext(&self, v: Value<'ctx>, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and operands.
        Value::from_raw(unsafe { LLVMBuildSExt(self.raw, v.raw, ty.raw, empty_cstr()) })
    }
    pub fn fptoui(&self, v: Value<'ctx>, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and operands.
        Value::from_raw(unsafe { LLVMBuildFPToUI(self.raw, v.raw, ty.raw, empty_cstr()) })
    }
    pub fn fptosi(&self, v: Value<'ctx>, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and operands.
        Value::from_raw(unsafe { LLVMBuildFPToSI(self.raw, v.raw, ty.raw, empty_cstr()) })
    }
    pub fn uitofp(&self, v: Value<'ctx>, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and operands.
        Value::from_raw(unsafe { LLVMBuildUIToFP(self.raw, v.raw, ty.raw, empty_cstr()) })
    }
    pub fn sitofp(&self, v: Value<'ctx>, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and operands.
        Value::from_raw(unsafe { LLVMBuildSIToFP(self.raw, v.raw, ty.raw, empty_cstr()) })
    }
    pub fn fptrunc(&self, v: Value<'ctx>, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and operands.
        Value::from_raw(unsafe { LLVMBuildFPTrunc(self.raw, v.raw, ty.raw, empty_cstr()) })
    }
    pub fn fpext(&self, v: Value<'ctx>, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and operands.
        Value::from_raw(unsafe { LLVMBuildFPExt(self.raw, v.raw, ty.raw, empty_cstr()) })
    }
    pub fn ptr_to_int(&self, v: Value<'ctx>, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and operands.
        Value::from_raw(unsafe { LLVMBuildPtrToInt(self.raw, v.raw, ty.raw, empty_cstr()) })
    }
    pub fn int_to_ptr(&self, v: Value<'ctx>, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and operands.
        Value::from_raw(unsafe { LLVMBuildIntToPtr(self.raw, v.raw, ty.raw, empty_cstr()) })
    }
    pub fn bitcast(&self, v: Value<'ctx>, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and operands.
        Value::from_raw(unsafe { LLVMBuildBitCast(self.raw, v.raw, ty.raw, empty_cstr()) })
    }

    // Comparisons, Select, Phi, Aggregates, Calls, EH
    pub fn icmp(&self, pred: IntPred, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and operands.
        Value::from_raw(unsafe { LLVMBuildICmp(self.raw, pred, l.raw, r.raw, empty_cstr()) })
    }
    pub fn fcmp(&self, pred: RealPred, l: Value<'ctx>, r: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and operands.
        Value::from_raw(unsafe { LLVMBuildFCmp(self.raw, pred, l.raw, r.raw, empty_cstr()) })
    }
    pub fn select(&self, cond: Value<'ctx>, t: Value<'ctx>, f: Value<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and operands.
        Value::from_raw(unsafe { LLVMBuildSelect(self.raw, cond.raw, t.raw, f.raw, empty_cstr()) })
    }
    pub fn phi(&self, ty: Type<'ctx>) -> Value<'ctx> {
        // SAFETY: valid builder and type.
        Value::from_raw(unsafe { LLVMBuildPhi(self.raw, ty.raw, empty_cstr()) })
    }
    pub fn extract_value(&self, agg: Value<'ctx>, idx: u32) -> Value<'ctx> {
        // SAFETY: valid builder and aggregate.
        Value::from_raw(unsafe { LLVMBuildExtractValue(self.raw, agg.raw, idx, empty_cstr()) })
    }
    pub fn insert_value(&self, agg: Value<'ctx>, elt: Value<'ctx>, idx: u32) -> Value<'ctx> {
        // SAFETY: valid builder and aggregate.
        Value::from_raw(unsafe { LLVMBuildInsertValue(self.raw, agg.raw, elt.raw, idx, empty_cstr()) })
    }
    pub fn call(&self, fn_ty: Type<'ctx>, callee: Value<'ctx>, args: &[Value<'ctx>]) -> Value<'ctx> {
        let mut raw_args: Vec<LLVMValueRef> = args.iter().map(|v| v.raw).collect();
        // SAFETY: all handles belong to the same context.
        Value::from_raw(unsafe {
            LLVMBuildCall2(
                self.raw,
                fn_ty.raw,
                callee.raw,
                raw_args.as_mut_ptr(),
                raw_args.len() as c_uint,
                empty_cstr(),
            )
        })
    }
    pub fn landing_pad(&self, ty: Type<'ctx>, pers_fn: Option<Function<'ctx>>, num_clauses: u32) -> Value<'ctx> {
        let pers = pers_fn.map_or(std::ptr::null_mut(), |f| f.raw);
        // SAFETY: all handles belong to the same context.
        Value::from_raw(unsafe { LLVMBuildLandingPad(self.raw, ty.raw, pers, num_clauses, empty_cstr()) })
    }
}

impl Drop for Builder<'_> {
    fn drop(&mut self) {
        // SAFETY: `self.raw` was created by `LLVMCreateBuilderInContext` and not yet disposed.
        unsafe { LLVMDisposeBuilder(self.raw) };
    }
}

// Keep unused `c_void` out of clippy warnings if unneeded.
const _: Option<*mut c_void> = None;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LtoMode, OptLevel, elf_link};

    #[test]
    fn builds_and_executes_module_directly_via_ir_builder_without_text_ir() {
        if !crate::available() || !crate::has_lld() || elf_link::host_elf_env().is_none() {
            return;
        }
        let ctx = Context::new();
        let module = ctx.create_module("direct_builder_test");
        let b = ctx.create_builder();

        let i32_t = ctx.i32_ty();
        let i64_t = ctx.i64_ty();
        let ptr_t = ctx.ptr_ty();

        // Struct `{ i32, i64 }` to exercise named structs, allocas, struct GEP, TBAA, branch weights.
        let pair_t = ctx.named_struct_ty("Pair");
        ctx.set_struct_body(pair_t, &[i32_t, i64_t], false);

        // `i32 @sum_up_to(i32 %n)` via loop + alloca + branch weights + TBAA.
        let sum_ty = ctx.fn_ty(i32_t, &[i32_t], false);
        let sum_fn = module.add_function("sum_up_to", sum_ty);
        sum_fn.set_linkage(Linkage::Internal);
        ctx.add_enum_attr(sum_fn, ATTR_FN_INDEX, "nounwind", 0);

        let entry = ctx.append_block(sum_fn, "entry");
        let loop_hdr = ctx.append_block(sum_fn, "loop.hdr");
        let loop_body = ctx.append_block(sum_fn, "loop.body");
        let exit = ctx.append_block(sum_fn, "exit");

        b.position_at_end(entry);
        let acc = b.alloca(i32_t).set_alignment(4);
        let idx = b.alloca(i32_t).set_alignment(4);
        b.store(ctx.const_i32(0), acc).set_alignment(4).attach_tbaa("ferrits", "acc", 0, false);
        b.store(ctx.const_i32(1), idx).set_alignment(4);
        b.br(loop_hdr);

        b.position_at_end(loop_hdr);
        let cur = b.load(i32_t, idx).set_alignment(4);
        let cond = b.icmp(IntPred::Sle, cur, sum_fn.param(0));
        b.cond_br(cond, loop_body, exit).attach_branch_weights(&[2000, 1]);

        b.position_at_end(loop_body);
        let prev = b.load(i32_t, acc).set_alignment(4).attach_tbaa("ferrits", "acc", 0, false);
        let next_acc = b.nsw_add(prev, cur);
        b.store(next_acc, acc).set_alignment(4).attach_tbaa("ferrits", "acc", 0, false);
        let next_i = b.nsw_add(cur, ctx.const_i32(1));
        b.store(next_i, idx).set_alignment(4);
        b.br(loop_hdr);

        b.position_at_end(exit);
        let res = b.load(i32_t, acc).set_alignment(4);
        b.ret(res);

        // `i32 @main()` calls `sum_up_to(10)` (= 55), stores in `Pair`, returns 55.
        let main_ty = ctx.fn_ty(i32_t, &[], false);
        let main_fn = module.add_function("main", main_ty);
        let m_entry = ctx.append_block(main_fn, "entry");
        b.position_at_end(m_entry);
        let p = b.alloca(pair_t).set_alignment(8);
        let s = b.call(sum_ty, sum_fn.as_value(), &[ctx.const_i32(10)]);
        let f0 = b.struct_gep(pair_t, p, 0);
        b.store(s, f0).set_alignment(4);
        let loaded = b.load(i32_t, f0).set_alignment(4);
        let _ = ptr_t;
        b.ret(loaded);

        module.verify().expect("direct IRBuilder module must verify");

        // Also test linking a small textual IR helper cleanly into the same module.
        module
            .link_ir_text("define internal i32 @helper_zero() { ret i32 0 }\n")
            .expect("link_ir_text into IRBuilder module");
        module.verify().expect("module verifies after link_ir_text");

        let dir = std::env::temp_dir().join(format!("ferrits_irbuilder_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let obj = dir.join("direct.o");
        let exe = dir.join("direct_bin");

        let stats = module
            .compile(
                &obj,
                &CodegenOpts {
                    triple: String::new(),
                    cpu: String::new(),
                    features: String::new(),
                    opt: OptLevel::O3,
                    lto: LtoMode::Off,
                    pic: false,
                    function_sections: true,
                    data_sections: true,
                    o3_extra_tuning: true,
                },
            )
            .expect("direct Module::compile");
        assert_eq!(stats.parse_us, 0, "direct Module::compile must spend 0 us parsing text IR");

        elf_link::link_elf_executable(&elf_link::ElfLinkSpec {
            target_triple: None,
            output: &exe,
            objects: std::slice::from_ref(&obj),
            extra_inputs: &[],
            runtime: &[],
            system_libs: &[],
            ldflags_user: &[],
            opt: OptLevel::O3,
            lto: LtoMode::Off,
            thinlto_cache_dir: None,
            pie: false,
            gc_sections: true,
            icf_safe: true,
            strip_all: true,
            o3_extra_tuning: true,
        })
        .expect("link_elf_executable");

        let status = std::process::Command::new(&exe).status().expect("run direct IRBuilder binary");
        assert_eq!(status.code(), Some(55));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
