mod common;
use common::CommandTimeout;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

#[test]
fn scenario_rate_is_global_and_respects_duration_and_iteration_limits() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done = Arc::clone(&stop);
    let arrivals = Arc::new(Mutex::new(Vec::new()));
    let server_arrivals = Arc::clone(&arrivals);
    let server = thread::spawn(move || {
        while !done.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream
                        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                        .unwrap();
                    stream
                        .set_write_timeout(Some(std::time::Duration::from_secs(10)))
                        .unwrap();
                    let mut request = [0; 4096];
                    let read = stream.read(&mut request).unwrap();
                    assert!(read > 0);
                    if request[..read].starts_with(b"GET / HTTP/") {
                        server_arrivals
                            .lock()
                            .unwrap()
                            .push(std::time::Instant::now());
                    }
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .unwrap();
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(std::time::Duration::from_millis(2));
                }
                Err(error) => panic!("{error}"),
            }
        }
    });
    let path =
        std::env::temp_dir().join(format!("horde-scenario-rate-{}.json", std::process::id()));
    let scenario = serde_json::json!({"version":1,"name":"rate","steps":[
        {"name":"first", "url":format!("http://{address}/")},
        {"name":"second", "url":format!("http://{address}/next")}
    ]});
    std::fs::write(&path, serde_json::to_vec(&scenario).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_horde"))
        .arg("--scenario")
        .arg(&path)
        .args(["-n", "3", "-c", "3", "--rate", "2", "--json"])
        .output_timeout()
        .unwrap();
    let first_run_arrivals = arrivals.lock().unwrap().clone();
    let limited = Command::new(env!("CARGO_BIN_EXE_horde"))
        .arg("--scenario")
        .arg(&path)
        .args([
            "-n",
            "100",
            "-c",
            "4",
            "--rate",
            "1",
            "--duration",
            "1",
            "--json",
        ])
        .output_timeout()
        .unwrap();
    let invalid = Command::new(env!("CARGO_BIN_EXE_horde"))
        .arg("--scenario")
        .arg(&path)
        .args(["--rate", "0"])
        .output_timeout()
        .unwrap();
    let text_report = Command::new(env!("CARGO_BIN_EXE_horde"))
        .arg("--scenario")
        .arg(&path)
        .args(["-n", "1", "--rate", "2"])
        .output_timeout()
        .unwrap();
    let slow_scenario = serde_json::json!({"version":1,"name":"slow","steps":[
        {"name":"first", "url":format!("http://{address}/"), "wait_ms":600}
    ]});
    std::fs::write(&path, serde_json::to_vec(&slow_scenario).unwrap()).unwrap();
    let saturated = Command::new(env!("CARGO_BIN_EXE_horde"))
        .arg("--scenario")
        .arg(&path)
        .args(["-n", "2", "-c", "1", "--rate", "10", "--json"])
        .output_timeout()
        .unwrap();
    stop.store(true, Ordering::Relaxed);
    server.join().unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(first_run_arrivals.len(), 3);
    let span = first_run_arrivals[2].duration_since(first_run_arrivals[0]);
    assert!(
        span >= std::time::Duration::from_millis(850),
        "scenario starts were too fast: {first_run_arrivals:?}"
    );
    assert!(
        span < std::time::Duration::from_secs(4),
        "scenario starts were too slow: {first_run_arrivals:?}"
    );
    assert_eq!(report["scenarios"]["completed"], 3);
    assert_eq!(report["scenarios"]["failed"], 0);
    assert_eq!(report["steps"][0]["completed"], 3);
    assert_eq!(report["steps"][1]["completed"], 3);
    assert_eq!(report["scenarios"]["target_starts_per_second"], 2);
    assert_eq!(
        report["scenarios"]["start_measurement"]["method"],
        "iteration_limit"
    );
    assert_eq!(report["scenarios"]["start_measurement"]["started"], 3);
    let window = report["scenarios"]["start_measurement"]["window_seconds"]
        .as_f64()
        .unwrap();
    let started_rate = report["scenarios"]["started_per_second"].as_f64().unwrap();
    assert!((started_rate - 2.0 / window).abs() < 1e-9);
    let elapsed = report["elapsed_seconds"].as_f64().unwrap();
    assert!(elapsed >= 0.9, "{report}");
    let throughput = report["scenarios"]["completed_per_second"]
        .as_f64()
        .unwrap();
    assert!((throughput - 3.0 / elapsed).abs() < 1e-9);
    assert!(
        limited.status.success(),
        "{}",
        String::from_utf8_lossy(&limited.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&limited.stdout).unwrap();
    assert_eq!(report["scenarios"]["completed"], 1);
    assert_eq!(report["steps"][1]["completed"], 1);
    assert_eq!(
        report["scenarios"]["start_measurement"]["method"],
        "duration"
    );
    assert_eq!(report["scenarios"]["start_measurement"]["started"], 1);
    assert_eq!(
        report["scenarios"]["start_measurement"]["window_seconds"],
        1.0
    );
    assert_eq!(report["scenarios"]["started_per_second"], 1.0);
    assert!(!invalid.status.success());
    assert!(text_report.status.success());
    let text_report = String::from_utf8_lossy(&text_report.stdout);
    assert!(text_report.starts_with("For the Horde! | Standalone | COMPLETE\n"));
    assert!(!text_report.contains('\x1b'));
    for expected in [
        "Target starts/sec:       2",
        "Started/sec:             n/a",
        "Completed/sec:",
        "Iteration duration (exact)",
        "Duration p95:",
        "Duration p99:",
        "\"first\"  |  Completed: 1  Failed: 0  Skipped: 0",
        "\"second\"  |  Completed: 1  Failed: 0  Skipped: 0",
        "Lok'tar! HTTP status codes: 200: 1",
    ] {
        assert!(
            text_report.contains(expected),
            "Missing {expected:?}:\n{text_report}"
        );
    }
    assert!(text_report.find("\"first\"").unwrap() < text_report.find("\"second\"").unwrap());
    assert!(saturated.status.success());
    let saturated: serde_json::Value = serde_json::from_slice(&saturated.stdout).unwrap();
    assert_eq!(saturated["scenarios"]["completed"], 2);
    assert!(saturated["elapsed_seconds"].as_f64().unwrap() >= 1.2);
    assert!(
        saturated["scenarios"]["completed_per_second"]
            .as_f64()
            .unwrap()
            < 10.0
    );
}

#[test]
fn scenario_duration_respects_iteration_limits_and_finishes_active_steps() {
    for (case, wait_ms, limit, minimum, maximum) in [
        ("duration_only", 300, None, 2, usize::MAX),
        ("iteration_limit", 0, Some(2), 2, 2),
        ("duration_limit", 1200, Some(100), 1, 1),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = Arc::clone(&stop);
        let server = thread::spawn(move || {
            while !done.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream
                            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                            .unwrap();
                        stream
                            .set_write_timeout(Some(std::time::Duration::from_secs(10)))
                            .unwrap();
                        let mut request = [0; 4096];
                        assert!(stream.read(&mut request).unwrap() > 0);
                        write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        )
                        .unwrap();
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(std::time::Duration::from_millis(2));
                    }
                    Err(error) => panic!("{error}"),
                }
            }
        });
        let path = std::env::temp_dir().join(format!(
            "horde-scenario-duration-{case}-{}.json",
            std::process::id()
        ));
        let scenario = serde_json::json!({"version":1,"name":"duration","steps":[
            {"name":"first", "url":format!("http://{address}/"), "wait_ms":wait_ms},
            {"name":"second", "url":format!("http://{address}/next")}
        ]});
        std::fs::write(&path, serde_json::to_vec(&scenario).unwrap()).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_horde"));
        command.arg("--scenario").arg(&path).args([
            "--duration",
            "1",
            "--json",
            "--bounded-latency",
        ]);
        if let Some(limit) = limit {
            command.args(["-n", &limit.to_string()]);
        }
        if case == "duration_limit" {
            command.args(["--rate", "2"]);
        }
        let output = command.output_timeout().unwrap();
        stop.store(true, Ordering::Relaxed);
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(
            output.status.success(),
            "{case}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let completed = report["scenarios"]["completed"].as_u64().unwrap() as usize;
        assert!((minimum..=maximum).contains(&completed), "{case}: {report}");
        assert_eq!(report["scenarios"]["failed"], 0);
        assert_eq!(report["steps"][0]["completed"], completed);
        assert_eq!(report["steps"][1]["completed"], completed);
        assert_eq!(
            report["scenarios"]["start_measurement"]["started"],
            completed
        );
        assert_eq!(
            report["scenarios"]["start_measurement"]["method"],
            if case == "iteration_limit" {
                "iteration_limit"
            } else {
                "duration"
            }
        );
        if case == "duration_limit" {
            assert!(report["elapsed_seconds"].as_f64().unwrap() >= 1.2);
        }
    }
}

