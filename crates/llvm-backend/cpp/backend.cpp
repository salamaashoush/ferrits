// Direct in-process LLVM codegen and LLD linking bridge for ferrits.
//
// Exposes a tiny C ABI so Rust code in `crates/llvm-backend` can parse LLVM IR
// directly from memory, run the New Pass Manager pipelines (`O0`..`O3`/`Os`/`Oz`
// and Thin/Fat LTO pre-link), emit native object files or LTO bitcode, and link
// ELF binaries in-process via LLD without spawning `clang`.

#include <chrono>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <string>
#include <vector>

#include "llvm-c/Core.h"
#include "llvm/Config/llvm-config.h"
#include "llvm/Analysis/CGSCCPassManager.h"
#include "llvm/Analysis/LoopAnalysisManager.h"
#include "llvm/Analysis/ModuleSummaryAnalysis.h"
#include "llvm/Bitcode/BitcodeWriter.h"
#include "llvm/IR/Constants.h"
#include "llvm/IR/GlobalVariable.h"
#include "llvm/IR/Instructions.h"
#include "llvm/IR/LLVMContext.h"
#include "llvm/IR/LegacyPassManager.h"
#include "llvm/IR/MDBuilder.h"
#include "llvm/IR/Module.h"
#include "llvm/IR/PassManager.h"
#include "llvm/IRReader/IRReader.h"
#include "llvm/Linker/Linker.h"
#include "llvm/MC/TargetRegistry.h"
#include "llvm/Object/ArchiveWriter.h"
#include "llvm/Passes/OptimizationLevel.h"
#include "llvm/Passes/PassBuilder.h"
#include "llvm/Support/CommandLine.h"
#include "llvm/Support/FileSystem.h"
#include "llvm/Support/MemoryBuffer.h"
#include "llvm/Support/SourceMgr.h"
#include "llvm/Support/TargetSelect.h"
#include "llvm/Support/raw_ostream.h"
#include "llvm/Target/TargetMachine.h"
#include "llvm/Target/TargetOptions.h"
#include "llvm/TargetParser/Host.h"
#include "llvm/TargetParser/Triple.h"

#ifdef FERRITS_HAS_LLD
#include "lld/Common/Driver.h"
LLD_HAS_DRIVER(elf)
#endif
#ifdef FERRITS_HAS_LLD_WASM
#ifndef FERRITS_HAS_LLD
#include "lld/Common/Driver.h"
#endif
LLD_HAS_DRIVER(wasm)
#endif
#ifdef FERRITS_HAS_LLD_MACHO
#if !defined(FERRITS_HAS_LLD) && !defined(FERRITS_HAS_LLD_WASM)
#include "lld/Common/Driver.h"
#endif
LLD_HAS_DRIVER(macho)
#endif

// LLVM 21 switched TargetRegistry::lookupTarget, Target::createTargetMachine,
// and Module::setTargetTriple from StringRef/std::string to llvm::Triple.
#if LLVM_VERSION_MAJOR >= 21
#define FERRITS_TRIPLE_ARG(triple_obj, triple_str) (triple_obj)
#else
#define FERRITS_TRIPLE_ARG(triple_obj, triple_str) (triple_str)
#endif

