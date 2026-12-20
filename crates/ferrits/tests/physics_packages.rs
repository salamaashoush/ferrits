use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempApp {
    dir: PathBuf,
}

impl TempApp {
    fn new(tag: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "ferrits-physics-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("node_modules/@ferrits")).unwrap();

        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();

        #[cfg(unix)]
        {
            for pkg in ["box2d", "box3d"] {
                let src = repo_root.join("packages").join(pkg);
                let dst = dir.join("node_modules/@ferrits").join(pkg);
                std::os::unix::fs::symlink(&src, &dst).unwrap();
            }
        }

        let app = Self { dir };
        app.write(
            "package.json",
            r#"{ "name": "physics-app", "version": "1.0.0", "type": "module" }"#,
        );
        app
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let p = self.dir.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&p, content).unwrap();
        p
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for TempApp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn ferrits_bin() -> &'static str {
    env!("CARGO_BIN_EXE_ferrits")
}

fn run_ferrits_build_and_exec(dir: &Path, entry: &Path, out_bin: &Path, extra_flags: &[&str]) -> String {
    let mut cmd = Command::new(ferrits_bin());
    cmd.current_dir(dir)
        .arg(entry)
        .arg("-o")
        .arg(out_bin)
        .args(extra_flags);
    let build = cmd.output().expect("spawn ferrits");
    assert!(
        build.status.success(),
        "ferrits build {:?} failed:\nstdout:\n{}\nstderr:\n{}",
        extra_flags,
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let run = Command::new(out_bin).output().expect("run compiled binary");
    assert!(
        run.status.success(),
        "binary {:?} failed (exit {:?}):\nstdout:\n{}\nstderr:\n{}",
        extra_flags,
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8_lossy(&run.stdout).into_owned()
}

fn find_wasmtime() -> Option<PathBuf> {
    let probe = Command::new("which").arg("wasmtime").output().ok()?;
    if probe.status.success() {
        let p = String::from_utf8_lossy(&probe.stdout).trim().to_string();
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    None
}

#[test]
fn box2d_end_to_end_o1_release_rc_check_and_sanitize() {
    let app = TempApp::new("box2d-e2e");
    let entry = app.write(
        "main.ts",
        r#"
import { World, BodyType, version, simdWidth, aliveWorlds } from "@ferrits/box2d";

function assert(cond: boolean, msg: string): void {
  if (!cond) throw new Error("ASSERT FAILED: " + msg);
}

// 1. Version & SIMD width
const ver = version();
assert(ver.startsWith("3.3."), "expected Box2D 3.3.x, got " + ver);
const sw = simdWidth();
assert(sw === 4 || sw === 8, "unexpected SIMD width " + sw);

// 2. Deterministic Perceus ferrits_ext cleanup without explicit destroy()
function runScopedWorld(): void {
  const temp = new World({ gravity: { x: 0, y: -10 } });
  assert(aliveWorlds() === 1, "expected 1 alive world in scope");
  const b = temp.createBody({ type: BodyType.Dynamic, y: 5 });
  b.addBox(0.5, 0.5);
  temp.step(1 / 60, 4);
  assert(b.y < 5, "scoped body should fall");
}
runScopedWorld();
assert(aliveWorlds() === 0, "expected 0 alive worlds after Perceus drop, got " + aliveWorlds());

// 3. Full 2D simulation: ground, falling box, bouncing circle, capsule, joints, raycast, batched readback
const world = new World({ gravity: { x: 0, y: -9.81 } });
assert(world.isValid, "world should be valid");

const g = world.getGravity();
assert(Math.abs(g.y + 9.81) < 1e-3, "gravity.y mismatch");

// Ground top surface at y = 0
const ground = world.createBody({ type: BodyType.Static, x: 0, y: -1 });
ground.addBox(50, 1, { friction: 0.6, restitution: 0.0 });

// Falling 2x2 box starting at y = 6
const box = world.createBody({ type: BodyType.Dynamic, x: 0, y: 6 });
box.addBox(1, 1, { density: 1.0, friction: 0.5, restitution: 0.0 });
assert(Math.abs(box.mass - 4.0) < 1e-3, "expected 2x2 box mass 4.0, got " + box.mass);

// Bouncing ball starting at (5, 4) with high restitution
const ball = world.createBody({ type: BodyType.Dynamic, x: 5, y: 4 });
ball.addCircle(0.5, 0, 0, { density: 1.0, friction: 0.2, restitution: 0.85 });

// Capsule with horizontal impulse (kept clear of the box at x = 0)
const cap = world.createBody({ type: BodyType.Dynamic, x: -20, y: 2 });
cap.addCapsule(0, -0.5, 0, 0.5, 0.3, { density: 1.0, friction: 0.3 });
cap.applyLinearImpulseToCenter(6.0, 0.0);

// Pendulum with distance joint (length = 3)
const anchor = world.createBody({ type: BodyType.Static, x: 15, y: 10 });
const bob = world.createBody({ type: BodyType.Dynamic, x: 18, y: 10 });
bob.addCircle(0.4, 0, 0, { density: 1.0 });
const distJoint = world.createDistanceJoint(anchor, bob, { length: 3.0 });
assert(distJoint !== 0, "distance joint id should be non-zero");

// Motorized revolute joint
const hub = world.createBody({ type: BodyType.Static, x: -15, y: 8 });
const arm = world.createBody({ type: BodyType.Dynamic, x: -15, y: 8 });
arm.addBox(1.5, 0.2, { density: 1.0 });
const revJoint = world.createRevoluteJoint(hub, arm, {
  enableMotor: true,
  maxMotorTorque: 50.0,
  motorSpeed: 4.0,
});
assert(revJoint !== 0, "revolute joint id should be non-zero");

let sawBallBounceUp = false;
let prevBallVy = 0;
for (let i = 0; i < 200; i++) {
  world.step(1 / 60, 4);
  const bvel = ball.getLinearVelocity();
  if (prevBallVy < -1.0 && bvel.y > 1.0) {
    sawBallBounceUp = true;
  }
  prevBallVy = bvel.y;
}

// Verify box settled cleanly on ground (center at y = 1.0)
const boxPos = box.getPosition();
const boxVel = box.getLinearVelocity();
assert(Math.abs(boxPos.y - 1.0) < 0.05, "box should settle near y=1, got " + boxPos.y);
assert(Math.abs(boxVel.y) < 0.1, "box should be at rest, vy=" + boxVel.y);
assert(sawBallBounceUp, "ball should have bounced upward off ground");
assert(cap.x > -19.0 && cap.x < -5.0, "capsule should have moved right from impulse, x=" + cap.x);

// Verify distance joint kept bob at distance ~3 from anchor
const dx = bob.x - 15.0;
const dy = bob.y - 10.0;
const dist = Math.sqrt(dx * dx + dy * dy);
assert(Math.abs(dist - 3.0) < 0.15, "pendulum length drifted: " + dist);

// Verify revolute motor rotated arm
assert(Math.abs(arm.angle) > 0.2 || Math.abs(arm.angularVelocity) > 1.0, "motorized arm did not spin");

// Verify closest raycast down onto the settled box
const hit = world.castRayClosest({ x: 0, y: 10 }, { x: 0, y: -20 });
assert(hit !== null, "raycast should hit settled box");
assert(hit!.bodyId === box.id, "raycast should hit box body");
assert(hit!.normal.y > 0.95, "raycast normal should point up, ny=" + hit!.normal.y);
assert(Math.abs(hit!.point.y - 2.0) < 0.08, "raycast should hit box top at y=2, got " + hit!.point.y);

// Verify miss returns null
const miss = world.castRayClosest({ x: 0, y: 50 }, { x: 0, y: 10 });
assert(miss === null, "upward ray from y=50 should miss");

// Zero-alloc raycast variant
const rayBuf = new Float32Array(5);
const hitId = world.castRayClosestInto(0, 10, 0, -20, rayBuf);
assert(hitId === box.id && Math.abs(rayBuf[1]! - 2.0) < 0.08, "castRayClosestInto mismatch");

// Zero-copy batched transform readback
const ids = new Float64Array([box.id, ball.id, bob.id]);
const xfs = new Float32Array(ids.length * 3);
const written = world.readTransforms(ids, xfs);
assert(written === 3, "expected 3 batched transforms, got " + written);
assert(Math.abs(xfs[0]! - box.x) < 1e-5, "batched box.x mismatch");
assert(Math.abs(xfs[1]! - box.y) < 1e-5, "batched box.y mismatch");
assert(Math.abs(xfs[2]! - box.angle) < 1e-5, "batched box.angle mismatch");

// Explicit destroy + exception unwinding check
world.destroy();
assert(!world.isValid, "destroyed world should be invalid");
assert(aliveWorlds() === 0, "aliveWorlds should be 0 after destroy");

let caught = false;
try {
  world.step(1 / 60, 4);
} catch (e) {
  caught = true;
}
assert(caught, "stepping destroyed world must throw");

console.log("box2d ok", ver, sw, boxPos.y.toFixed(2));
"#,
    );

    let bin_o1 = app.path().join("box2d_o1");
    let out_o1 = run_ferrits_build_and_exec(app.path(), &entry, &bin_o1, &["--rc-check"]);
    assert!(out_o1.contains("box2d ok 3.3."), "unexpected O1 output: {out_o1}");

    let bin_rel = app.path().join("box2d_rel");
    let out_rel =
        run_ferrits_build_and_exec(app.path(), &entry, &bin_rel, &["--release", "--rc-check"]);
    assert!(out_rel.contains("box2d ok 3.3."), "unexpected release output: {out_rel}");

    let bin_san = app.path().join("box2d_san");
    let out_san = run_ferrits_build_and_exec(app.path(), &entry, &bin_san, &["--sanitize"]);
    assert!(out_san.contains("box2d ok 3.3."), "unexpected sanitize output: {out_san}");
}

#[test]
fn box3d_end_to_end_o1_release_rc_check_and_sanitize() {
    let app = TempApp::new("box3d-e2e");
    let entry = app.write(
        "main.ts",
        r#"
import { World3D, BodyType, version, simdWidth, aliveWorlds } from "@ferrits/box3d";

function assert(cond: boolean, msg: string): void {
  if (!cond) throw new Error("ASSERT FAILED: " + msg);
}

// 1. Version & SIMD width
const ver = version();
assert(ver.startsWith("0.2."), "expected Box3D 0.2.x, got " + ver);
const sw = simdWidth();
assert(sw === 4 || sw === 8, "unexpected SIMD width " + sw);

// 2. Deterministic Perceus ferrits_ext cleanup without explicit destroy()
function runScopedWorld(): void {
  const temp = new World3D({ gravity: { x: 0, y: -10, z: 0 } });
  assert(aliveWorlds() === 1, "expected 1 alive 3D world in scope");
  const b = temp.createBody({ type: BodyType.Dynamic, position: { x: 0, y: 5, z: 0 } });
  b.addBox(0.5, 0.5, 0.5);
  temp.step(1 / 60, 4);
  assert(b.y < 5, "scoped 3D body should fall");
}
runScopedWorld();
assert(aliveWorlds() === 0, "expected 0 alive 3D worlds after Perceus drop, got " + aliveWorlds());

// 3. Full 3D simulation: ground slab, falling box, bouncing sphere, capsule, convex hull pyramid, joints, raycast
const world = new World3D({ gravity: { x: 0, y: -9.81, z: 0 } });
assert(world.isValid, "3D world should be valid");

const g = world.getGravity();
assert(Math.abs(g.y + 9.81) < 1e-3, "gravity.y mismatch");

// Static ground slab: top surface at y = 0
const ground = world.createBody({ type: BodyType.Static, position: { x: 0, y: -1, z: 0 } });
ground.addBox(50, 1, 50, { friction: 0.6, restitution: 0.0 });

// Falling 2x2x2 cube at (0, 6, 0)
const box = world.createBody({ type: BodyType.Dynamic, position: { x: 0, y: 6, z: 0 } });
box.addBox(1, 1, 1, { density: 1.0, friction: 0.5, restitution: 0.0 });
assert(Math.abs(box.mass - 8.0) < 1e-2, "expected 2x2x2 cube mass 8.0, got " + box.mass);

// Bouncing sphere at (5, 4, 0)
const sphere = world.createBody({ type: BodyType.Dynamic, position: { x: 5, y: 4, z: 0 } });
sphere.addSphere(0.5, 0, 0, 0, { density: 1.0, friction: 0.2, restitution: 0.85 });

// Capsule with impulse along +X and +Z
const cap = world.createBody({ type: BodyType.Dynamic, position: { x: -6, y: 2, z: 0 } });
cap.addCapsule({ x: 0, y: -0.5, z: 0 }, { x: 0, y: 0.5, z: 0 }, 0.35, { density: 1.0 });
cap.applyLinearImpulseToCenter(6.0, 0.0, 4.0);

// Custom convex hull (square pyramid) passed zero-copy via Float32Array
const pyramid = world.createBody({ type: BodyType.Dynamic, position: { x: 0, y: 5, z: 6 } });
const pyramidVerts = new Float32Array([
  -1, 0, -1,
   1, 0, -1,
   1, 0,  1,
  -1, 0,  1,
   0, 2,  0,
]);
pyramid.addConvexHull(pyramidVerts, 16, { density: 1.0, friction: 0.5 });
assert(pyramid.mass > 0.5, "pyramid convex hull should have positive mass, got " + pyramid.mass);

// 3D Distance joint pendulum
const anchor = world.createBody({ type: BodyType.Static, position: { x: 15, y: 10, z: 0 } });
const bob = world.createBody({ type: BodyType.Dynamic, position: { x: 18, y: 10, z: 0 } });
bob.addSphere(0.4, 0, 0, 0, { density: 1.0 });
const distJoint = world.createDistanceJoint(anchor, bob, { length: 3.0 });
assert(distJoint !== 0, "3D distance joint id should be non-zero");

// 3D Spherical joint
const pivot = world.createBody({ type: BodyType.Static, position: { x: -15, y: 10, z: 0 } });
const link = world.createBody({ type: BodyType.Dynamic, position: { x: -15, y: 8, z: 0 } });
link.addBox(0.25, 1.0, 0.25, { density: 1.0 });
const sphJoint = world.createSphericalJoint(pivot, link, {
  anchorA: { x: 0, y: 0, z: 0 },
  anchorB: { x: 0, y: 2, z: 0 },
  enableConeLimit: true,
  coneAngle: 1.0,
});
assert(sphJoint !== 0, "3D spherical joint id should be non-zero");

let sawSphereBounceUp = false;
let prevSphereVy = 0;
for (let i = 0; i < 200; i++) {
  world.step(1 / 60, 4);
  const svel = sphere.getLinearVelocity();
  if (prevSphereVy < -1.0 && svel.y > 1.0) {
    sawSphereBounceUp = true;
  }
  prevSphereVy = svel.y;
}

// Verify cube settled cleanly on ground (center at y = 1.0)
const boxPos = box.getPosition();
const boxVel = box.getLinearVelocity();
assert(Math.abs(boxPos.y - 1.0) < 0.08, "3D box should settle near y=1, got " + boxPos.y);
assert(Math.abs(boxVel.y) < 0.15, "3D box should be at rest, vy=" + boxVel.y);
assert(sawSphereBounceUp, "3D sphere should have bounced upward off ground");
assert(cap.x > -5.5 && cap.z > 0.3, "3D capsule should move in +X/+Z");
assert(pyramid.y >= -0.2 && pyramid.y < 2.0, "pyramid convex hull should rest on ground, y=" + pyramid.y);

// Verify 3D distance joint constraint
const dx = bob.x - 15.0;
const dy = bob.y - 10.0;
const dz = bob.z - 0.0;
const dist = Math.sqrt(dx * dx + dy * dy + dz * dz);
assert(Math.abs(dist - 3.0) < 0.2, "3D pendulum length drifted: " + dist);

// Verify 3D closest raycast down onto settled box
const hit = world.castRayClosest({ x: 0, y: 10, z: 0 }, { x: 0, y: -20, z: 0 });
assert(hit !== null, "3D raycast should hit settled box");
assert(hit!.bodyId === box.id, "3D raycast should hit box body");
assert(hit!.normal.y > 0.95, "3D raycast normal should point up, ny=" + hit!.normal.y);
assert(Math.abs(hit!.point.y - 2.0) < 0.1, "3D raycast should hit top at y=2, got " + hit!.point.y);

// Verify miss returns null
const miss = world.castRayClosest({ x: 0, y: 50, z: 0 }, { x: 0, y: 10, z: 0 });
assert(miss === null, "upward 3D ray should miss");

// Zero-alloc 3D raycast variant
const rayBuf = new Float32Array(7);
const hitId = world.castRayClosestInto(0, 10, 0, 0, -20, 0, rayBuf);
assert(hitId === box.id && Math.abs(rayBuf[1]! - 2.0) < 0.1, "3D castRayClosestInto mismatch");

// Zero-copy batched 3D transform readback (7 floats per body)
const ids = new Float64Array([box.id, sphere.id, pyramid.id]);
const xfs = new Float32Array(ids.length * 7);
const written = world.readTransforms(ids, xfs);
assert(written === 3, "expected 3 batched 3D transforms, got " + written);
assert(Math.abs(xfs[0]! - box.x) < 1e-5, "batched box.x mismatch");
assert(Math.abs(xfs[1]! - box.y) < 1e-5, "batched box.y mismatch");
assert(Math.abs(xfs[2]! - box.z) < 1e-5, "batched box.z mismatch");
const qn = xfs[3]! * xfs[3]! + xfs[4]! * xfs[4]! + xfs[5]! * xfs[5]! + xfs[6]! * xfs[6]!;
assert(Math.abs(qn - 1.0) < 1e-3, "quaternion should be unit length, norm^2=" + qn);

// Explicit destroy + exception unwinding check
world.destroy();
assert(!world.isValid, "destroyed 3D world should be invalid");
assert(aliveWorlds() === 0, "aliveWorlds should be 0 after destroy");

let caught = false;
try {
  world.step(1 / 60, 4);
} catch (e) {
  caught = true;
}
assert(caught, "stepping destroyed 3D world must throw");

console.log("box3d ok", ver, sw, boxPos.y.toFixed(2));
"#,
    );

    let bin_o1 = app.path().join("box3d_o1");
    let out_o1 = run_ferrits_build_and_exec(app.path(), &entry, &bin_o1, &["--rc-check"]);
    assert!(out_o1.contains("box3d ok 0.2."), "unexpected O1 output: {out_o1}");

    let bin_rel = app.path().join("box3d_rel");
    let out_rel =
        run_ferrits_build_and_exec(app.path(), &entry, &bin_rel, &["--release", "--rc-check"]);
    assert!(out_rel.contains("box3d ok 0.2."), "unexpected release output: {out_rel}");

    let bin_san = app.path().join("box3d_san");
    let out_san = run_ferrits_build_and_exec(app.path(), &entry, &bin_san, &["--sanitize"]);
    assert!(out_san.contains("box3d ok 0.2."), "unexpected sanitize output: {out_san}");
}

#[test]
fn box2d_and_box3d_combined_release_and_wasm32() {
    let app = TempApp::new("physics-combined");
    let entry = app.write(
        "main.ts",
        r#"
import { World as World2D, BodyType as BT2, version as v2, aliveWorlds as alive2 } from "@ferrits/box2d";
import { World3D, BodyType as BT3, version as v3, aliveWorlds as alive3 } from "@ferrits/box3d";

function assert(cond: boolean, msg: string): void {
  if (!cond) throw new Error("ASSERT FAILED: " + msg);
}

// Run both engines simultaneously in the same binary with 40 bodies each
const w2 = new World2D({ gravity: { x: 0, y: -9.81 } });
const g2 = w2.createBody({ type: BT2.Static, x: 0, y: -1 });
g2.addBox(100, 1);

const w3 = new World3D({ gravity: { x: 0, y: -9.81, z: 0 } });
const g3 = w3.createBody({ type: BT3.Static, position: { x: 0, y: -1, z: 0 } });
g3.addBox(100, 1, 100);

const ids2 = new Float64Array(40);
const ids3 = new Float64Array(40);
for (let i = 0; i < 40; i++) {
  const b2 = w2.createBody({ type: BT2.Dynamic, x: (i % 8) * 1.5, y: 2 + Math.floor(i / 8) * 1.5 });
  b2.addBox(0.5, 0.5);
  ids2[i] = b2.id;

  const b3 = w3.createBody({
    type: BT3.Dynamic,
    position: { x: (i % 5) * 1.5, y: 2 + Math.floor(i / 5) * 1.5, z: (i % 3) * 1.5 },
  });
  b3.addBox(0.5, 0.5, 0.5);
  ids3[i] = b3.id;
}

for (let step = 0; step < 90; step++) {
  w2.step(1 / 60, 4);
  w3.step(1 / 60, 4);
}

const out2 = new Float32Array(40 * 3);
const out3 = new Float32Array(40 * 7);
assert(w2.readTransforms(ids2, out2) === 40, "2D batch count mismatch");
assert(w3.readTransforms(ids3, out3) === 40, "3D batch count mismatch");
assert(out2[1]! > 0.0 && out2[1]! < 3.0, "2D body[0] y out of range: " + out2[1]);
assert(out3[1]! > 0.0 && out3[1]! < 3.0, "3D body[0] y out of range: " + out3[1]);

w2.destroy();
w3.destroy();
assert(alive2() === 0 && alive3() === 0, "worlds not cleaned up");
console.log("combined ok", v2(), v3());
"#,
    );

    // 1. Native release FatLTO with RC leak checking
    let bin_rel = app.path().join("combined_rel");
    let out_rel =
        run_ferrits_build_and_exec(app.path(), &entry, &bin_rel, &["--release", "--rc-check"]);
    assert!(
        out_rel.contains("combined ok 3.3.") && out_rel.contains("0.2."),
        "unexpected combined output: {out_rel}"
    );

    // 2. Compile BOTH Box2D and Box3D together to wasm32-wasip1 (when wasi-sdk is installed)!
    if ferrits::toolchain::wasi_sdk().is_none() {
        return;
    }
    let wasm_out = app.path().join("combined.wasm");
    let build = Command::new(ferrits_bin())
        .current_dir(app.path())
        .arg(&entry)
        .arg("--target")
        .arg("wasm32-wasip1")
        .arg("-o")
        .arg(&wasm_out)
        .output()
        .expect("spawn ferrits wasm32-wasip1");
    assert!(
        build.status.success(),
        "wasm32-wasip1 build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(wasm_out.is_file(), "expected combined.wasm output");

    if let Some(wasmtime) = find_wasmtime() {
        let run = Command::new(wasmtime)
            .arg(&wasm_out)
            .output()
            .expect("run wasmtime");
        assert!(
            run.status.success(),
            "wasmtime execution failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        let out_wasm = String::from_utf8_lossy(&run.stdout);
        assert!(
            out_wasm.contains("combined ok 3.3.") && out_wasm.contains("0.2."),
            "unexpected wasm32 output: {out_wasm}"
        );
    }
}
