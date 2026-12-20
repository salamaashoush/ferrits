use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "ferrits-arena3d-e2e-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn ferrits_bin() -> &'static str {
    env!("CARGO_BIN_EXE_ferrits")
}

fn build_ferrits(entry: &Path, out: &Path, extra_flags: &[&str]) {
    let mut cmd = Command::new(ferrits_bin());
    cmd.current_dir(repo_root())
        .arg("build")
        .args(extra_flags)
        .arg(entry)
        .arg("-o")
        .arg(out);
    let output = cmd.output().expect("spawn ferrits build");
    assert!(
        output.status.success(),
        "ferrits build {:?} for {} failed:\nstdout:\n{}\nstderr:\n{}",
        extra_flags,
        entry.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

fn parse_kv(line: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    line.split_whitespace()
        .find_map(|tok| tok.strip_prefix(&prefix).map(str::to_string))
}

fn assert_valid_png_128x128(path: &Path) {
    assert!(path.is_file(), "expected minimap PNG at {}", path.display());
    let bytes = std::fs::read(path).expect("read minimap PNG");
    assert!(
        bytes.len() > 400,
        "minimap PNG {} unexpectedly small ({} bytes)",
        path.display(),
        bytes.len()
    );
    assert_eq!(
        &bytes[..8],
        b"\x89PNG\r\n\x1a\n",
        "minimap PNG {} missing PNG magic header",
        path.display()
    );
    assert_eq!(
        &bytes[12..16],
        b"IHDR",
        "minimap PNG {} missing IHDR chunk",
        path.display()
    );
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    assert_eq!(
        (width, height),
        (128, 128),
        "minimap PNG {} expected 128x128 IHDR, got {}x{}",
        path.display(),
        width,
        height
    );
}

#[test]
fn arena3d_multiplayer_e2e_and_wasm32_browser() {
    let root = repo_root();
    let tmp = TempDir::new("full");

    let server_src = root.join("examples/arena3d/server.ts");
    let client_src = root.join("examples/arena3d/client.ts");
    let browser_src = root.join("examples/arena3d/browser_client.ts");

    let server_bin = tmp.path().join("arena3d_server");
    let client_bin = tmp.path().join("arena3d_client");
    let minimap_png = tmp.path().join("minimap.png");

    // 1. Compile authoritative server & desktop/headless client with --release --rc-check.
    build_ferrits(&server_src, &server_bin, &["--release", "--rc-check"]);
    build_ferrits(&client_src, &client_bin, &["--release", "--rc-check"]);

    // 2. Spawn server on an ephemeral port for 90 ticks.
    let mut server = Command::new(&server_bin)
        .args(["--port=0", "--max-ticks=90"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn arena3d_server");

    let server_stdout = server.stdout.take().expect("server stdout");
    let server_stderr = server.stderr.take().expect("server stderr");

    let (port_tx, port_rx) = mpsc::channel::<u16>();
    let stdout_thread = std::thread::spawn(move || {
        let reader = BufReader::new(server_stdout);
        let mut collected = String::new();
        let mut sent_port = false;
        for line in reader.lines() {
            let line = line.expect("read server stdout line");
            if !sent_port
                && let Some(port_str) = line.strip_prefix("READY ")
                && let Ok(port) = port_str.trim().parse::<u16>()
            {
                let _ = port_tx.send(port);
                sent_port = true;
            }
            collected.push_str(&line);
            collected.push('\n');
        }
        collected
    });

    let stderr_thread = std::thread::spawn(move || {
        let mut buf = String::new();
        let mut reader = server_stderr;
        let _ = reader.read_to_string(&mut buf);
        buf
    });

    let port = match port_rx.recv_timeout(Duration::from_secs(10)) {
        Ok(p) if p > 0 => p,
        other => {
            let _ = server.kill();
            let _ = server.wait();
            let out = stdout_thread.join().unwrap_or_default();
            let err = stderr_thread.join().unwrap_or_default();
            panic!("failed to receive READY <port> ({other:?})\nstdout:\n{out}\nstderr:\n{err}");
        }
    };

    // 3. Spawn two real headless client processes connected to the live server (`p1` writes minimap PNG).
    let url = format!("ws://127.0.0.1:{port}/arena");
    let minimap_flag = format!("--minimap={}", minimap_png.display());
    let p1_child = Command::new(&client_bin)
        .args([
            "--headless",
            &format!("--url={url}"),
            "--ticks=40",
            "--name=p1",
            &minimap_flag,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn client p1");

    let p2_child = Command::new(&client_bin)
        .args([
            "--headless",
            &format!("--url={url}"),
            "--ticks=40",
            "--name=p2",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn client p2");

    let p1_out = p1_child.wait_with_output().expect("wait client p1");
    let p2_out = p2_child.wait_with_output().expect("wait client p2");
    let server_status = server.wait().expect("wait server");

    let server_stdout_str = stdout_thread.join().expect("join server stdout");
    let server_stderr_str = stderr_thread.join().expect("join server stderr");

    // 4. Verify both clients exited cleanly with 0 RC leaks and valid physics, LZ4, RTT, interpolation, & minimap stats.
    for (name, output) in [("p1", &p1_out), ("p2", &p2_out)] {
        let out_str = String::from_utf8_lossy(&output.stdout);
        let err_str = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "client {name} failed (exit {:?}):\nstdout:\n{out_str}\nstderr:\n{err_str}",
            output.status.code(),
        );
        assert!(
            !err_str.contains("leak"),
            "client {name} reported RC leaks on stderr:\n{err_str}",
        );

        let ok_line = out_str
            .lines()
            .find(|l| l.starts_with("CLIENT_OK "))
            .unwrap_or_else(|| {
                panic!("client {name} missing CLIENT_OK summary:\nstdout:\n{out_str}\nstderr:\n{err_str}")
            });

        let snapshots: usize = parse_kv(ok_line, "snapshots")
            .expect("snapshots")
            .parse()
            .expect("snapshots usize");
        let bodies: usize = parse_kv(ok_line, "bodies")
            .expect("bodies")
            .parse()
            .expect("bodies usize");
        let max_disp: f64 = parse_kv(ok_line, "maxDisp")
            .expect("maxDisp")
            .parse()
            .expect("maxDisp f64");
        let ratio: f64 = parse_kv(ok_line, "ratio")
            .expect("ratio")
            .parse()
            .expect("ratio f64");
        let pings: usize = parse_kv(ok_line, "pings")
            .expect("pings")
            .parse()
            .expect("pings usize");
        let rtt_ms: f64 = parse_kv(ok_line, "rttMs")
            .expect("rttMs")
            .parse()
            .expect("rttMs f64");
        let interp: usize = parse_kv(ok_line, "interp")
            .expect("interp")
            .parse()
            .expect("interp usize");
        let minimap_bytes: usize = parse_kv(ok_line, "minimapPng")
            .expect("minimapPng")
            .parse()
            .expect("minimapPng usize");

        assert!(snapshots >= 40, "client {name} received too few snapshots: {ok_line}");
        assert!(bodies >= 24, "client {name} expected >= 24 bodies: {ok_line}");
        assert!(
            max_disp > 0.5,
            "client {name} saw insufficient 3D physics motion (<= 0.5): {ok_line}"
        );
        assert!(
            ratio < 0.85,
            "client {name} LZ4 compression ratio >= 0.85: {ok_line}"
        );
        assert!(pings >= 2, "client {name} exchanged too few RTT pings (< 2): {ok_line}");
        assert!(
            (0.0..500.0).contains(&rtt_ms),
            "client {name} RTT out of expected [0, 500) ms range: {ok_line}"
        );
        assert!(interp > 0, "client {name} computed 0 interpolated frames: {ok_line}");
        assert!(
            minimap_bytes > 400,
            "client {name} rendered minimap PNG too small: {ok_line}"
        );
    }

    // 5. Verify p1's `--minimap=<tmp>/minimap.png` is a real 128x128 PNG on disk.
    assert_valid_png_128x128(&minimap_png);

    // 6. Verify server exited cleanly with 0 RC leaks and served both players + pings.
    assert!(
        server_status.success(),
        "server failed (exit {:?}):\nstdout:\n{server_stdout_str}\nstderr:\n{server_stderr_str}",
        server_status.code(),
    );
    assert!(
        !server_stderr_str.contains("leak"),
        "server reported RC leaks on stderr:\n{server_stderr_str}",
    );
    let srv_line = server_stdout_str
        .lines()
        .find(|l| l.starts_with("SERVER_DONE "))
        .unwrap_or_else(|| {
            panic!(
                "server missing SERVER_DONE summary:\nstdout:\n{server_stdout_str}\nstderr:\n{server_stderr_str}"
            )
        });
    let srv_ticks: usize = parse_kv(srv_line, "ticks")
        .expect("ticks")
        .parse()
        .expect("ticks usize");
    let srv_max_players: usize = parse_kv(srv_line, "maxPlayers")
        .expect("maxPlayers")
        .parse()
        .expect("maxPlayers usize");
    let srv_ratio: f64 = parse_kv(srv_line, "ratio")
        .expect("ratio")
        .parse()
        .expect("ratio f64");
    let srv_pings: usize = parse_kv(srv_line, "pings")
        .expect("pings")
        .parse()
        .expect("pings usize");
    assert_eq!(srv_ticks, 90, "server tick count mismatch: {srv_line}");
    assert_eq!(srv_max_players, 2, "server should have seen 2 players: {srv_line}");
    assert!(
        srv_ratio < 0.85,
        "server LZ4 compression ratio >= 0.85: {srv_line}"
    );
    assert!(
        srv_pings >= 4,
        "server should have answered >= 4 RTT pings across p1 & p2: {srv_line}"
    );

    // 7. Compile examples/arena3d/browser_client.ts for --target wasm32-browser.
    let web_dir = tmp.path().join("arena3d_web");
    std::fs::create_dir_all(&web_dir).expect("create web out dir");
    let wasm_out = web_dir.join("arena3d.wasm");
    build_ferrits(
        &browser_src,
        &wasm_out,
        &["--release", "--target", "wasm32-browser"],
    );

    assert!(wasm_out.is_file(), "expected {} to be emitted", wasm_out.display());
    let wasm_bytes = std::fs::read(&wasm_out).expect("read arena3d.wasm");
    assert!(
        wasm_bytes.len() > 100_000 && &wasm_bytes[..4] == b"\0asm",
        "invalid wasm32-browser binary ({} bytes)",
        wasm_bytes.len()
    );

    let js_host = web_dir.join("ferrits.js");
    assert!(
        js_host.is_file() && std::fs::metadata(&js_host).unwrap().len() > 1000,
        "expected non-empty {} browser host bundle",
        js_host.display()
    );

    let html = web_dir.join("arena3d.html");
    assert!(
        html.is_file() && std::fs::metadata(&html).unwrap().len() > 100,
        "expected non-empty {} browser entry page",
        html.display()
    );

    // 8. Execute the wasm32-browser build in headless Chrome and verify BROWSER_SIM_OK + stb_image + DOM.
    let browser_run = Command::new(ferrits_bin())
        .current_dir(&root)
        .env("FERRITS_HEADLESS", "1")
        .args([
            "run",
            "--release",
            "--target",
            "wasm32-browser",
            "examples/arena3d/browser_client.ts",
        ])
        .output()
        .expect("spawn ferrits run --target wasm32-browser");
    let browser_stdout = String::from_utf8_lossy(&browser_run.stdout);
    let browser_stderr = String::from_utf8_lossy(&browser_run.stderr);
    assert!(
        browser_run.status.success(),
        "wasm32-browser run failed (exit {:?}):\nstdout:\n{browser_stdout}\nstderr:\n{browser_stderr}",
        browser_run.status.code(),
    );
    let sim_line = browser_stdout
        .lines()
        .find(|l| l.starts_with("BROWSER_SIM_OK "))
        .unwrap_or_else(|| {
            panic!(
                "browser client missing BROWSER_SIM_OK line:\nstdout:\n{browser_stdout}\nstderr:\n{browser_stderr}"
            )
        });
    let browser_bodies: usize = parse_kv(sim_line, "bodies")
        .expect("bodies")
        .parse()
        .expect("bodies usize");
    let browser_ratio: f64 = parse_kv(sim_line, "ratio")
        .expect("ratio")
        .parse()
        .expect("ratio f64");
    let stb_png: usize = parse_kv(sim_line, "stbPng")
        .expect("stbPng")
        .parse()
        .expect("stbPng usize");
    let thumb_png: usize = parse_kv(sim_line, "thumbPng")
        .expect("thumbPng")
        .parse()
        .expect("thumbPng usize");
    let iso_png: usize = parse_kv(sim_line, "isoPng")
        .expect("isoPng")
        .parse()
        .expect("isoPng usize");
    let dom_status = parse_kv(sim_line, "dom").expect("dom");

    assert!(browser_bodies >= 24, "browser sim expected >= 24 bodies: {sim_line}");
    assert!(browser_ratio < 0.85, "browser LZ4 ratio >= 0.85: {sim_line}");
    assert!(stb_png > 400, "browser stb_image PNG too small: {sim_line}");
    assert!(thumb_png > 100, "browser stb_image thumbnail PNG too small: {sim_line}");
    assert!(iso_png > 400, "browser isometric PNG too small: {sim_line}");
    assert_eq!(dom_status, "ok", "browser DOM viewport failed to mount: {sim_line}");
}