namespace {

std::once_flag g_init_once;
std::once_flag g_o3_opts_once;
std::once_flag g_wasm_eh_once;
std::mutex g_lld_mutex;

void init_targets_once() {
  std::call_once(g_init_once, []() {
    llvm::InitializeAllTargetInfos();
    llvm::InitializeAllTargets();
    llvm::InitializeAllTargetMCs();
    llvm::InitializeAllAsmParsers();
    llvm::InitializeAllAsmPrinters();
  });
}

void apply_o3_tuning_once() {
  std::call_once(g_o3_opts_once, []() {
    auto &opts = llvm::cl::getRegisteredOptions();
    if (auto *o = opts.lookup("unswitch-threshold")) {
      o->addOccurrence(0, "unswitch-threshold", "200");
    }
    if (auto *o = opts.lookup("force-ordered-reductions")) {
      o->addOccurrence(0, "force-ordered-reductions", "true");
    }
  });
}

void apply_wasm_eh_once() {
  std::call_once(g_wasm_eh_once, []() {
    auto &opts = llvm::cl::getRegisteredOptions();
    if (auto *o = opts.lookup("wasm-enable-eh")) {
      o->addOccurrence(0, "wasm-enable-eh", "true");
    }
    if (auto *o = opts.lookup("wasm-use-legacy-eh")) {
      o->addOccurrence(0, "wasm-use-legacy-eh", "false");
    }
  });
}

char *dup_cstr(const std::string &s) {
  char *p = static_cast<char *>(std::malloc(s.size() + 1));
  if (p) {
    std::memcpy(p, s.data(), s.size());
    p[s.size()] = '\0';
  }
  return p;
}

void set_err(char **err_out, const std::string &msg) {
  if (err_out) {
    *err_out = dup_cstr(msg);
  }
}

llvm::OptimizationLevel map_opt_level(int32_t level) {
  switch (level) {
    case 0: return llvm::OptimizationLevel::O0;
    case 1: return llvm::OptimizationLevel::O1;
    case 2:
    case 4:
    case 5: return llvm::OptimizationLevel::O2;
    case 3: return llvm::OptimizationLevel::O3;
    default: return llvm::OptimizationLevel::O1;
  }
}

llvm::CodeGenOptLevel map_cg_level(int32_t level) {
  switch (level) {
    case 0: return llvm::CodeGenOptLevel::None;
    case 1: return llvm::CodeGenOptLevel::Less;
    case 2:
    case 4:
    case 5: return llvm::CodeGenOptLevel::Default;
    case 3: return llvm::CodeGenOptLevel::Aggressive;
    default: return llvm::CodeGenOptLevel::Less;
  }
}

std::string resolve_host_features() {
  std::string out;
  auto feats = llvm::sys::getHostCPUFeatures();
  for (const auto &kv : feats) {
    if (!out.empty()) out.push_back(',');
    out.push_back(kv.getValue() ? '+' : '-');
    out.append(kv.getKey().data(), kv.getKey().size());
  }
  return out;
}

struct FerritsCompileStats {
  uint64_t parse_us;
  uint64_t opt_us;
  uint64_t emit_us;
};

int32_t compile_llvm_module(
    llvm::Module &mod,
    const char *out_path,
    const char *triple_cstr,
    const char *cpu_cstr,
    const char *features_cstr,
    int32_t opt_level,
    int32_t lto_mode,
    int32_t reloc_pic,
    int32_t function_sections,
    int32_t data_sections,
    int32_t o3_extra_tuning,
    FerritsCompileStats *stats_out,
    char **err_out) {
  using Clock = std::chrono::steady_clock;
  init_targets_once();
  if (o3_extra_tuning != 0) {
    apply_o3_tuning_once();
  }

  std::string triple_str = (triple_cstr && triple_cstr[0] != '\0')
      ? std::string(triple_cstr)
      : llvm::sys::getDefaultTargetTriple();
  llvm::Triple triple(triple_str);
  if (triple.isWasm()) {
    apply_wasm_eh_once();
  }

  std::string target_err;
  const llvm::Target *target = llvm::TargetRegistry::lookupTarget(
      FERRITS_TRIPLE_ARG(triple, triple_str), target_err);
  if (!target) {
    set_err(err_out, "LLVM target lookup failed for '" + triple_str + "': " + target_err);
    return 1;
  }

  std::string cpu = (cpu_cstr && cpu_cstr[0] != '\0') ? std::string(cpu_cstr) : "generic";
  std::string features = (features_cstr && features_cstr[0] != '\0') ? std::string(features_cstr) : "";
  if (cpu == "native") {
    cpu = llvm::sys::getHostCPUName().str();
    std::string host_feats = resolve_host_features();
    if (features.empty()) {
      features = std::move(host_feats);
    } else if (!host_feats.empty()) {
      features = host_feats + "," + features;
    }
  }

  llvm::TargetOptions topts;
  topts.FunctionSections = function_sections != 0;
  topts.DataSections = data_sections != 0;
  topts.UniqueSectionNames = true;
  topts.EmitAddrsig = true;
  // Match `-ffp-contract=off`: JavaScript IEEE-754 arithmetic must not fuse
  // multiply-add unless fast-math flags on instructions explicitly allow it.
  topts.AllowFPOpFusion = llvm::FPOpFusion::Strict;

  auto reloc = reloc_pic != 0 ? llvm::Reloc::PIC_ : llvm::Reloc::Static;
  std::unique_ptr<llvm::TargetMachine> tm(target->createTargetMachine(
      FERRITS_TRIPLE_ARG(triple, triple_str),
      cpu,
      features,
      topts,
      reloc,
      std::nullopt,
      map_cg_level(opt_level)));
  if (!tm) {
    set_err(err_out, "LLVM could not create TargetMachine for '" + triple_str + "'");
    return 2;
  }

  mod.setTargetTriple(FERRITS_TRIPLE_ARG(triple, triple_str));
  mod.setDataLayout(tm->createDataLayout());

  if (opt_level == 4 || opt_level == 5) {
    for (llvm::Function &f : mod) {
      if (!f.isDeclaration()) {
        f.addFnAttr(llvm::Attribute::OptimizeForSize);
        if (opt_level == 5) {
          f.addFnAttr(llvm::Attribute::MinSize);
        }
      }
    }
  }

  auto t_opt_start = Clock::now();
  // Run New Pass Manager pipeline.
  llvm::LoopAnalysisManager lam;
  llvm::FunctionAnalysisManager fam;
  llvm::CGSCCAnalysisManager cgam;
  llvm::ModuleAnalysisManager mam;

  llvm::PipelineTuningOptions pto;
  pto.LoopUnrolling = opt_level >= 1;
  pto.LoopInterleaving = opt_level >= 2;
  pto.LoopVectorization = opt_level >= 2;
  pto.SLPVectorization = opt_level >= 2;

  llvm::PassBuilder pb(tm.get(), pto);
  pb.registerModuleAnalyses(mam);
  pb.registerCGSCCAnalyses(cgam);
  pb.registerFunctionAnalyses(fam);
  pb.registerLoopAnalyses(lam);
  pb.crossRegisterProxies(lam, fam, cgam, mam);

  auto ol = map_opt_level(opt_level);
  if (opt_level > 0) {
    llvm::ModulePassManager mpm;
    if (lto_mode == 1) {
      mpm = pb.buildThinLTOPreLinkDefaultPipeline(ol);
    } else if (lto_mode == 2) {
      mpm = pb.buildLTOPreLinkDefaultPipeline(ol);
    } else {
      mpm = pb.buildPerModuleDefaultPipeline(ol);
    }
    mpm.run(mod, mam);
  }
  auto t_opt_end = Clock::now();
  if (stats_out) {
    stats_out->opt_us = static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::microseconds>(t_opt_end - t_opt_start).count());
  }