#[test]
fn scenario_user_agent_defaults_and_step_overrides() {
    for (case, custom, expected) in [
        (
            "default",
            None,
            concat!("Horde/", env!("CARGO_PKG_VERSION")),
        ),
        ("custom", Some("Horde-load/2"), "Horde-load/2"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for expected in [expected, "Step-agent/1"] {
                let (mut stream, _) = common::accept(&listener);
                let mut data = [0; 4096];
                let n = stream.read(&mut data).unwrap();
                let request = String::from_utf8_lossy(&data[..n]);
                let agents: Vec<_> = request
                    .lines()
                    .filter_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("user-agent")
                            .then_some(value.trim())
                    })
                    .collect();
                assert_eq!(agents, [expected]);
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            }
        });
        let file = std::env::temp_dir().join(format!(
            "horde-scenario-agent-{case}-{}.json",
            std::process::id()
        ));
        std::fs::write(&file, serde_json::to_vec(&serde_json::json!({"version":1,"name":"agent", "steps":[
            {"name":"default", "url":format!("http://{address}/")},
            {"name":"override", "url":format!("http://{address}/"), "headers":{"User-Agent":"Step-agent/1"}}
        ]})).unwrap()).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_horde"));
        command.arg("--scenario").arg(&file).arg("--json");
        if let Some(agent) = custom {
            command.args(["-A", agent]);
        }
        let output = command.output_timeout().unwrap();
        std::fs::remove_file(file).unwrap();
        server.join().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["scenarios"]["failed"], 0);
    }
}

