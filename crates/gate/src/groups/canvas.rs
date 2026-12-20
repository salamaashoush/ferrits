//! Canvas 2D against a real device, through Skia on the WebGPU device.
//!
//! Three things a machine may not have, and each is a skip with its reason
//! rather than a failure: Dawn, the Skia shim built beside it, and, for a
//! fixture that opens a window, a window system to present to.
//! `docs/design/canvas.md` has the two build commands.
//!
//! What runs, runs under `--rc-check`: a context, a canvas over a swapchain
//! texture and a kept path are three counted handles with a parent between
//! two of them, which is where a counting mistake hides.

use std::path::PathBuf;

use crate::build::{self, RunSpec};
use crate::ctx::Ctx;
use crate::idl;
use crate::program::{Program, ts_files};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "canvas";

fn library(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|p| PathBuf::from(p).is_file())
}

fn presents() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some()
}

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    let mut out: Vec<Check> = ts_files(&ctx.root.join("tests/canvas"))
        .into_iter()
        .map(|path| {
            // A fixture that opens a window needs a display; one drawing
            // only into an `OffscreenCanvas` needs a device and nothing else.
            let windowed = std::fs::read_to_string(&path)
                .is_ok_and(|text| text.contains("ferrits:window"));
            let p = Program::load(&ctx.root, &path);
            Check::new(GROUP, p.name.clone(), move |ctx| fixture(ctx, &p, windowed))
        })
        .collect();
    out.push(Check::new(GROUP, "every member of the pinned IDL", |ctx| {
        coverage(ctx, &HTML)
    }));
    out.push(Check::new(GROUP, "every member of the pinned geometry IDL", |ctx| {
        coverage(ctx, &GEOMETRY)
    }));
    out.push(Check::new(GROUP, "every member of the pinned gamepad IDL", |ctx| {
        coverage(ctx, &GAMEPAD)
    }));
    let signal = Program::load(&ctx.root, &ctx.root.join(SIGNAL));
    out.push(Check::new(GROUP, "a window dies of SIGTERM", move |ctx| dies_of_sigterm(ctx, &signal)));
    let pads = Program::load(&ctx.root, &ctx.root.join(GAMEPADS));
    out.push(Check::new(GROUP, pads.name.clone(), move |ctx| gamepads(ctx, &pads)));
    let raf = Program::load(&ctx.root, &ctx.root.join(RAF_LISTENERS));
    out.push(Check::new(GROUP, raf.name.clone(), move |ctx| gamepads(ctx, &raf)));
    out
}

/// The Gamepad API over whatever pads the machine has. It needs the window
/// system SDL's gamepads start under and nothing of Dawn or Skia.
const GAMEPADS: &str = "tests/window/gamepads.ts";
/// Window `requestAnimationFrame` / `cancelAnimationFrame` and DOM-style
/// `addEventListener` / `removeEventListener` over the native event pump.
const RAF_LISTENERS: &str = "tests/window/raf_listeners.ts";

fn gamepads(ctx: &Ctx, p: &Program) -> Outcome {
    let built = match build::build(ctx, p, &["--rc-check"]) {
        Ok(exe) => exe,
        Err(e) => return Outcome::Fail(format!("compile: {}", build::head(&e, 2))),
    };
    if !presents() {
        return Outcome::Skip("no display for SDL's gamepads to start under".into());
    }
    let spec = RunSpec { timeout: ctx.timeout, ..RunSpec::default() };
    let out = build::run(ctx, p, &built, &spec);
    let text = out.stdout_str();
    if !out.ok() {
        return Outcome::Fail(format!("exit {}\n{}", out.shell_status(), build::head(&text, 4)));
    }
    Outcome::Pass(text.lines().last().unwrap_or("").to_string())
}

/// A program that opens a window and sends itself SIGTERM. Here rather than
/// beside node's exit statuses because node has no window to open, and
/// beside the canvas because this is the group that has a display.
const SIGNAL: &str = "tests/window/signal.ts";

