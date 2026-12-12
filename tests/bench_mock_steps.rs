//! Release-friendly mock-step microbench (feeds BENCHMARKS.md).
//!
//! ```bash
//! cargo test --release --test bench_mock_steps -- --nocapture --ignored
//! ```

mod common;

use common::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
use tempfile::tempdir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

struct Sequencer {
    i: AtomicUsize,
    responses: Vec<ResponseTemplate>,
}

impl Respond for Sequencer {
    fn respond(&self, _req: &Request) -> ResponseTemplate {
        let idx = self.i.fetch_add(1, Ordering::SeqCst);
        self.responses[idx % self.responses.len()].clone()
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "bench: run explicitly for BENCHMARKS.md"]
async fn mock_n_steps_overhead() {
    let n_steps = std::env::var("BENCH_STEPS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(20u64);
    let server = MockServer::start().await;

    let mut responses = Vec::new();
    for i in 0..n_steps {
        if i + 1 == n_steps {
            responses.push(assistant_response(&submit_fence("bench-done"), 0.0001));
        } else {
            responses.push(assistant_response(
                &fence(&format!("echo step-{i}")),
                0.0001,
            ));
        }
    }
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(Sequencer {
            i: AtomicUsize::new(0),
            responses,
        })
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let mut agent = make_agent(
        test_model(&server.uri()),
        local_env(dir.path()),
        agent_config(None),
    );
    agent.config.step_limit = 0;
    agent.config.cost_limit = 0.0;

    let t0 = Instant::now();
    let result = agent.run("bench").await.expect("run");
    let elapsed = t0.elapsed();
    let steps = agent.n_calls.max(1);
    println!("BENCH mock_steps n={steps}");
    println!("BENCH total_ms={:.3}", elapsed.as_secs_f64() * 1000.0);
    println!(
        "BENCH per_step_ms={:.3}",
        elapsed.as_secs_f64() * 1000.0 / steps as f64
    );
    println!(
        "BENCH exit_status={}",
        result.get("exit_status").cloned().unwrap_or_default()
    );
    // Rough RSS of this process (Linux).
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if line.starts_with("VmHWM:") || line.starts_with("VmRSS:") {
                println!("BENCH {line}");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "bench: parallel mock agents"]
async fn mock_parallel_agents() {
    let parallel = std::env::var("BENCH_PARALLEL")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(4usize);
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(assistant_response(&submit_fence("p"), 0.0001))
        .mount(&server)
        .await;

    let uri = server.uri();
    let t0 = Instant::now();
    let mut handles = Vec::new();
    for i in 0..parallel {
        let uri = uri.clone();
        handles.push(tokio::spawn(async move {
            let dir = tempdir().unwrap();
            let mut agent = make_agent(test_model(&uri), local_env(dir.path()), agent_config(None));
            agent.config.step_limit = 5;
            agent.config.cost_limit = 0.0;
            agent.run(&format!("parallel-{i}")).await
        }));
    }
    for h in handles {
        h.await.unwrap().expect("agent ok");
    }
    let elapsed = t0.elapsed().as_secs_f64();
    println!("BENCH parallel_agents n={parallel}");
    println!("BENCH elapsed_s={elapsed:.3}");
    println!(
        "BENCH throughput_agents_per_s={:.3}",
        parallel as f64 / elapsed
    );
}