#[test]
fn scenario_rejects_invalid_user_agent() {
    let file = std::env::temp_dir().join(format!(
        "horde-scenario-invalid-agent-{}.json",
        std::process::id()
    ));
    std::fs::write(
        &file,
        r#"{"version":1,"name":"agent","steps":[{"name":"one","url":"http://127.0.0.1/"}]}"#,
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_horde"))
        .arg("--scenario")
        .arg(&file)
        .args(["-A", "invalid\nagent"])
        .output_timeout()
        .unwrap();
    std::fs::remove_file(file).unwrap();
    assert!(!output.status.success());
}

#[test]
fn scenario_users_keep_isolated_cookies_across_steps() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let ids = Arc::new(AtomicUsize::new(0));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&observed);
    let server = thread::spawn(move || {
        let mut handlers = Vec::new();
        for _ in 0..4 {
            let (mut stream, _) = common::accept(&listener);
            let ids = Arc::clone(&ids);
            let seen = Arc::clone(&seen);
            handlers.push(thread::spawn(move || {
                let mut data = [0; 4096];
                let n = stream.read(&mut data).unwrap();
                let request = String::from_utf8_lossy(&data[..n]).to_ascii_lowercase();
                if request.starts_with("get /start ") {
                    assert!(!request.contains("referer:"), "{request}");
                    assert!(request.contains("x-test: zug-zug"), "{request}");
                    assert!(!request.contains("cookie:"));
                    let id = ids.fetch_add(1, Ordering::Relaxed) + 1;
                    thread::sleep(std::time::Duration::from_millis(75));
                    write!(stream, "HTTP/1.1 200 OK\r\nSet-Cookie: session={id}; Path=/; HttpOnly\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                } else {
                    assert!(request.starts_with("get /next "), "{request}");
                    assert!(request.contains(&format!("referer: http://{address}/start")), "{request}");
                    let cookie = request.lines().find(|line| line.starts_with("cookie:")).unwrap().to_owned();
                    seen.lock().unwrap().push(cookie);
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                }
            }));
        }
        for handler in handlers {
            handler.join().unwrap();
        }
    });
    let file =
        std::env::temp_dir().join(format!("horde-scenario-users-{}.json", std::process::id()));
    std::fs::write(&file, serde_json::to_vec(&serde_json::json!({"version":1,"name":"journey", "variables":{"base":format!("http://{address}"), "token":"zug-zug"}, "steps":[{"name":"start", "url":"{{base}}/start", "headers":{"X-Test":"{{token}}"}},{"name":"next", "url":"{{base}}/next", "wait_ms":30}]})).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_horde"))
        .args(["--scenario"])
        .arg(&file)
        .args([
            "-n",
            "2",
            "-c",
            "2",
            "--json",
            "--verbose",
            "--auto-referer",
        ])
        .output_timeout()
        .unwrap();
    std::fs::remove_file(file).unwrap();
    server.join().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scenarios"]["completed"], 2);
    assert_eq!(report["scenarios"]["failed"], 0);
    assert_eq!(report["steps"][1]["completed"], 2);
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(
        log.contains("[user 1 scenario ") && log.contains("[user 2 scenario "),
        "{log}"
    );
    assert!(log.contains("step \"start\" completed status=200"), "{log}");
    assert!(log.contains("waiting 30 ms before step \"next\""), "{log}");
    assert_eq!(log.matches("succeeded").count(), 2, "{log}");
    assert!(
        !log.contains("zug-zug") && !log.contains("session="),
        "{log}"
    );
    assert!(
        log.lines()
            .all(|line| line.starts_with("[+") && line.contains("s] [user ")),
        "{log}"
    );
    assert!(report["scenarios"]["mean_duration_ms"].as_f64().unwrap() >= 30.0);
    let mut cookies = observed.lock().unwrap().clone();
    cookies.sort();
    assert_eq!(cookies, ["cookie: session=1", "cookie: session=2"]);
}

#[test]
fn failed_step_stops_scenario_and_reports_skipped_steps() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = common::accept(&listener);
            let mut request = BufReader::new(&mut stream);
            let mut line = String::new();
            assert!(request.read_line(&mut line).unwrap() > 0);
            assert!(line.starts_with("GET / HTTP/"), "{line}");
            loop {
                line.clear();
                assert!(request.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            write!(
                stream,
                "HTTP/1.1 500 Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
        }
    });
    let file = std::env::temp_dir().join(format!(
        "horde-scenario-failure-{}.json",
        std::process::id()
    ));
    std::fs::write(&file, serde_json::to_vec(&serde_json::json!({"version":1,"name":"failure", "steps":[{"name":"first", "url":format!("http://{address}/")},{"name":"skipped", "url":format!("http://{address}/next")}]})).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_horde"))
        .arg("--scenario")
        .arg(&file)
        .arg("-v")
        .arg("--json")
        .output_timeout()
        .unwrap();
    let text = Command::new(env!("CARGO_BIN_EXE_horde"))
        .arg("--scenario")
        .arg(&file)
        .args(["--bounded-latency", "--max-step-p95-ms", "250"])
        .output_timeout()
        .unwrap();
    std::fs::remove_file(file).unwrap();
    server.join().unwrap();
    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scenarios"]["failed"], 1);
    assert_eq!(report["scenarios"]["start_measurement"]["started"], 1);
    assert!(report["scenarios"]["started_per_second"].is_null());
    assert_eq!(report["steps"][0]["failed"], 1);
    assert_eq!(report["steps"][0]["status_codes"]["500"], 1);
    assert_eq!(report["steps"][0]["failure_details"]["status"], 1);
    assert_eq!(report["steps"][0]["skipped"], 0);
    assert_eq!(report["steps"][1]["skipped"], 1);
    assert!(report["steps"][0]["latency_ms"]["p95"].as_f64().unwrap() > 0.0);
    assert_eq!(report["steps"][1]["completed"], 0);
    assert!(report["steps"][1]["latency_ms"]["p95"].is_null());
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(log.contains("step \"first\" completed status=500"), "{log}");
    assert!(log.contains("errors=status"), "{log}");
    assert!(log.contains("] failed"), "{log}");
    assert!(!log.contains("skipped"), "{log}");
    assert!(report["steps"][1]["mean_latency_ms"].is_null());

    assert_eq!(text.status.code(), Some(2));
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.starts_with("For the Horde! | Standalone | THRESHOLD FAILED\n"));
    for expected in [
        "Iteration duration (HDR histogram, approximate upper bounds)",
        "\"first\"  |  Completed: 1  Failed: 1  Skipped: 0",
        "Lok'tar! HTTP status codes: 500: 1",
        "Failure details (may overlap): status: 1",
        "\"skipped\"  |  Completed: 0  Failed: 0  Skipped: 1\n    Latency: no samples",
        "Step \"skipped\" p95: no samples / 250.00 ms — FAIL",
    ] {
        assert!(text.contains(expected), "Missing {expected:?}:\n{text}");
    }
}