/// The signal's default action, which is what node takes for one nothing
/// asked to handle. A program that prints instead ran on after it.
fn dies_of_sigterm(ctx: &Ctx, p: &Program) -> Outcome {
    let built = match build::build(ctx, p, &[]) {
        Ok(exe) => exe,
        Err(e) => return Outcome::Fail(format!("compile: {}", build::head(&e, 2))),
    };
    if !presents() {
        return Outcome::Skip("no display to open a window on".into());
    }
    let spec = RunSpec { timeout: ctx.timeout, ..RunSpec::default() };
    let out = build::run(ctx, p, &built, &spec);
    match out.signal {
        Some(15) => Outcome::Pass("died of SIGTERM".into()),
        _ => Outcome::Fail(format!(
            "exit {}\n{}",
            out.shell_status(),
            build::head(&out.stdout_str(), 2)
        )),
    }
}

/// One pinned IDL file and the declarations of it one package answers for.
/// The `audio` group holds Web Audio to its IDL with the same check.
pub(crate) struct Standard {
    pub path: &'static str,
    /// Further pinned files read as more of the same standard, the way a
    /// codec registration's `partial dictionary` adds to WebCodecs'.
    pub also: &'static [&'static str],
    pub module: &'static str,
    pub owned: &'static [&'static str],
    pub renamed: &'static [idl::Renamed],
    pub scratch: &'static str,
    pub done: &'static str,
    pub realm: Option<&'static idl::Realm<'static>>,
}

const HTML: Standard = Standard {
    path: "runtime/vendor/whatwg/html.idl",
    module: "ferrits:canvas",
    owned: OWNED,
    renamed: &[],
    scratch: "canvas-idl",
    done: "canvas idl: ok",
    realm: None,
    also: &[],
};

/// The Geometry Interfaces, every declaration of which is `ferrits:geometry`'s.
const GEOMETRY: Standard = Standard {
    path: "runtime/vendor/w3c/geometry.idl",
    module: "ferrits:geometry",
    owned: &[],
    renamed: &[],
    scratch: "geometry-idl",
    done: "geometry idl: ok",
    realm: None,
    also: &[],
};

/// The Gamepad API, `ferrits:window/gamepad`, with `getGamepads()` on the
/// global `navigator` the way a page has it. `WindowEventHandlers` is not
/// here: a program for node has no global `window` to fire the two events on.
const GAMEPAD: Standard = Standard {
    path: "runtime/vendor/w3c/gamepad.idl",
    module: "ferrits:window/gamepad",
    owned: &[
        "Gamepad",
        "GamepadButton",
        "GamepadTouch",
        "GamepadMappingType",
        "GamepadHapticActuator",
        "GamepadHapticsResult",
        "GamepadHapticEffectType",
        "GamepadEffectParameters",
        "Navigator",
        "GamepadEvent",
        "GamepadEventInit",
    ],
    renamed: &[idl::Renamed { owner: "Navigator", ts: "(typeof navigator)" }],
    scratch: "gamepad-idl",
    done: "gamepad idl: ok",
    realm: None,
    also: &[],
};

/// The declarations of `html.idl` that are this surface. The file is the
/// whole of HTML, so the list is what separates a canvas from a document.
const OWNED: &[&str] = &[
    "CanvasRenderingContext2D",
    "CanvasRenderingContext2DSettings",
    "OffscreenCanvas",
    "OffscreenCanvasRenderingContext2D",
    "OffscreenRenderingContextId",
    "ImageBitmapRenderingContext",
    "ImageBitmapRenderingContextSettings",
    "ImageEncodeOptions",
    "CanvasGradient",
    "CanvasPattern",
    "TextMetrics",
    "Path2D",
    "ImageData",
    "ImageDataSettings",
    "ImageDataPixelFormat",
    "ImageBitmap",
    "ImageBitmapOptions",
    "ImageOrientation",
    "PremultiplyAlpha",
    "ColorSpaceConversion",
    "ResizeQuality",
    "PredefinedColorSpace",
    "CanvasColorType",
    "CanvasFillRule",
    "ImageSmoothingQuality",
    "CanvasLineCap",
    "CanvasLineJoin",
    "CanvasTextAlign",
    "CanvasTextBaseline",
    "CanvasDirection",
    "CanvasFontKerning",
    "CanvasFontStretch",
    "CanvasFontVariantCaps",
    "CanvasTextRendering",
];