  auto t_emit_start = Clock::now();
  std::error_code ec;
  llvm::raw_fd_ostream out(out_path, ec, llvm::sys::fs::OF_None);
  if (ec) {
    set_err(err_out, std::string("opening output file '") + out_path + "': " + ec.message());
    return 4;
  }

  if (lto_mode == 1) {
    auto &summary = mam.getResult<llvm::ModuleSummaryIndexAnalysis>(mod);
    llvm::WriteBitcodeToFile(mod, out, /*ShouldPreserveUseListOrder=*/false, &summary, /*GenerateHash=*/true);
  } else if (lto_mode == 2) {
    llvm::WriteBitcodeToFile(mod, out);
  } else {
    llvm::legacy::PassManager cg_pm;
    if (tm->addPassesToEmitFile(cg_pm, out, nullptr, llvm::CodeGenFileType::ObjectFile)) {
      set_err(err_out, "LLVM TargetMachine cannot emit an object file for '" + triple_str + "'");
      return 5;
    }
    cg_pm.run(mod);
  }

  out.flush();
  if (out.has_error()) {
    std::string msg = out.error().message();
    out.clear_error();
    set_err(err_out, std::string("writing output file '") + out_path + "': " + msg);
    return 6;
  }
  auto t_emit_end = Clock::now();
  if (stats_out) {
    stats_out->emit_us = static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::microseconds>(t_emit_end - t_emit_start).count());
  }
  return 0;
}

} // namespace

