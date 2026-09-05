//! `tsllvm warm`.

use crate::runtime::objects::{base_cflags, runtime_objects};
use crate::runtime::pack::runtime_dir;
use crate::toolchain::Toolchain;

/// Compiles the runtime for the default flags and stops.
///
/// The flag set has to be the one an ordinary build uses or this warms a cache
/// nothing will read, which is why it goes through `runtime_objects` rather
/// than assembling a list of its own.
pub fn run() {
    let started = std::time::Instant::now();
    let dir = runtime_dir();
    let unpacked = started.elapsed();
    // Both sets, because both are what a session compiles against: the
    // default build wants `-O1` objects and `--release` wants `-O3` bitcode,
    // and paying for one of them on the first real build is exactly what this
    // command exists to avoid.
    let tc = Toolchain::select(None);
    let dev = base_cflags("-O1");
    let _ = runtime_objects(&dev, "-O1", false, &[], false, &tc);
    let mut cflags = base_cflags("-O3");
    cflags.push("-flto".into());
    let objects = runtime_objects(&cflags, "-O3", false, &[], false, &tc);
    eprintln!(
        "runtime unpacked to {} in {:.2}s, and built in {:.2}s",
        dir.display(),
        unpacked.as_secs_f64(),
        started.elapsed().as_secs_f64() - unpacked.as_secs_f64(),
    );
    // The archive on stdout and nothing else, so a script can use it. The C
    // tests link against this rather than compiling BoringSSL a second time:
    // they define every `ts_` symbol themselves, so archive granularity means
    // the only members pulled out of it are the ones nothing else provides.
    if let Some(a) = objects.first() {
        println!("{}", a.display());
    }
}