/// Every member of a surface a pinned IDL declares, checked by the compiler
/// the way the `webgpu` group checks `webgpu.idl`.
pub(crate) fn coverage(ctx: &Ctx, standard: &Standard) -> Outcome {
    let mut text = String::new();
    for file in std::iter::once(&standard.path).chain(standard.also) {
        let path = ctx.root.join(file);
        let Ok(part) = std::fs::read_to_string(&path) else {
            return Outcome::Fail(format!("cannot read {}", path.display()));
        };
        text.push_str(&part);
        text.push('\n');
    }
    let idl = match idl::Idl::parse(&text) {
        Ok(idl) => idl,
        Err(e) => return Outcome::Fail(format!("reading the pinned IDL: {e}")),
    };
    for name in standard.owned {
        if !idl.blocks.iter().any(|b| b.name == *name) {
            return Outcome::Fail(format!("the pinned IDL no longer declares `{name}`"));
        }
    }
    let dir = ctx.scratch.dir(standard.scratch);
    let file = dir.join("idl.ts");
    let probe = idl::Probe {
        module: standard.module,
        only: standard.owned,
        elsewhere: &[],
        renamed: standard.renamed,
        done: standard.done,
        realm: standard.realm,
    };
    if let Err(e) = std::fs::write(&file, idl.probe(&probe)) {
        return Outcome::Fail(format!("writing {}: {e}", file.display()));
    }
    if let (Some(realm), Some(text)) = (standard.realm, idl.realm_probe(&probe)) {
        let other = dir.join(realm.file);
        if let Err(e) = std::fs::write(&other, text) {
            return Outcome::Fail(format!("writing {}: {e}", other.display()));
        }
    }
    let p = Program::load(&ctx.root, &file);
    let built = match build::build(ctx, &p, &[]) {
        Ok(exe) => exe,
        Err(e) => {
            return Outcome::Fail(format!(
                "the package does not carry every member the pinned IDL declares:\n{}",
                idl::diagnostics(&e, 6)
            ));
        }
    };
    let spec = RunSpec { timeout: ctx.timeout, ..RunSpec::default() };
    let out = build::run(ctx, &p, &built, &spec);
    if !out.ok() {
        return Outcome::Fail(format!("exit {}\n{}", out.shell_status(), build::head(&out.stdout_str(), 4)));
    }
    let owned = |name: &str| standard.owned.is_empty() || standard.owned.contains(&name);
    let blocks = idl.blocks.iter().filter(|b| owned(&b.name));
    let (members, declarations) = blocks.fold((0, 0), |(m, d), b| (m + b.members.len(), d + 1));
    Outcome::Pass(format!("{members} members of {declarations} declarations"))
}

fn fixture(ctx: &Ctx, p: &Program, windowed: bool) -> Outcome {
    let built = match build::build(ctx, p, &["--rc-check"]) {
        Ok(exe) => exe,
        Err(e) => return Outcome::Fail(format!("compile: {}", build::head(&e, 2))),
    };
    let Some(dawn) = library("FERRITS_DAWN_LIBRARY") else {
        return Outcome::Skip("no Dawn: set FERRITS_DAWN_LIBRARY to libwebgpu_dawn.so".into());
    };
    let Some(skia) = library("FERRITS_SKIA_LIBRARY") else {
        return Outcome::Skip("no Skia: set FERRITS_SKIA_LIBRARY to libferrits_skia.so".into());
    };
    if windowed && !presents() {
        return Outcome::Skip("no display for a canvas to present to".into());
    }
    let env = vec![
        ("FERRITS_DAWN_LIBRARY".to_string(), dawn),
        ("FERRITS_SKIA_LIBRARY".to_string(), skia),
    ];
    let spec = RunSpec { env: &env, timeout: ctx.timeout, ..RunSpec::default() };
    let out = build::run(ctx, p, &built, &spec);
    if out.timed_out {
        return Outcome::Fail(format!("timed out after {}s", ctx.timeout.as_secs()));
    }
    if let Some(signal) = out.signal {
        return Outcome::Fail(format!("died with signal {signal}\n{}", build::head(&out.stdout_str(), 4)));
    }
    let text = out.stdout_str();
    // A machine with both libraries and no device says so rather than
    // failing, which is what the WebGPU fixtures beside these do.
    if !out.ok() && (text.contains("NotSupportedError") || text.contains("adapter")) {
        return Outcome::Skip(build::head(&text, 1));
    }
    if !out.ok() {
        return Outcome::Fail(format!("exit {}\n{}", out.shell_status(), build::head(&text, 6)));
    }
    Outcome::Pass(text.lines().last().unwrap_or("").to_string())
}