extern "C" {

void ferrits_free_cstr(char *p) {
  std::free(p);
}

void ferrits_backend_init(void) {
  init_targets_once();
}

char *ferrits_default_triple(void) {
  return dup_cstr(llvm::sys::getDefaultTargetTriple());
}

char *ferrits_host_cpu_name(void) {
  return dup_cstr(llvm::sys::getHostCPUName().str());
}

// Compiles textual LLVM IR in memory to either a native object file (`lto_mode == 0`),
// a ThinLTO bitcode object (`lto_mode == 1`), or a FatLTO bitcode object (`lto_mode == 2`).
// Safe to invoke concurrently from multiple threads (each call owns its own LLVMContext).
// Returns 0 on success, non-zero on failure with `*err_out` populated.
int32_t ferrits_compile_ir(
    const char *ir_ptr,
    size_t ir_len,
    const char *out_path,
    const char *triple_cstr,
    const char *cpu_cstr,
    const char *features_cstr,
    int32_t opt_level,
    int32_t lto_mode,
    int32_t reloc_pic,
    int32_t function_sections,
    int32_t data_sections,
    int32_t o3_extra_tuning,
    FerritsCompileStats *stats_out,
    char **err_out) {
  using Clock = std::chrono::steady_clock;
  if (stats_out) {
    stats_out->parse_us = 0;
    stats_out->opt_us = 0;
    stats_out->emit_us = 0;
  }
  auto t_parse_start = Clock::now();
  llvm::LLVMContext ctx;
  llvm::SMDiagnostic diag;
  std::unique_ptr<llvm::MemoryBuffer> buf;
  if (ir_len > 0 && ir_ptr[ir_len - 1] == '\0') {
    // Caller supplied an explicit trailing NUL byte inside the slice; wrap
    // directly with zero copy while satisfying LLLexer's NUL-terminator rule.
    buf = llvm::MemoryBuffer::getMemBuffer(
        llvm::StringRef(ir_ptr, ir_len - 1), "module.ll", /*RequiresNullTerminator=*/true);
  } else {
    buf = llvm::MemoryBuffer::getMemBufferCopy(llvm::StringRef(ir_ptr, ir_len), "module.ll");
  }
  std::unique_ptr<llvm::Module> mod = llvm::parseIR(*buf, diag, ctx);
  if (!mod) {
    std::string msg;
    llvm::raw_string_ostream os(msg);
    diag.print("ferrits", os);
    set_err(err_out, msg);
    return 3;
  }
  buf.reset();
  // Reclaim local value names parsed by LLParser (which requires them in each
  // Function's ValueSymbolTable while resolving `%name` references) before
  // enabling DiscardValueNames for optimization and codegen.
  for (llvm::Function &f : *mod) {
    if (f.isDeclaration()) continue;
    for (llvm::Argument &arg : f.args()) {
      if (arg.hasName()) arg.setName("");
    }
    for (llvm::BasicBlock &bb : f) {
      if (bb.hasName()) bb.setName("");
      for (llvm::Instruction &inst : bb) {
        if (inst.hasName()) inst.setName("");
      }
    }
  }
  ctx.setDiscardValueNames(true);
  auto t_parse_end = Clock::now();
  if (stats_out) {
    stats_out->parse_us = static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::microseconds>(t_parse_end - t_parse_start).count());
  }
  return compile_llvm_module(
      *mod,
      out_path,
      triple_cstr,
      cpu_cstr,
      features_cstr,
      opt_level,
      lto_mode,
      reloc_pic,
      function_sections,
      data_sections,
      o3_extra_tuning,
      stats_out,
      err_out);
}

