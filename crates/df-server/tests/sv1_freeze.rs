//! SV.1 — server must stay responsive: empty TCP connections, half-sent bodies and a long
//! CPU-bound request must not delay `/api/health`. Each scenario is repeated 50 times.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Server {
    child: std::process::Child,
    addr: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start() -> Server {
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let child = std::process::Command::new(env!("CARGO_BIN_EXE_df-server"))
        .args(["--port", &port.to_string(), "--root"])
        .arg(root)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn df-server");
    let s = Server {
        child,
        addr: format!("127.0.0.1:{port}"),
    };
    for _ in 0..100 {
        if health(&s.addr).is_some() {
            return s;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("server did not start");
}

fn health(addr: &str) -> Option<String> {
    let mut s = TcpStream::connect(addr).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    s.write_all(
        format!("GET /api/health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .ok()?;
    let mut out = String::new();
    s.read_to_string(&mut out).ok()?;
    Some(out)
}

fn assert_health_fast(addr: &str, what: &str, round: usize) {
    let t = Instant::now();
    let r = health(addr).unwrap_or_else(|| panic!("{what}: health unanswered (round {round})"));
    assert!(r.starts_with("HTTP/1.1 200"), "{what}: {r}");
    assert!(
        t.elapsed() < Duration::from_secs(1),
        "{what}: health took {:?} (round {round})",
        t.elapsed()
    );
}

#[test]
fn health_answers_with_empty_and_half_sent_connections() {
    let srv = start();
    for round in 0..50 {
        let mut held: Vec<TcpStream> = Vec::new();
        for i in 0..20 {
            let mut c = TcpStream::connect(&srv.addr).unwrap();
            if i % 2 == 1 {
                c.write_all(
                    format!(
                        "POST /api/validate HTTP/1.1\r\nHost: {}\r\nX-DetForge-Client: t\r\nContent-Length: 90000\r\n\r\nx",
                        srv.addr
                    )
                    .as_bytes(),
                )
                .unwrap();
            }
            held.push(c);
        }
        assert_health_fast(&srv.addr, "20 idle/half-sent connections", round);
    }
}

#[test]
fn health_answers_during_long_coinc() {
    let srv = start();
    let body = serde_json::json!({
        "mode": "muon-tomography", "separation_mm": 10000, "source_offset_mm": 0,
        "coincidence_window_ns": 1000, "discriminator": "leading-edge", "events": 2000000,
        "det_x_mm": 100, "det_y_mm": 100, "det_thick_mm": 10, "n_planes": 2,
        "source_activity_bq": 1e10, "background_rate_hz": 1e4,
        "sensor_id": "hamamatsu.r9880u_110", "target_material": "Pb", "target_thick_mm": 50,
        "muon_momentum_mev_c": 3000, "tracker_spacing_mm": 100
    })
    .to_string();
    // The server caps `events` (one request is ~0.2 s), so the long computation is kept going
    // by back-to-back requests. Three loops exceed the two CPU-heavy slots, so one request is
    // always queued while two compute; every health check below overlaps that load.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let in_flight = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let loops: Vec<_> = (0..3)
        .map(|_| {
            let (addr, body) = (srv.addr.clone(), body.clone());
            let (stop, in_flight) = (stop.clone(), in_flight.clone());
            std::thread::spawn(move || {
                let mut done = 0usize;
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    in_flight.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let mut s = TcpStream::connect(&addr).unwrap();
                    s.set_read_timeout(Some(Duration::from_secs(120))).unwrap();
                    s.write_all(
                        format!(
                            "POST /api/coinc HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .unwrap();
                    let mut out = String::new();
                    let _ = s.read_to_string(&mut out);
                    in_flight.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                    assert!(
                        out.starts_with("HTTP/1.1 200"),
                        "coinc reply: {}",
                        &out[..out.len().min(300)]
                    );
                    done += 1;
                }
                done
            })
        })
        .collect();
    std::thread::sleep(Duration::from_millis(200));
    let mut overlapping = 0;
    for round in 0..50 {
        let busy_before = in_flight.load(std::sync::atomic::Ordering::SeqCst) > 0;
        assert_health_fast(&srv.addr, "long /api/coinc", round);
        if busy_before && in_flight.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            overlapping += 1;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut total = 0;
    for l in loops {
        total += l.join().expect("coinc loop panicked");
    }
    // The scenario is only meaningful if the computation really overlapped the health checks.
    assert!(total >= 3, "only {total} coinc requests completed");
    assert!(
        overlapping >= 45,
        "only {overlapping}/50 health checks overlapped a running /api/coinc"
    );
}