#[test]
fn scenario_ci_thresholds_report_success_failure_and_skipped_steps() {
    for (case, status, limit, bounded, expected_exit, expect_skipped) in [
        ("pass", 200, "10000", false, 0, false),
        ("p95", 200, "0", false, 2, false),
        ("bounded", 200, "10000", true, 0, false),
        ("failed", 500, "10000", false, 2, true),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let requests = if status == 500 { 1 } else { 2 };
            for _ in 0..requests {
                let (mut stream, _) = common::accept(&listener);
                let mut data = [0; 4096];
                assert!(stream.read(&mut data).unwrap() > 0);
                write!(
                    stream,
                    "HTTP/1.1 {status} Result\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            }
        });
        let file = std::env::temp_dir().join(format!(
            "horde-threshold-{case}-{}.json",
            std::process::id()
        ));
        let scenario = serde_json::json!({"version":1,"name":"thresholds", "steps":[{"name":"one","url":format!("http://{addr}/")},{"name":"two","url":format!("http://{addr}/")}]});
        std::fs::write(&file, serde_json::to_vec(&scenario).unwrap()).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_horde"));
        command.arg("--scenario").arg(&file).args([
            "--json",
            "--max-failure-rate",
            "0",
            "--max-step-p95-ms",
            limit,
        ]);
        if bounded {
            command.arg("--bounded-latency");
        }
        let output = command.output_timeout().unwrap();
        std::fs::remove_file(file).unwrap();
        server.join().unwrap();
        assert_eq!(
            output.status.code(),
            Some(expected_exit),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            report["thresholds"]["step_p95_ms"]["passed"],
            !expect_skipped && limit != "0"
        );
        assert_eq!(
            report["thresholds"]["failure_rate_percent"]["passed"],
            status == 200
        );
        if expect_skipped {
            assert!(report["thresholds"]["step_p95_ms"]["steps"][1]["observed"].is_null());
            assert_eq!(
                report["thresholds"]["step_p95_ms"]["steps"][1]["passed"],
                false
            );
        }
        if bounded {
            assert_eq!(
                report["latency_method"],
                "hdr_histogram_upper_bound_3_significant_digits"
            );
        }
    }
}