// Compiles an already-constructed `LLVMModuleRef` (built directly via LLVMBuilderRef)
// through the exact same NewPM + TargetMachine pipeline without formatting or parsing
// any textual `.ll`.
int32_t ferrits_compile_module(
    LLVMModuleRef mod_ref,
    const char *out_path,
    const char *triple_cstr,
    const char *cpu_cstr,
    const char *features_cstr,
    int32_t opt_level,
    int32_t lto_mode,
    int32_t reloc_pic,
    int32_t function_sections,
    int32_t data_sections,
    int32_t o3_extra_tuning,
    FerritsCompileStats *stats_out,
    char **err_out) {
  if (stats_out) {
    stats_out->parse_us = 0;
    stats_out->opt_us = 0;
    stats_out->emit_us = 0;
  }
  llvm::Module *mod = llvm::unwrap(mod_ref);
  if (!mod) {
    set_err(err_out, "null LLVMModuleRef passed to ferrits_compile_module");
    return 3;
  }
  return compile_llvm_module(
      *mod,
      out_path,
      triple_cstr,
      cpu_cstr,
      features_cstr,
      opt_level,
      lto_mode,
      reloc_pic,
      function_sections,
      data_sections,
      o3_extra_tuning,
      stats_out,
      err_out);
}

// Parses textual LLVM IR into `dst`'s context and links it into `dst` via `llvm::Linker`.
// Enables incremental migration from textual IR emission to direct LLVMBuilderRef emission.
int32_t ferrits_link_ir_text(
    LLVMModuleRef dst_ref,
    const char *ir_ptr,
    size_t ir_len,
    char **err_out) {
  llvm::Module *dst = llvm::unwrap(dst_ref);
  if (!dst) {
    set_err(err_out, "null destination LLVMModuleRef");
    return 1;
  }
  llvm::SMDiagnostic diag;
  auto buf = llvm::MemoryBuffer::getMemBufferCopy(llvm::StringRef(ir_ptr, ir_len), "fragment.ll");
  std::unique_ptr<llvm::Module> src = llvm::parseIR(*buf, diag, dst->getContext());
  if (!src) {
    std::string msg;
    llvm::raw_string_ostream os(msg);
    diag.print("ferrits", os);
    set_err(err_out, msg);
    return 2;
  }
  if (llvm::Linker::linkModules(*dst, std::move(src))) {
    set_err(err_out, "llvm::Linker::linkModules failed while merging IR fragment");
    return 3;
  }
  return 0;
}

void ferrits_attach_branch_weights(
    LLVMValueRef inst_ref,
    const uint32_t *weights,
    size_t count) {
  if (!inst_ref || !weights || count == 0) return;
  auto *inst = llvm::dyn_cast<llvm::Instruction>(llvm::unwrap(inst_ref));
  if (!inst) return;
  llvm::MDBuilder mdb(inst->getContext());
  llvm::MDNode *md = mdb.createBranchWeights(llvm::ArrayRef<uint32_t>(weights, count));
  inst->setMetadata(llvm::LLVMContext::MD_prof, md);
}

void ferrits_attach_range_md(
    LLVMValueRef inst_ref,
    uint64_t lo,
    uint64_t hi,
    uint32_t bits) {
  if (!inst_ref || bits == 0) return;
  auto *inst = llvm::dyn_cast<llvm::Instruction>(llvm::unwrap(inst_ref));
  if (!inst) return;
  llvm::MDBuilder mdb(inst->getContext());
  llvm::MDNode *md = mdb.createRange(llvm::APInt(bits, lo), llvm::APInt(bits, hi));
  inst->setMetadata(llvm::LLVMContext::MD_range, md);
}

void ferrits_attach_tbaa(
    LLVMValueRef inst_ref,
    const char *root_name,
    const char *type_name,
    uint64_t offset,
    int32_t is_const) {
  if (!inst_ref || !root_name || !type_name) return;
  auto *inst = llvm::dyn_cast<llvm::Instruction>(llvm::unwrap(inst_ref));
  if (!inst) return;
  llvm::MDBuilder mdb(inst->getContext());
  llvm::MDNode *root = mdb.createTBAARoot(root_name);
  llvm::MDNode *scalar = mdb.createTBAAScalarTypeNode(type_name, root);
  llvm::MDNode *tag = mdb.createTBAAStructTagNode(scalar, scalar, offset, is_const != 0);
  inst->setMetadata(llvm::LLVMContext::MD_tbaa, tag);
}

