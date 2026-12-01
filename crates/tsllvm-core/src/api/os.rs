//! `node:os`.
//!
//! Everything here answers a question about the machine, and the answers fall
//! into three kinds. A handful are settled by the platform being compiled for,
//! so they are `Lower::Const` and there is no call left at run time. Most are
//! one syscall, which is a helper. Two build a value the compiler laid out,
//! and those name a record in `src/api/record.rs` so that both sides describe
//! the same bytes.

use std::sync::Arc;
use super::*;

members! {
    "os" {
        // Settled by the platform, so the read is the value. Node computes
        // both from the same `#ifdef` and neither can change while a program
        // runs.
        prop EOL() -> Str = Lower::Const(S("\n"));
        prop devNull() -> Str = Lower::Const(S("/dev/null"));

        fn arch() -> Str = Lower::Rt("ts_os_arch", &[]);
        fn availableParallelism() -> Num = Lower::Rt("ts_os_parallelism", &[]);
        fn cpus() -> [_] from cpus_ty = Lower::Rt("ts_os_cpus", &[Ops, OpsOf("CpuTimes")]);
        fn endianness() -> Str = Lower::Rt("ts_os_endianness", &[]);
        fn freemem() -> Num = Lower::Rt("ts_os_freemem", &[]);
        // `pid` defaults to 0, which the kernel reads as "this process".
        opt0 getPriority(Num) -> Num =
            Lower::Rt("ts_os_get_priority", &[AtOr(0, F(0.0))]);
        fn homedir() -> Str = Lower::Rt("ts_os_homedir", &[]);
        fn hostname() -> Str = Lower::Rt("ts_os_hostname", &[]);
        fn loadavg() -> [Num] = Lower::Rt("ts_os_loadavg", &[]);
        fn machine() -> Str = Lower::Rt("ts_os_machine", &[]);
        // The same answer as `process.platform`, from the same helper: node
        // documents them as equivalent and a second implementation would be a
        // second thing to keep equivalent.
        fn platform() -> Str = Lower::Rt("ts_platform", &[]);
        fn release() -> Str = Lower::Rt("ts_os_release", &[]);
        // `setPriority([pid,] priority)`, whose one-argument form means the
        // priority and not the pid. A declared parameter list cannot say that,
        // so the count travels with the arguments and the helper decides.
        opt1 setPriority(Num, Num) -> Void =
            Lower::Rt("ts_os_set_priority", &[AtOr(0, F(0.0)), AtOr(1, F(0.0)), Given]);
        fn tmpdir() -> Str = Lower::Rt("ts_os_tmpdir", &[]);
        fn totalmem() -> Num = Lower::Rt("ts_os_totalmem", &[]);
        fn type() -> Str = Lower::Rt("ts_os_type", &[]);
        fn uptime() -> Num = Lower::Rt("ts_os_uptime", &[]);
        fn userInfo() -> _ from user_info_ty = Lower::Rt("ts_os_user_info", &[Ops]);
        fn version() -> Str = Lower::Rt("ts_os_version", &[]);

        // Declared and not built, for a reason that is not effort. An entry is
        // `{ address, netmask, family, mac, internal, cidr }` for IPv4 and the
        // same plus `scopeid` for IPv6, so the array holds two layouts rather
        // than one. A record is a fixed layout the runtime writes by hand, and
        // making `scopeid` optional would print `scopeid: undefined` on every
        // IPv4 entry where node prints no such property at all. That is a
        // divergence in `console.log`, so this stops instead.
        fn networkInterfaces() -> Void = Lower::Todo;
    }

    // `os.constants`, whose members are numbers the platform fixes. Node
    // exposes them under three namespaces and one loose value, and the
    // nesting is what a program writes, so the table carries it: the surface
    // is named for the whole path and `namespace_of` walks the chain.
    "os.constants" {
        prop UV_UDP_REUSEADDR() -> Num = Lower::Const(I(4));
    }

    // Every signal this platform has, and only those. A name node does not
    // carry here is one a program cannot read, which is why these are `#[cfg]`
    // rather than a union of the two lists: `SIGSTKFLT` is Linux's and
    // `SIGINFO` is Darwin's, and answering a number for the wrong one would be
    // a property node has not got.
    "os.constants.signals" {
        prop SIGHUP() -> Num = Lower::Const(I(1));
        prop SIGINT() -> Num = Lower::Const(I(2));
        prop SIGQUIT() -> Num = Lower::Const(I(3));
        prop SIGILL() -> Num = Lower::Const(I(4));
        prop SIGTRAP() -> Num = Lower::Const(I(5));
        prop SIGABRT() -> Num = Lower::Const(I(6));
        prop SIGIOT() -> Num = Lower::Const(I(6));
        #[cfg(target_os = "linux")]
        prop SIGBUS() -> Num = Lower::Const(I(7));
        #[cfg(not(target_os = "linux"))]
        prop SIGEMT() -> Num = Lower::Const(I(7));
        prop SIGFPE() -> Num = Lower::Const(I(8));
        prop SIGKILL() -> Num = Lower::Const(I(9));
        #[cfg(target_os = "linux")]
        prop SIGUSR1() -> Num = Lower::Const(I(10));
        #[cfg(not(target_os = "linux"))]
        prop SIGBUS() -> Num = Lower::Const(I(10));
        prop SIGSEGV() -> Num = Lower::Const(I(11));
        #[cfg(target_os = "linux")]
        prop SIGUSR2() -> Num = Lower::Const(I(12));
        #[cfg(not(target_os = "linux"))]
        prop SIGSYS() -> Num = Lower::Const(I(12));
        prop SIGPIPE() -> Num = Lower::Const(I(13));
        prop SIGALRM() -> Num = Lower::Const(I(14));
        prop SIGTERM() -> Num = Lower::Const(I(15));
        #[cfg(target_os = "linux")]
        prop SIGSTKFLT() -> Num = Lower::Const(I(16));
        #[cfg(not(target_os = "linux"))]
        prop SIGURG() -> Num = Lower::Const(I(16));
        #[cfg(target_os = "linux")]
        prop SIGCHLD() -> Num = Lower::Const(I(17));
        #[cfg(not(target_os = "linux"))]
        prop SIGSTOP() -> Num = Lower::Const(I(17));
        #[cfg(target_os = "linux")]
        prop SIGCONT() -> Num = Lower::Const(I(18));
        #[cfg(not(target_os = "linux"))]
        prop SIGTSTP() -> Num = Lower::Const(I(18));
        #[cfg(target_os = "linux")]
        prop SIGSTOP() -> Num = Lower::Const(I(19));
        #[cfg(not(target_os = "linux"))]
        prop SIGCONT() -> Num = Lower::Const(I(19));
        #[cfg(target_os = "linux")]
        prop SIGTSTP() -> Num = Lower::Const(I(20));
        #[cfg(not(target_os = "linux"))]
        prop SIGCHLD() -> Num = Lower::Const(I(20));
        prop SIGTTIN() -> Num = Lower::Const(I(21));
        prop SIGTTOU() -> Num = Lower::Const(I(22));
        #[cfg(target_os = "linux")]
        prop SIGURG() -> Num = Lower::Const(I(23));
        #[cfg(not(target_os = "linux"))]
        prop SIGIO() -> Num = Lower::Const(I(23));
        prop SIGXCPU() -> Num = Lower::Const(I(24));
        prop SIGXFSZ() -> Num = Lower::Const(I(25));
        prop SIGVTALRM() -> Num = Lower::Const(I(26));
        prop SIGPROF() -> Num = Lower::Const(I(27));
        prop SIGWINCH() -> Num = Lower::Const(I(28));
        #[cfg(target_os = "linux")]
        prop SIGIO() -> Num = Lower::Const(I(29));
        #[cfg(target_os = "linux")]
        prop SIGPOLL() -> Num = Lower::Const(I(29));
        #[cfg(not(target_os = "linux"))]
        prop SIGINFO() -> Num = Lower::Const(I(29));
        #[cfg(target_os = "linux")]
        prop SIGPWR() -> Num = Lower::Const(I(30));
        #[cfg(not(target_os = "linux"))]
        prop SIGUSR1() -> Num = Lower::Const(I(30));
        #[cfg(target_os = "linux")]
        prop SIGSYS() -> Num = Lower::Const(I(31));
        #[cfg(not(target_os = "linux"))]
        prop SIGUSR2() -> Num = Lower::Const(I(31));
    }

    // What `os.setPriority` takes, as node names them. These are libuv's own
    // scale rather than the platform's, which is why they are the same six
    // numbers everywhere.
    "os.constants.priority" {
        prop PRIORITY_LOW() -> Num = Lower::Const(I(19));
        prop PRIORITY_BELOW_NORMAL() -> Num = Lower::Const(I(10));
        prop PRIORITY_NORMAL() -> Num = Lower::Const(I(0));
        prop PRIORITY_ABOVE_NORMAL() -> Num = Lower::Const(I(-7));
        prop PRIORITY_HIGH() -> Num = Lower::Const(I(-14));
        prop PRIORITY_HIGHEST() -> Num = Lower::Const(I(-20));
    }

    "os.constants.dlopen" {
        prop RTLD_LAZY() -> Num = Lower::Const(I(1));
        prop RTLD_NOW() -> Num = Lower::Const(I(2));
        #[cfg(target_os = "linux")]
        prop RTLD_GLOBAL() -> Num = Lower::Const(I(0x100));
        #[cfg(not(target_os = "linux"))]
        prop RTLD_GLOBAL() -> Num = Lower::Const(I(8));
        prop RTLD_LOCAL() -> Num = Lower::Const(I(0));
        #[cfg(target_os = "linux")]
        prop RTLD_DEEPBIND() -> Num = Lower::Const(I(8));
    }

    // The `errno` numbers, which are the platform's and not one list. Where
    // the two agree the line is unconditional; where they do not, each says
    // which it is for. What decides a value is `<errno.h>` on that platform,
    // and node reads the same header.
    "os.constants.errno" {
        prop EPERM() -> Num = Lower::Const(I(1));
        prop ENOENT() -> Num = Lower::Const(I(2));
        prop ESRCH() -> Num = Lower::Const(I(3));
        prop EINTR() -> Num = Lower::Const(I(4));
        prop EIO() -> Num = Lower::Const(I(5));
        prop ENXIO() -> Num = Lower::Const(I(6));
        prop E2BIG() -> Num = Lower::Const(I(7));
        prop ENOEXEC() -> Num = Lower::Const(I(8));
        prop EBADF() -> Num = Lower::Const(I(9));
        prop ECHILD() -> Num = Lower::Const(I(10));
        // The one pair the two platforms swap: Linux gives 11 to `EAGAIN` and
        // 35 to `EDEADLK`, and the BSDs the other way round.
        #[cfg(target_os = "linux")]
        prop EAGAIN() -> Num = Lower::Const(I(11));
        #[cfg(target_os = "linux")]
        prop EWOULDBLOCK() -> Num = Lower::Const(I(11));
        #[cfg(target_os = "linux")]
        prop EDEADLK() -> Num = Lower::Const(I(35));
        #[cfg(not(target_os = "linux"))]
        prop EDEADLK() -> Num = Lower::Const(I(11));
        #[cfg(not(target_os = "linux"))]
        prop EAGAIN() -> Num = Lower::Const(I(35));
        #[cfg(not(target_os = "linux"))]
        prop EWOULDBLOCK() -> Num = Lower::Const(I(35));
        prop ENOMEM() -> Num = Lower::Const(I(12));
        prop EACCES() -> Num = Lower::Const(I(13));
        prop EFAULT() -> Num = Lower::Const(I(14));
        prop EBUSY() -> Num = Lower::Const(I(16));
        prop EEXIST() -> Num = Lower::Const(I(17));
        prop EXDEV() -> Num = Lower::Const(I(18));
        prop ENODEV() -> Num = Lower::Const(I(19));
        prop ENOTDIR() -> Num = Lower::Const(I(20));
        prop EISDIR() -> Num = Lower::Const(I(21));
        prop EINVAL() -> Num = Lower::Const(I(22));
        prop ENFILE() -> Num = Lower::Const(I(23));
        prop EMFILE() -> Num = Lower::Const(I(24));
        prop ENOTTY() -> Num = Lower::Const(I(25));
        prop ETXTBSY() -> Num = Lower::Const(I(26));
        prop EFBIG() -> Num = Lower::Const(I(27));
        prop ENOSPC() -> Num = Lower::Const(I(28));
        prop ESPIPE() -> Num = Lower::Const(I(29));
        prop EROFS() -> Num = Lower::Const(I(30));
        prop EMLINK() -> Num = Lower::Const(I(31));
        prop EPIPE() -> Num = Lower::Const(I(32));
        prop EDOM() -> Num = Lower::Const(I(33));
        prop ERANGE() -> Num = Lower::Const(I(34));

        #[cfg(target_os = "linux")]
        prop ENAMETOOLONG() -> Num = Lower::Const(I(36));
        #[cfg(target_os = "linux")]
        prop ENOLCK() -> Num = Lower::Const(I(37));
        #[cfg(target_os = "linux")]
        prop ENOSYS() -> Num = Lower::Const(I(38));
        #[cfg(target_os = "linux")]
        prop ENOTEMPTY() -> Num = Lower::Const(I(39));
        #[cfg(target_os = "linux")]
        prop ELOOP() -> Num = Lower::Const(I(40));
        #[cfg(target_os = "linux")]
        prop ENOMSG() -> Num = Lower::Const(I(42));
        #[cfg(target_os = "linux")]
        prop EIDRM() -> Num = Lower::Const(I(43));
        #[cfg(target_os = "linux")]
        prop ENOSTR() -> Num = Lower::Const(I(60));
        #[cfg(target_os = "linux")]
        prop ENODATA() -> Num = Lower::Const(I(61));
        #[cfg(target_os = "linux")]
        prop ETIME() -> Num = Lower::Const(I(62));
        #[cfg(target_os = "linux")]
        prop ENOSR() -> Num = Lower::Const(I(63));
        #[cfg(target_os = "linux")]
        prop ENOLINK() -> Num = Lower::Const(I(67));
        #[cfg(target_os = "linux")]
        prop EPROTO() -> Num = Lower::Const(I(71));
        #[cfg(target_os = "linux")]
        prop EMULTIHOP() -> Num = Lower::Const(I(72));
        #[cfg(target_os = "linux")]
        prop EBADMSG() -> Num = Lower::Const(I(74));
        #[cfg(target_os = "linux")]
        prop EOVERFLOW() -> Num = Lower::Const(I(75));
        #[cfg(target_os = "linux")]
        prop EILSEQ() -> Num = Lower::Const(I(84));
        #[cfg(target_os = "linux")]
        prop ENOTSOCK() -> Num = Lower::Const(I(88));
        #[cfg(target_os = "linux")]
        prop EDESTADDRREQ() -> Num = Lower::Const(I(89));
        #[cfg(target_os = "linux")]
        prop EMSGSIZE() -> Num = Lower::Const(I(90));
        #[cfg(target_os = "linux")]
        prop EPROTOTYPE() -> Num = Lower::Const(I(91));
        #[cfg(target_os = "linux")]
        prop ENOPROTOOPT() -> Num = Lower::Const(I(92));
        #[cfg(target_os = "linux")]
        prop EPROTONOSUPPORT() -> Num = Lower::Const(I(93));
        #[cfg(target_os = "linux")]
        prop ENOTSUP() -> Num = Lower::Const(I(95));
        #[cfg(target_os = "linux")]
        prop EOPNOTSUPP() -> Num = Lower::Const(I(95));
        #[cfg(target_os = "linux")]
        prop EAFNOSUPPORT() -> Num = Lower::Const(I(97));
        #[cfg(target_os = "linux")]
        prop EADDRINUSE() -> Num = Lower::Const(I(98));
        #[cfg(target_os = "linux")]
        prop EADDRNOTAVAIL() -> Num = Lower::Const(I(99));
        #[cfg(target_os = "linux")]
        prop ENETDOWN() -> Num = Lower::Const(I(100));
        #[cfg(target_os = "linux")]
        prop ENETUNREACH() -> Num = Lower::Const(I(101));
        #[cfg(target_os = "linux")]
        prop ENETRESET() -> Num = Lower::Const(I(102));
        #[cfg(target_os = "linux")]
        prop ECONNABORTED() -> Num = Lower::Const(I(103));
        #[cfg(target_os = "linux")]
        prop ECONNRESET() -> Num = Lower::Const(I(104));
        #[cfg(target_os = "linux")]
        prop ENOBUFS() -> Num = Lower::Const(I(105));
        #[cfg(target_os = "linux")]
        prop EISCONN() -> Num = Lower::Const(I(106));
        #[cfg(target_os = "linux")]
        prop ENOTCONN() -> Num = Lower::Const(I(107));
        #[cfg(target_os = "linux")]
        prop ETIMEDOUT() -> Num = Lower::Const(I(110));
        #[cfg(target_os = "linux")]
        prop ECONNREFUSED() -> Num = Lower::Const(I(111));
        #[cfg(target_os = "linux")]
        prop EHOSTUNREACH() -> Num = Lower::Const(I(113));
        #[cfg(target_os = "linux")]
        prop EALREADY() -> Num = Lower::Const(I(114));
        #[cfg(target_os = "linux")]
        prop EINPROGRESS() -> Num = Lower::Const(I(115));
        #[cfg(target_os = "linux")]
        prop ESTALE() -> Num = Lower::Const(I(116));
        #[cfg(target_os = "linux")]
        prop EDQUOT() -> Num = Lower::Const(I(122));
        #[cfg(target_os = "linux")]
        prop ECANCELED() -> Num = Lower::Const(I(125));

        #[cfg(not(target_os = "linux"))]
        prop EINPROGRESS() -> Num = Lower::Const(I(36));
        #[cfg(not(target_os = "linux"))]
        prop EALREADY() -> Num = Lower::Const(I(37));
        #[cfg(not(target_os = "linux"))]
        prop ENOTSOCK() -> Num = Lower::Const(I(38));
        #[cfg(not(target_os = "linux"))]
        prop EDESTADDRREQ() -> Num = Lower::Const(I(39));
        #[cfg(not(target_os = "linux"))]
        prop EMSGSIZE() -> Num = Lower::Const(I(40));
        #[cfg(not(target_os = "linux"))]
        prop EPROTOTYPE() -> Num = Lower::Const(I(41));
        #[cfg(not(target_os = "linux"))]
        prop ENOPROTOOPT() -> Num = Lower::Const(I(42));
        #[cfg(not(target_os = "linux"))]
        prop EPROTONOSUPPORT() -> Num = Lower::Const(I(43));
        #[cfg(not(target_os = "linux"))]
        prop ENOTSUP() -> Num = Lower::Const(I(45));
        #[cfg(not(target_os = "linux"))]
        prop EOPNOTSUPP() -> Num = Lower::Const(I(102));
        #[cfg(not(target_os = "linux"))]
        prop EAFNOSUPPORT() -> Num = Lower::Const(I(47));
        #[cfg(not(target_os = "linux"))]
        prop EADDRINUSE() -> Num = Lower::Const(I(48));
        #[cfg(not(target_os = "linux"))]
        prop EADDRNOTAVAIL() -> Num = Lower::Const(I(49));
        #[cfg(not(target_os = "linux"))]
        prop ENETDOWN() -> Num = Lower::Const(I(50));
        #[cfg(not(target_os = "linux"))]
        prop ENETUNREACH() -> Num = Lower::Const(I(51));
        #[cfg(not(target_os = "linux"))]
        prop ENETRESET() -> Num = Lower::Const(I(52));
        #[cfg(not(target_os = "linux"))]
        prop ECONNABORTED() -> Num = Lower::Const(I(53));
        #[cfg(not(target_os = "linux"))]
        prop ECONNRESET() -> Num = Lower::Const(I(54));
        #[cfg(not(target_os = "linux"))]
        prop ENOBUFS() -> Num = Lower::Const(I(55));
        #[cfg(not(target_os = "linux"))]
        prop EISCONN() -> Num = Lower::Const(I(56));
        #[cfg(not(target_os = "linux"))]
        prop ENOTCONN() -> Num = Lower::Const(I(57));
        #[cfg(not(target_os = "linux"))]
        prop ETIMEDOUT() -> Num = Lower::Const(I(60));
        #[cfg(not(target_os = "linux"))]
        prop ECONNREFUSED() -> Num = Lower::Const(I(61));
        #[cfg(not(target_os = "linux"))]
        prop ELOOP() -> Num = Lower::Const(I(62));
        #[cfg(not(target_os = "linux"))]
        prop ENAMETOOLONG() -> Num = Lower::Const(I(63));
        #[cfg(not(target_os = "linux"))]
        prop EHOSTUNREACH() -> Num = Lower::Const(I(65));
        #[cfg(not(target_os = "linux"))]
        prop ENOTEMPTY() -> Num = Lower::Const(I(66));
        #[cfg(not(target_os = "linux"))]
        prop EDQUOT() -> Num = Lower::Const(I(69));
        #[cfg(not(target_os = "linux"))]
        prop ESTALE() -> Num = Lower::Const(I(70));
        #[cfg(not(target_os = "linux"))]
        prop ENOLCK() -> Num = Lower::Const(I(77));
        #[cfg(not(target_os = "linux"))]
        prop ENOSYS() -> Num = Lower::Const(I(78));
        #[cfg(not(target_os = "linux"))]
        prop EOVERFLOW() -> Num = Lower::Const(I(84));
        #[cfg(not(target_os = "linux"))]
        prop ECANCELED() -> Num = Lower::Const(I(89));
        #[cfg(not(target_os = "linux"))]
        prop EIDRM() -> Num = Lower::Const(I(90));
        #[cfg(not(target_os = "linux"))]
        prop ENOMSG() -> Num = Lower::Const(I(91));
        #[cfg(not(target_os = "linux"))]
        prop EILSEQ() -> Num = Lower::Const(I(92));
        #[cfg(not(target_os = "linux"))]
        prop EBADMSG() -> Num = Lower::Const(I(94));
        #[cfg(not(target_os = "linux"))]
        prop EMULTIHOP() -> Num = Lower::Const(I(95));
        #[cfg(not(target_os = "linux"))]
        prop ENODATA() -> Num = Lower::Const(I(96));
        #[cfg(not(target_os = "linux"))]
        prop ENOLINK() -> Num = Lower::Const(I(97));
        #[cfg(not(target_os = "linux"))]
        prop ENOSR() -> Num = Lower::Const(I(98));
        #[cfg(not(target_os = "linux"))]
        prop ENOSTR() -> Num = Lower::Const(I(99));
        #[cfg(not(target_os = "linux"))]
        prop EPROTO() -> Num = Lower::Const(I(100));
        #[cfg(not(target_os = "linux"))]
        prop ETIME() -> Num = Lower::Const(I(101));
    }
}

/// What `os.cpus()` answers an array of.
fn cpus_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Array(Arc::new(record::ty(r, "CpuInfo")?)))
}

fn user_info_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "UserInfo")
}