#[test]
fn invalid_scenarios_are_rejected_before_running() {
    for invalid in [
        r#"{"version":1,"name":"x","steps":[]}"#,
        r#"{"version":1,"name":"x","steps":[{"name":"a","url":"file:///etc/passwd"}]}"#,
        r#"{"version":1,"name":"x","steps":[{"name":"a","url":"http://localhost"},{"name":"a","url":"http://localhost"}]}"#,
        r#"{"version":1,"name":"x","steps":[{"name":"a","url":"http://{{missing}}/"}]}"#,
        r#"{"version":1,"name":"x","steps":[{"name":"a","url":"http://localhost/{{bad"}]}"#,
        r#"{"version":1,"name":"x","variables":{"bad-key":"x"},"steps":[{"name":"a","url":"http://localhost/"}]}"#,
        r#"{"version":1,"name":"x","steps":[{"name":"a","url":"http://localhost/","body":"x","form":{"x":"y"}}]}"#,
        r#"{"version":1,"name":"x","steps":[{"name":"a","url":"http://localhost/","form":{},"json_body":{}}]}"#,
    ] {
        assert!(horde_rs::scenario::Scenario::from_json(invalid.as_bytes()).is_err());
    }
}

#[test]
fn versioned_schema_enforces_documented_structural_contract() {
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../schemas/scenario-v1.schema.json")).unwrap();
    jsonschema::meta::validate(&schema).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let example: serde_json::Value =
        serde_json::from_str(include_str!("../examples/journey.json")).unwrap();
    assert!(validator.is_valid(&example));
    assert!(
        horde_rs::scenario::Scenario::from_json(&serde_json::to_vec(&example).unwrap()).is_ok()
    );
    // These examples specify the contract independently of the implementation's
    // use of the same schema. Schema acceptance alone does not imply that the
    // semantic checks performed by Scenario::from_json will accept a document.
    for document in [
        serde_json::json!({"version":1,"name":"minimal","steps":[{"name":"a","url":"http://localhost/"}]}),
        serde_json::json!({"version":1,"name":"options","variables":{"token":"value"},"steps":[{"name":"a","url":"http://localhost/","method":"POST","json_body":{"key":"{{token}}"},"expect":{"status":[200,201]}}]}),
    ] {
        assert!(validator.is_valid(&document), "{document}");
        assert!(
            horde_rs::scenario::Scenario::from_json(&serde_json::to_vec(&document).unwrap())
                .is_ok(),
            "{document}"
        );
    }
    for document in [
        serde_json::json!({"name":"x", "steps":[{"name":"a", "url":"http://localhost/"}]}),
        serde_json::json!({"version":2,"name":"x", "steps":[{"name":"a", "url":"http://localhost/"}]}),
        serde_json::json!({"version":1,"name":"x", "steps":[{"name":"a", "url":"http://localhost/", "typo":true}]}),
        serde_json::json!({"version":1,"name":"x", "steps":[{"name":"a", "url":"http://localhost/", "wait_ms":-1}]}),
        serde_json::json!({"version":1,"name":"x", "variables":{"invalid-name":"x"}, "steps":[{"name":"a", "url":"http://localhost/"}]}),
        serde_json::json!({"version":1,"name":"x", "variables":{"secret":{"env":"bad-name"}}, "steps":[{"name":"a", "url":"http://localhost/"}]}),
        serde_json::json!({"version":1,"name":"x", "variables":{"secret":{"env":""}}, "steps":[{"name":"a", "url":"http://localhost/"}]}),
        serde_json::json!({"version":1,"name":"x", "variables":{"secret":{"env":"OK", "default":"no"}}, "steps":[{"name":"a", "url":"http://localhost/"}]}),
    ] {
        assert!(!validator.is_valid(&document), "{document}");
        assert!(
            horde_rs::scenario::Scenario::from_json(&serde_json::to_vec(&document).unwrap())
                .is_err(),
            "{document}"
        );
    }
    // These documents are structurally valid but violate semantic rules that
    // the schema deliberately cannot express.
    for document in [
        serde_json::json!({"version":1,"name":"x","steps":[{"name":"a","url":"file:///etc/passwd"}]}),
        serde_json::json!({"version":1,"name":"x","steps":[{"name":"a","url":"http://localhost/"},{"name":"a","url":"http://localhost/"}]}),
        serde_json::json!({"version":1,"name":"x","steps":[{"name":"a","url":"http://localhost/{{missing}}"}]}),
    ] {
        assert!(validator.is_valid(&document), "{document}");
        assert!(
            horde_rs::scenario::Scenario::from_json(&serde_json::to_vec(&document).unwrap())
                .is_err(),
            "{document}"
        );
    }
    let unsupported =
        br#"{"version":2,"name":"x","steps":[{"name":"a","url":"http://localhost/"}]}"#;
    assert!(
        horde_rs::scenario::Scenario::from_json(unsupported)
            .unwrap_err()
            .to_string()
            .contains("unsupported scenario version: 2")
    );
}