// Emits a native object file defining a single global read-only byte array
// symbol (e.g. `icudt78_dat`, 16-byte aligned) directly from memory without
// invoking an external assembler or C compiler.
int32_t ferrits_emit_data_object(
    const char *symbol_cstr,
    const uint8_t *data_ptr,
    size_t data_len,
    uint32_t align,
    const char *out_path,
    const char *triple_cstr,
    char **err_out) {
  init_targets_once();

  std::string triple_str = (triple_cstr && triple_cstr[0] != '\0')
      ? std::string(triple_cstr)
      : llvm::sys::getDefaultTargetTriple();
  llvm::Triple triple(triple_str);
  if (triple.isWasm()) {
    apply_wasm_eh_once();
  }

  std::string target_err;
  const llvm::Target *target = llvm::TargetRegistry::lookupTarget(
      FERRITS_TRIPLE_ARG(triple, triple_str), target_err);
  if (!target) {
    set_err(err_out, "LLVM target lookup failed for '" + triple_str + "': " + target_err);
    return 1;
  }

  llvm::TargetOptions topts;
  topts.DataSections = true;
  std::unique_ptr<llvm::TargetMachine> tm(target->createTargetMachine(
      FERRITS_TRIPLE_ARG(triple, triple_str),
      "generic",
      "",
      topts,
      llvm::Reloc::PIC_,
      std::nullopt,
      llvm::CodeGenOptLevel::None));
  if (!tm) {
    set_err(err_out, "LLVM could not create TargetMachine for '" + triple_str + "'");
    return 2;
  }

  llvm::LLVMContext ctx;
  llvm::Module mod("data", ctx);
  mod.setTargetTriple(FERRITS_TRIPLE_ARG(triple, triple_str));
  mod.setDataLayout(tm->createDataLayout());

  llvm::Constant *init = llvm::ConstantDataArray::get(
      ctx, llvm::ArrayRef<uint8_t>(data_ptr, data_len));
  auto *gv = new llvm::GlobalVariable(
      mod,
      init->getType(),
      /*isConstant=*/true,
      llvm::GlobalValue::ExternalLinkage,
      init,
      symbol_cstr);
  gv->setAlignment(llvm::Align(align > 0 ? align : 1));
  gv->setUnnamedAddr(llvm::GlobalValue::UnnamedAddr::None);

  std::error_code ec;
  llvm::raw_fd_ostream out(out_path, ec, llvm::sys::fs::OF_None);
  if (ec) {
    set_err(err_out, std::string("opening data object '") + out_path + "': " + ec.message());
    return 3;
  }

  llvm::legacy::PassManager cg_pm;
  if (tm->addPassesToEmitFile(cg_pm, out, nullptr, llvm::CodeGenFileType::ObjectFile)) {
    set_err(err_out, "LLVM TargetMachine cannot emit data object for '" + triple_str + "'");
    return 4;
  }
  cg_pm.run(mod);
  out.flush();
  if (out.has_error()) {
    std::string msg = out.error().message();
    out.clear_error();
    set_err(err_out, std::string("writing data object '") + out_path + "': " + msg);
    return 5;
  }
  return 0;
}

int32_t ferrits_has_lld(void) {
#ifdef FERRITS_HAS_LLD
  return 1;
#else
  return 0;
#endif
}

// Links an ELF binary in-process using LLD (`lld::lldMain` with the ELF driver).
// `argv[0]` should be `"ld.lld"`. Returns 0 on success, non-zero on failure.
int32_t ferrits_link_elf(int32_t argc, const char *const *argv, int32_t o3_extra_tuning, char **err_out) {
#ifdef FERRITS_HAS_LLD
  init_targets_once();
  if (o3_extra_tuning != 0) {
    apply_o3_tuning_once();
  }
  std::lock_guard<std::mutex> lock(g_lld_mutex);
  std::string out_buf;
  std::string err_buf;
  llvm::raw_string_ostream out_os(out_buf);
  llvm::raw_string_ostream err_os(err_buf);
  llvm::ArrayRef<const char *> args(argv, static_cast<size_t>(argc));
  lld::DriverDef drivers[] = {{lld::Gnu, &lld::elf::link}};
  lld::Result res = lld::lldMain(args, out_os, err_os, drivers);
  out_os.flush();
  err_os.flush();
  if (res.retCode != 0) {
    set_err(err_out, err_buf.empty() ? "lld ELF link failed" : err_buf);
  }
  return res.retCode;
#else
  (void)argc;
  (void)argv;
  (void)o3_extra_tuning;
  set_err(err_out, "ferrits was built without in-process LLD support");
  return -1;
#endif
}