#[test]
fn scenario_variables_expand_in_request_body() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = common::accept(&listener);
        let mut data = Vec::new();
        let mut chunk = [0; 1024];
        loop {
            let n = stream.read(&mut chunk).unwrap();
            assert!(n > 0);
            data.extend_from_slice(&chunk[..n]);
            if data.ends_with(b"hello zug-zug") {
                break;
            }
        }
        assert!(data.starts_with(b"POST / HTTP/1.1"));
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
    });
    let file =
        std::env::temp_dir().join(format!("horde-scenario-body-{}.json", std::process::id()));
    std::fs::write(&file, serde_json::to_vec(&serde_json::json!({"version":1,"name":"body", "variables":{"name":"zug-zug"}, "steps":[{"name":"post", "url":format!("http://{address}/"), "method":"POST", "body":"hello {{name}}"}]})).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_horde"))
        .arg("--scenario")
        .arg(&file)
        .arg("--json")
        .output_timeout()
        .unwrap();
    std::fs::remove_file(file).unwrap();
    server.join().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scenarios"]["failed"], 0);
}

#[test]
fn scenario_assertions_check_status_body_and_final_url() {
    for (index, status, body, expected, should_fail) in [
        (
            0,
            200,
            "login failed",
            serde_json::json!({"body_contains":"welcome"}),
            true,
        ),
        (
            1,
            401,
            "bad credentials",
            serde_json::json!({"status":[401],"body_contains":"bad credentials"}),
            false,
        ),
        (
            2,
            302,
            "redirect",
            serde_json::json!({"status":[200]}),
            true,
        ),
        (
            3,
            200,
            "welcome",
            serde_json::json!({"final_url":"http://127.0.0.1:1/other"}),
            true,
        ),
        (
            4,
            200,
            "welcome",
            serde_json::json!({"body_contains":"welcome"}),
            false,
        ),
        (
            5,
            200,
            "welcome",
            serde_json::json!({"headers":{"X-Test":"expected"}}),
            false,
        ),
        (
            6,
            200,
            "welcome",
            serde_json::json!({"headers":{"X-Test":"wrong"}}),
            true,
        ),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = common::accept(&listener);
            let mut request = [0; 4096];
            assert!(stream.read(&mut request).unwrap() > 0);
            write!(
                stream,
                "HTTP/1.1 {status} Test\r\nX-Test: expected\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            let middle = body.len() / 2;
            stream.write_all(&body.as_bytes()[..middle]).unwrap();
            thread::sleep(std::time::Duration::from_millis(5));
            stream.write_all(&body.as_bytes()[middle..]).unwrap();
        });
        let file = std::env::temp_dir().join(format!(
            "horde-assertion-{index}-{}.json",
            std::process::id()
        ));
        let scenario = serde_json::json!({"version":1, "name":"assertions", "steps":[{"name":"check", "url":format!("http://{address}/"), "expect":expected}]});
        std::fs::write(&file, serde_json::to_vec(&scenario).unwrap()).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_horde"))
            .arg("--scenario")
            .arg(&file)
            .args(["--json", "-v"])
            .output_timeout()
            .unwrap();
        std::fs::remove_file(file).unwrap();
        server.join().unwrap();
        assert!(output.status.success());
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            report["scenarios"]["failed"],
            usize::from(should_fail),
            "case {index}"
        );
        assert_eq!(report["steps"][0]["status_codes"][status.to_string()], 1);
        if should_fail {
            assert!(String::from_utf8_lossy(&output.stderr).contains("errors="));
        }
    }
}