// Links a WebAssembly module in-process using LLD (`wasm-ld`).
int32_t ferrits_link_wasm(int32_t argc, const char *const *argv, char **err_out) {
#ifdef FERRITS_HAS_LLD_WASM
  init_targets_once();
  apply_wasm_eh_once();
  std::lock_guard<std::mutex> lock(g_lld_mutex);
  std::string out_buf;
  std::string err_buf;
  llvm::raw_string_ostream out_os(out_buf);
  llvm::raw_string_ostream err_os(err_buf);
  llvm::ArrayRef<const char *> args(argv, static_cast<size_t>(argc));
  lld::DriverDef drivers[] = {{lld::Wasm, &lld::wasm::link}};
  lld::Result res = lld::lldMain(args, out_os, err_os, drivers);
  out_os.flush();
  err_os.flush();
  if (res.retCode != 0) {
    set_err(err_out, err_buf.empty() ? "lld Wasm link failed" : err_buf);
  }
  return res.retCode;
#else
  (void)argc;
  (void)argv;
  set_err(err_out, "ferrits was built without in-process LLD Wasm support");
  return -1;
#endif
}

// Links a Mach-O executable in-process using LLD (`ld64.lld`).
int32_t ferrits_link_macho(int32_t argc, const char *const *argv, char **err_out) {
#ifdef FERRITS_HAS_LLD_MACHO
  init_targets_once();
  std::lock_guard<std::mutex> lock(g_lld_mutex);
  std::string out_buf;
  std::string err_buf;
  llvm::raw_string_ostream out_os(out_buf);
  llvm::raw_string_ostream err_os(err_buf);
  llvm::ArrayRef<const char *> args(argv, static_cast<size_t>(argc));
  lld::DriverDef drivers[] = {{lld::Darwin, &lld::macho::link}};
  lld::Result res = lld::lldMain(args, out_os, err_os, drivers);
  out_os.flush();
  err_os.flush();
  if (res.retCode != 0) {
    set_err(err_out, err_buf.empty() ? "lld Mach-O link failed" : err_buf);
  }
  return res.retCode;
#else
  (void)argc;
  (void)argv;
  set_err(err_out, "ferrits was built without in-process LLD Mach-O support");
  return -1;
#endif
}

// Writes a deterministic static archive (`.a`) in-process using LLVM's
// `writeArchive` (supports ELF `.o`, LTO bitcode `.bc`, Mach-O, and Wasm).
// `kind`: 0 = GNU (ELF/Wasm), 1 = DARWIN (Mach-O).
int32_t ferrits_write_archive(
    const char *out_path,
    const char *const *members,
    size_t count,
    int32_t kind,
    char **err_out) {
  init_targets_once();
  std::vector<llvm::NewArchiveMember> list;
  list.reserve(count);
  for (size_t i = 0; i < count; ++i) {
    auto expected = llvm::NewArchiveMember::getFile(members[i], /*Deterministic=*/true);
    if (!expected) {
      set_err(err_out, llvm::toString(expected.takeError()));
      return 1;
    }
    list.push_back(std::move(*expected));
  }
  auto arc_kind = kind == 1 ? llvm::object::Archive::K_DARWIN : llvm::object::Archive::K_GNU;
  llvm::Error err = llvm::writeArchive(
      out_path,
      list,
      llvm::SymtabWritingMode::NormalSymtab,
      arc_kind,
      /*Deterministic=*/true,
      /*Thin=*/false);
  if (err) {
    set_err(err_out, llvm::toString(std::move(err)));
    return 2;
  }
  return 0;
}

} // extern "C"