#[test]
fn scenario_extracts_header_and_json_for_later_url_and_header() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        for index in 0..2 {
            let (mut stream, _) = common::accept(&listener);
            let mut data = [0; 4096];
            let n = stream.read(&mut data).unwrap();
            let request = String::from_utf8_lossy(&data[..n]).to_ascii_lowercase();
            if index == 0 {
                let body = r#"{"session":{"token":"zug-zug"}}"#;
                write!(stream, "HTTP/1.1 200 OK\r\nX-Next: /next\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            } else {
                assert!(request.starts_with("get /next "), "{request}");
                assert!(request.contains("x-token: zug-zug"), "{request}");
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            }
        }
    });
    let path = std::env::temp_dir().join(format!("horde-extraction-{}.json", std::process::id()));
    let scenario = serde_json::json!({"version":1,"name":"extract", "variables":{"base":format!("http://{addr}")}, "steps":[
        {"name":"first", "url":"{{base}}/", "extract":{"next":{"from":"header","name":"X-Next"}, "token":{"from":"json","pointer":"/session/token"}}},
        {"name":"second", "url":"{{base}}{{next}}", "headers":{"X-Token":"{{token}}"}}
    ]});
    std::fs::write(&path, serde_json::to_vec(&scenario).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_horde"))
        .arg("--scenario")
        .arg(&path)
        .args(["--json", "-v"])
        .output_timeout()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    server.join().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scenarios"]["failed"], 0);
    assert_eq!(report["steps"][1]["completed"], 1);
    assert!(!String::from_utf8_lossy(&output.stderr).contains("zug-zug"));
}

#[test]
fn extracted_values_do_not_leak_into_the_next_iteration() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        for index in 0..3 {
            let (mut stream, _) = common::accept(&listener);
            let mut request = [0; 4096];
            assert!(stream.read(&mut request).unwrap() > 0);
            let header = if index == 0 { "X-Token: first\r\n" } else { "" };
            write!(
                stream,
                "HTTP/1.1 200 OK\r\n{header}Content-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
        }
    });
    let path = std::env::temp_dir().join(format!(
        "horde-extraction-reset-{}.json",
        std::process::id()
    ));
    let scenario = serde_json::json!({"version":1,"name":"reset", "steps":[
        {"name":"get", "url":format!("http://{addr}/"), "extract":{"token":{"from":"header","name":"X-Token"}}},
        {"name":"use", "url":format!("http://{addr}/"), "headers":{"X-Token":"{{token}}"}}
    ]});
    std::fs::write(&path, serde_json::to_vec(&scenario).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_horde"))
        .arg("--scenario")
        .arg(&path)
        .args(["-n", "2", "-c", "1", "--json", "-v"])
        .output_timeout()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    server.join().unwrap();
    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scenarios"]["failed"], 1);
    assert_eq!(report["steps"][1]["completed"], 1);
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(log.contains("errors=extraction"), "{log}");
    assert!(log.contains("extraction_variable=\"token\""), "{log}");
    assert!(log.contains("response header missing"), "{log}");
    assert_eq!(report["steps"][0]["failure_details"]["extraction"], 1);
    assert!(!log.contains("first"), "{log}");
}

#[test]
fn invalid_dynamic_url_counts_as_variable_failure_without_status() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = common::accept(&listener);
        let mut data = [0; 4096];
        assert!(stream.read(&mut data).unwrap() > 0);
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nX-Next: not-a-url\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
    });
    let path = std::env::temp_dir().join(format!(
        "horde-variable-failure-{}.json",
        std::process::id()
    ));
    let scenario = serde_json::json!({"version":1,"name":"dynamic", "steps":[{"name":"extract","url":format!("http://{addr}/"),"extract":{"next":{"from":"header","name":"X-Next"}}},{"name":"invalid","url":"{{next}}"}]});
    std::fs::write(&path, serde_json::to_vec(&scenario).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_horde"))
        .arg("--scenario")
        .arg(&path)
        .args(["--json", "-v"])
        .output_timeout()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    server.join().unwrap();
    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["steps"][1]["failure_details"]["variable"], 1);
    assert_eq!(report["steps"][1]["status_codes"], serde_json::json!({}));
    assert!(report["steps"][1]["latency_ms"]["p95"].as_f64().is_some());
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(
        log.contains("field=url") && log.contains("expanded URL"),
        "{log}"
    );
    assert!(!log.contains("not-a-url"), "{log}");
}

#[test]
fn structured_form_and_json_escape_extracted_values() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        for index in 0..3 {
            let (mut stream, _) = common::accept(&listener);
            let mut data = Vec::new();
            let mut chunk = [0; 4096];
            let (header_end, body_len) = loop {
                let n = stream.read(&mut chunk).unwrap();
                assert!(n > 0);
                data.extend_from_slice(&chunk[..n]);
                if let Some(end) = data.windows(4).position(|part| part == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&data[..end]).to_ascii_lowercase();
                    let length = headers
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:").map(str::trim))
                        .map_or(0, |value| value.parse::<usize>().unwrap());
                    if data.len() >= end + 4 + length {
                        break (end, length);
                    }
                }
            };
            let headers = String::from_utf8_lossy(&data[..header_end]).to_ascii_lowercase();
            let body = &data[header_end + 4..header_end + 4 + body_len];
            if index == 0 {
                let payload = serde_json::json!({"token":"a&b= c\"é"}).to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                )
                .unwrap();
            } else if index == 1 {
                assert!(
                    headers.contains("content-type: application/x-www-form-urlencoded"),
                    "{headers}"
                );
                let form: std::collections::BTreeMap<String, String> =
                    serde_urlencoded::from_bytes(body).unwrap();
                assert_eq!(form["token"], "a&b= c\"é");
                assert_eq!(form["literal"], "one & two");
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            } else {
                assert!(
                    headers.contains("content-type: application/custom+json"),
                    "{headers}"
                );
                let json: serde_json::Value = serde_json::from_slice(body).unwrap();
                assert_eq!(json, serde_json::json!({"items":["a&b= c\"é",true,42]}));
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            }
        }
    });
    let path = std::env::temp_dir().join(format!("horde-structured-{}.json", std::process::id()));
    let scenario = serde_json::json!({"version":1,"name":"structured", "steps":[
        {"name":"get","url":format!("http://{addr}/"),"extract":{"token":{"from":"json","pointer":"/token"}}},
        {"name":"form","url":format!("http://{addr}/"),"method":"POST","form":{"token":"{{token}}","literal":"one & two"}},
        {"name":"json","url":format!("http://{addr}/"),"method":"POST","headers":{"Content-Type":"application/custom+json"},"json_body":{"items":["{{token}}",true,42]}}
    ]});
    std::fs::write(&path, serde_json::to_vec(&scenario).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_horde"))
        .arg("--scenario")
        .arg(&path)
        .args(["--json", "-v"])
        .output_timeout()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    server.join().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["scenarios"]["failed"], 0);
    assert!(!String::from_utf8_lossy(&output.stderr).contains("a&b="));
}

#[test]
fn extraction_accepts_limit_and_rejects_larger_bodies() {
    for (extra, expected_failure) in [(0, false), (1, true)] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = common::accept(&listener);
            let mut request = [0; 4096];
            assert!(stream.read(&mut request).unwrap() > 0);
            let prefix = b"{\"token\":\"ok\",\"padding\":\"";
            let suffix = b"\"}";
            let size = 2 * 1024 * 1024 + extra;
            let mut body = Vec::with_capacity(size);
            body.extend_from_slice(prefix);
            body.resize(size - suffix.len(), b'x');
            body.extend_from_slice(suffix);
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            let _ = stream.write_all(&body);
        });
        let path = std::env::temp_dir().join(format!(
            "horde-extraction-limit-{}.json",
            std::process::id()
        ));
        let scenario = serde_json::json!({"version":1,"name":"limit", "steps":[{"name":"read", "url":format!("http://{addr}/"), "extract":{"token":{"from":"json","pointer":"/token"}}}]});
        std::fs::write(&path, serde_json::to_vec(&scenario).unwrap()).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_horde"))
            .arg("--scenario")
            .arg(&path)
            .args(["--json", "-v"])
            .output_timeout()
            .unwrap();
        std::fs::remove_file(path).unwrap();
        server.join().unwrap();
        assert!(output.status.success());
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["scenarios"]["failed"], usize::from(expected_failure));
        assert_eq!(
            String::from_utf8_lossy(&output.stderr).contains("errors=extraction"),
            expected_failure
        );
        if expected_failure {
            assert!(String::from_utf8_lossy(&output.stderr).contains("2 MiB extraction limit"));
        }
    }
}

#[test]
fn variant_rows_are_balanced_across_users_and_shared_across_steps() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let mut paths = Vec::new();
        for _ in 0..12 {
            let (mut stream, _) = common::accept(&listener);
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let path = line.split_whitespace().nth(1).unwrap().to_owned();
            let (_, product) = path.rsplit_once('/').unwrap();
            let mut headers = Vec::new();
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                headers.push(line.trim().to_ascii_lowercase());
            }
            assert!(headers.contains(&format!("x-product: {product}")));
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{product}",
                product.len()
            )
            .unwrap();
            paths.push(path);
        }
        paths
    });
    let path = std::env::temp_dir().join(format!("horde-variants-{}.json", std::process::id()));
    let step = |name| {
        serde_json::json!({"name":name,"url":format!("http://{address}/{name}/{{{{product}}}}"),
        "headers":{"X-Product":"{{product}}"},"expect":{"body_contains":"{{product}}"}})
    };
    let doc = serde_json::json!({"version":1,"name":"rotation","variants":[{"product":"a"},{"product":"b"},{"product":"c"}],
        "steps":[step("view"),step("cart")]});
    std::fs::write(&path, doc.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_horde"))
        .arg("--scenario")
        .arg(&path)
        .args(["-n", "6", "-c", "3", "--json", "--max-failure-rate", "0"])
        .output_timeout()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(out.status.success(), "{out:?}");
    let paths = server.join().unwrap();
    for step in ["view", "cart"] {
        for item in ["a", "b", "c"] {
            let expected = format!("/{step}/{item}");
            assert_eq!(paths.iter().filter(|p| **p == expected).count(), 2);
        }
    }
}
